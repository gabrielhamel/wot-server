use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use anyhow::Result;
use glam::{Vec2, Vec3};
use tokio::{sync::mpsc, task::JoinSet};
use tracing::Span;
use wot_bot_protocol::MAX_SEATS_PER_CONNECTOR;
use wot_client::{Action, BattleStarted, Event, Message, SceneryChanged, Seat};
use wot_resources::{
    ResourceBundle,
    catalog::CombatModels,
    maps::{
        ArenaLayout, MapGeometry, ShotPath,
        collision::{Fragment, Object},
    },
};

use crate::{
    application::{Bot, Command, Metrics, team_view},
    domain::{Geometry, Loadout, Poses, Settings},
};

use super::{ammunition::EquippedVehicle, armor::VisibleModels, management::failed, wire};

type SeatKey = (u32, u32);
pub(super) type Commands = mpsc::Sender<(Span, Action)>;

pub(super) struct Arena<'a> {
    resources: ResourceBundle,
    roster: wire::Roster,
    layouts: HashMap<i32, ArenaLayout>,
    models: Option<Arc<CombatModels>>,
    visible_models: VisibleModels,
    maps: HashMap<i32, Option<Box<MapGeometry>>>,
    loaders: JoinSet<(i32, Option<Box<MapGeometry>>)>,
    loadouts: HashMap<EquippedVehicle, Option<Loadout>>,
    scenery: HashMap<SeatKey, HashSet<(u32, u32)>>,
    bots: HashMap<SeatKey, Bot>,
    settings: Settings,
    metrics: &'a Metrics,
}

impl<'a> Arena<'a> {
    pub(super) async fn load(
        resources: ResourceBundle,
        settings: Settings,
        metrics: &'a Metrics,
    ) -> Result<Self> {
        let files = resources.clone();
        let (layouts, models, roster) = tokio::task::spawn_blocking(move || {
            let layouts = files
                .arena_definitions()?
                .into_iter()
                .filter_map(|arena| Some((arena.id, arena.layout?)))
                .collect();
            let models = CombatModels::load(&files)
                .map(Arc::new)
                .inspect_err(|error| tracing::warn!(%error, "Stock combat models unavailable"))
                .ok();
            Ok::<_, anyhow::Error>((layouts, models, wire::Roster::load(&files)))
        })
        .await??;
        Ok(Self {
            resources,
            roster,
            layouts,
            models,
            metrics,
            settings,
            visible_models: VisibleModels::default(),
            maps: HashMap::new(),
            loaders: JoinSet::new(),
            loadouts: HashMap::new(),
            scenery: HashMap::new(),
            bots: HashMap::new(),
        })
    }

    pub(super) fn contains(&self, seat: Seat) -> bool {
        self.bots.contains_key(&(seat.battle_id, seat.bot_id))
    }

    pub(super) fn remove(&mut self, seat: Seat) {
        let key = (seat.battle_id, seat.bot_id);
        if let Some(bot) = self.bots.remove(&key) {
            self.metrics.seat_changed(-1);
            let map = bot.assignment.map_id;
            if !self
                .bots
                .values()
                .any(|other| other.assignment.map_id == map)
            {
                self.maps.remove(&map);
            }
        }
        self.scenery.remove(&key);
    }

    pub(super) async fn observe(&mut self, Event { seat, message }: Event, outbound: &Commands) {
        let key = (seat.battle_id, seat.bot_id);
        match message {
            Message::BattleStarted(started) => self.enter(key, started).await,
            Message::StateChanged(update) => {
                if let Some(bot) = self.bots.get_mut(&key)
                    && let Some(state) = update.state
                {
                    bot.observe_state(self.roster.state(state));
                }
            }
            Message::SceneryChanged(update) => {
                if let Some(parts) = self.scenery.get_mut(&key) {
                    apply_scenery(seat, update, parts);
                }
            }
            Message::Poses(poses) => self.decide(key, poses.into(), outbound),
            Message::Fired => {
                if let Some(bot) = self.bots.get_mut(&key) {
                    bot.observe_shot();
                }
            }
            Message::BattleEnded => self.remove(seat),
        }
    }

    async fn enter(&mut self, key: SeatKey, mut started: BattleStarted) {
        let Some(equipped) = started
            .loadout
            .as_ref()
            .and_then(EquippedVehicle::from_loadout)
        else {
            tracing::warn!(
                battle = key.0,
                bot = key.1,
                "Missing native vehicle configuration"
            );
            return;
        };
        let destroyed = std::mem::take(&mut started.destroyed_fragments);
        let initial_poses = started.poses.take();
        let id = started.map_id;
        let Some(layout) = self.layouts.get(&id) else {
            tracing::warn!(
                battle = key.0,
                bot = key.1,
                input.arena_type_id = id,
                "Bot arena layout unavailable in client resources"
            );
            return;
        };
        let geometry = layout.geometry.clone();
        let Ok(mut assignment) = self.roster.assignment(started, layout) else {
            tracing::error!(battle = key.0, bot = key.1, "Invalid native arena entry");
            return;
        };
        let stocked = assignment
            .state
            .own
            .as_ref()
            .map_or(&[][..], |own| own.available_shells.as_slice());
        let Some(stock) = self.loadout(key, equipped, stocked).await else {
            tracing::warn!(
                battle = key.0,
                bot = key.1,
                "Bot equipment unavailable in client resources"
            );
            return;
        };
        assignment.loadout = stock;
        self.collect_maps();
        if !self.maps.contains_key(&id) {
            if self.loaders.len() >= MAX_SEATS_PER_CONNECTOR {
                tracing::error!(
                    battle = key.0,
                    bot = key.1,
                    "Bot map loader capacity reached"
                );
                return;
            }
            let resources = self.resources.clone();
            let span = tracing::info_span!(
                "bot.load_map",
                ddd.bounded_context.name = "bot_controller",
                input.arena_type_id = id,
                output.outcome = tracing::field::Empty,
                otel.status_code = tracing::field::Empty
            );
            self.loaders.spawn_blocking(move || {
                span.in_scope(|| {
                    let map = MapGeometry::load(&resources, &geometry, id)
                        .ok()
                        .map(Box::new);
                    if map.is_some() {
                        span.record("output.outcome", "loaded");
                    } else {
                        failed(&span, "failed");
                    }
                    (id, map)
                })
            });
            self.maps.insert(id, None);
        }
        self.scenery.insert(
            key,
            destroyed
                .into_iter()
                .map(|part| (part.native, part.part))
                .collect(),
        );
        let mut bot = Bot::new(assignment);
        if let Some(frame) = initial_poses {
            bot.observe_hull(key.1, &mut Poses::from(frame));
        }
        if self.bots.insert(key, bot).is_none() {
            self.metrics.seat_changed(1);
        }
        tracing::info!(battle = key.0, bot = key.1, "Entered native battle");
    }

    async fn loadout(
        &mut self,
        key: SeatKey,
        equipped: EquippedVehicle,
        stocked: &[i32],
    ) -> Option<Loadout> {
        if let Some(stock) = self.loadouts.get(&equipped) {
            return stock.clone();
        }
        if self.loadouts.len() >= MAX_SEATS_PER_CONNECTOR {
            self.loadouts.clear();
        }
        let files = self.resources.clone();
        let models = self.models.clone()?;
        let span = tracing::info_span!(
            "bot.load_ammunition",
            ddd.bounded_context.name = "bot_controller",
            input.battle.id = key.0,
            input.entity_id = key.1,
            output.shells.count = tracing::field::Empty,
            output.gun_geometry = tracing::field::Empty,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        );
        let worker = span.clone();
        let stock = tokio::task::spawn_blocking(move || {
            worker.in_scope(|| {
                equipped
                    .read(&files, &models)
                    .inspect_err(
                        |error| tracing::warn!(%error, "Could not resolve equipped vehicle"),
                    )
                    .ok()
            })
        })
        .await
        .unwrap_or_else(|error| {
            tracing::error!(parent: &span, %error, "Ammunition catalog loader failed");
            None
        });
        span.record(
            "output.shells.count",
            stock
                .as_ref()
                .map_or(0, |catalog| catalog.stocked_count(stocked)),
        );
        span.record(
            "output.gun_geometry",
            stock.as_ref().is_some_and(|catalog| {
                catalog.gun_pivot.is_some() && catalog.shot_position.is_some()
            }),
        );
        if stock.is_some() {
            span.record("output.outcome", "loaded");
        } else {
            failed(&span, "unavailable");
        }
        self.loadouts.insert(equipped, stock.clone());
        stock
    }

    fn collect_maps(&mut self) {
        while let Some(loaded) = self.loaders.try_join_next() {
            match loaded {
                Ok((id, map)) => {
                    if let Some(slot) = self.maps.get_mut(&id) {
                        *slot = map;
                    }
                }
                Err(error) => tracing::error!(%error, "Map loader failed"),
            }
        }
    }

    fn decide(&mut self, key: SeatKey, mut poses: Poses, outbound: &Commands) {
        self.collect_maps();
        poses.teammates = team_view(&self.bots, key, poses.tick);
        if let Some(bot) = self.bots.get_mut(&key)
            && let Some(Some(map)) = self.maps.get(&bot.assignment.map_id)
            && let Some(scenery) = self.scenery.get(&key)
        {
            let geometry = BattleGeometry { map, scenery };
            self.visible_models.attach(
                &self.resources,
                self.models.as_ref(),
                &bot.assignment.state,
                &mut poses.visible,
            );
            bot.update(
                key,
                &geometry,
                poses,
                &self.settings,
                self.metrics,
                |command| queue_command(command, outbound, self.metrics),
            );
        }
    }
}

impl Drop for Arena<'_> {
    fn drop(&mut self) {
        self.metrics.seat_changed(-(self.bots.len() as i64));
    }
}

struct BattleGeometry<'a> {
    map: &'a MapGeometry,
    scenery: &'a HashSet<(u32, u32)>,
}

impl BattleGeometry<'_> {
    fn destroyed(&self, fragment: Fragment) -> bool {
        matches!(fragment.object, Object::Native(native) if self.scenery.contains(&(native, fragment.part)))
    }
}

impl Geometry for BattleGeometry<'_> {
    fn height_at(&self, position: Vec2) -> Option<f32> {
        self.map.height_at(position)
    }

    fn vehicle_path(
        &self,
        start: Vec2,
        end: Vec2,
        max_grade: f32,
        half_width: f32,
    ) -> wot_resources::maps::VehiclePath {
        self.map
            .vehicle_path(start, end, max_grade, half_width, |fragment| {
                self.destroyed(fragment)
            })
    }

    fn shot_path(&self, start: Vec3, end: Vec3) -> ShotPath {
        self.map
            .shot_path(start, end, |fragment| self.destroyed(fragment))
    }
}

fn apply_scenery(seat: Seat, update: SceneryChanged, parts: &mut HashSet<(u32, u32)>) {
    let span = tracing::info_span!(
        "bot.observe_scenery",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = seat.battle_id,
        input.entity_id = seat.bot_id,
        input.arena.tick = update.tick,
        input.scenery.fragments.count = update.fragments.len(),
        output.scenery.fragments.count = tracing::field::Empty,
        otel.kind = "consumer"
    );
    span.in_scope(|| {
        let changed = update
            .fragments
            .into_iter()
            .filter(|part| parts.insert((part.native, part.part)))
            .count();
        span.record("output.scenery.fragments.count", changed);
    });
}

fn queue_command(command: Command, outbound: &Commands, metrics: &Metrics) -> bool {
    let span = tracing::info_span!(
        "bot.command.send",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = command.battle,
        input.entity_id = command.bot,
        input.request_id = command.request,
        input.command.kind = command.action.name(),
        otel.kind = "producer",
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    match outbound.try_send((span.clone(), command.action.into())) {
        Ok(()) => {
            span.record("output.outcome", "queued");
            metrics.command("queued", command.action.name());
            true
        }
        Err(error) => {
            let outcome = match error {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "queue_closed",
            };
            metrics.command(outcome, command.action.name());
            failed(&span, outcome);
            false
        }
    }
}

#[cfg(test)]
mod firing;
