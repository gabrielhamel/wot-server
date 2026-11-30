use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::Vec3Swizzles;
use tokio::{sync::mpsc, task::JoinSet};
use tokio_stream::wrappers::ReceiverStream;
use wot_battles::contract::bots::BotMap;
use wot_bot_protocol::{
    BattleStarted, ClientMessage, Command, Drive, Loadout, Poses, Register, Seat, State, Vector3,
    bot_connector_client::BotConnectorClient, client_message, command::Action,
    server_message::Message,
};
use wot_resources::ResourceBundle;

use crate::controller::{Controller, Environment, Layout, Settings, vec};

type SeatKey = (u32, u32);
type MapKey = (i32, String);

pub(crate) async fn run(endpoint: String, name: String, resources: ResourceBundle) -> Result<()> {
    let mut client = BotConnectorClient::connect(endpoint).await?;
    let (outbound, receiver) = mpsc::channel(128);
    outbound
        .send(ClientMessage {
            message: Some(client_message::Message::Register(Register {
                display_name: name,
            })),
        })
        .await?;
    let mut input = client
        .open(ReceiverStream::new(receiver))
        .await?
        .into_inner();
    let mut seats = HashMap::<SeatKey, Bot>::new();
    let mut maps = HashMap::<MapKey, MapGeometry>::new();
    let mut loaders = JoinSet::new();
    loop {
        tokio::select! {
            message = input.message() => {
                let Some(message) = message? else { break };
                let Some(event) = message.message else { continue };
                if let Message::Registered(registration) = event {
                    tracing::info!(connector = %registration.session_id, "Registered QuickyBaby");
                    continue;
                }
                let Some(seat) = message.seat else { continue };
                let key = (seat.battle_id, seat.bot_id);
                match event {
                    Message::BattleStarted(started) => {
                        let bot = Bot::new(started)?;
                        if !maps.contains_key(&bot.map) {
                            let (id, geometry) = bot.map.clone();
                            let resources = resources.clone();
                            let span = tracing::info_span!("bot.load_map", ddd.bounded_context.name = "battles", input.arena_type_id = id);
                            loaders.spawn_blocking(move || span.in_scope(|| {
                                let result = BotMap::load(&resources, &geometry, id);
                                ((id, geometry), result)
                            }));
                            maps.insert(bot.map.clone(), MapGeometry::Loading);
                        }
                        seats.insert(key, bot);
                        tracing::info!(battle = seat.battle_id, bot = seat.bot_id, "Received battle assignment");
                    }
                    Message::StateChanged(update) => {
                        if let Some(bot) = seats.get_mut(&key) && let Some(state) = update.state {
                            bot.state = state;
                        }
                    }
                    Message::Poses(poses) => {
                        if let Some(bot) = seats.get_mut(&key)
                            && let Some(MapGeometry::Ready(map)) = maps.get(&bot.map)
                        {
                            bot.update(seat, map.as_ref(), poses, &outbound);
                        }
                    }
                    Message::BattleEnded(_) | Message::SeatClosed(_) => {
                        seats.remove(&key);
                        maps.retain(|map, loaded| matches!(loaded, MapGeometry::Loading) || seats.values().any(|bot| &bot.map == map));
                    }
                    Message::CommandResult(result) => {
                        if let Some(bot) = seats.get_mut(&key) && result.tick.is_none() {
                            bot.previous_drive = None;
                            bot.previous_aim = None;
                        }
                    }
                    Message::Registered(_) | Message::Combat(_) => {}
                }
            }
            Some(loaded) = loaders.join_next() => {
                let (key, geometry) = loaded?;
                if seats.values().any(|bot| bot.map == key) {
                    let geometry = match geometry {
                        Ok(map) => MapGeometry::Ready(Box::new(map)),
                        Err(error) => {
                            tracing::error!(arena_type = key.0, %error, "Could not load QuickyBaby map geometry");
                            MapGeometry::Unavailable
                        }
                    };
                    maps.insert(key, geometry);
                } else {
                    maps.remove(&key);
                }
            }
        }
    }
    Ok(())
}

enum MapGeometry {
    Loading,
    Ready(Box<BotMap>),
    Unavailable,
}

struct Bot {
    map: MapKey,
    layout: Layout,
    loadout: Loadout,
    settings: Settings,
    state: State,
    controller: Controller,
    previous_drive: Option<Drive>,
    previous_aim: Option<Vector3>,
    request_id: u64,
}

impl Bot {
    fn new(started: BattleStarted) -> Result<Self> {
        let layout = started
            .layout
            .context("Bot assignment is missing the map layout")?;
        let [first, second] = layout.team_spawns.as_slice() else {
            anyhow::bail!("Bot assignment must contain two team spawns");
        };
        Ok(Self {
            map: (started.map_id, started.map_resource),
            layout: Layout {
                bounds: [
                    vec(layout.min.context("Bot map has no minimum bounds")?).xz(),
                    vec(layout.max.context("Bot map has no maximum bounds")?).xz(),
                ],
                spawns: [vec(*first).xz(), vec(*second).xz()],
            },
            loadout: started
                .loadout
                .context("Bot assignment is missing its loadout")?,
            settings: Settings::from_parameters(&started.bot_parameters),
            state: started
                .state
                .context("Bot assignment is missing its initial state")?,
            controller: Controller::default(),
            previous_drive: None,
            previous_aim: None,
            request_id: 0,
        })
    }

    fn update(
        &mut self,
        seat: Seat,
        map: &BotMap,
        poses: Poses,
        outbound: &mpsc::Sender<ClientMessage>,
    ) {
        let span = tracing::debug_span!(
            "bot.decide",
            ddd.bounded_context.name = "battles",
            input.battle.id = seat.battle_id,
            input.entity_id = seat.bot_id,
            input.arena.tick = poses.tick,
            output.target.entity_id = tracing::field::Empty,
            output.outcome = tracing::field::Empty
        );
        span.in_scope(|| {
            let env = Environment {
                settings: &self.settings,
                layout: &self.layout,
                map,
                loadout: &self.loadout,
            };
            let Some(decision) = self.controller.decide(&env, &self.state, &poses) else {
                return;
            };
            span.record("output.target.entity_id", decision.target);
            span.record("output.outcome", decision.outcome);
            for action in decision.into_actions(self.previous_drive) {
                let drive = if let Action::Drive(drive) = action {
                    Some(drive)
                } else {
                    None
                };
                let aim = if let Action::AimWorld(point) = action {
                    Some(point)
                } else {
                    None
                };
                if aim.is_some() && aim == self.previous_aim {
                    continue;
                }
                let Some(request_id) = self.request_id.checked_add(1) else {
                    return;
                };
                let message = client_message::Message::Command(Command {
                    seat: Some(seat),
                    request_id,
                    action: Some(action),
                });
                if outbound
                    .try_send(ClientMessage {
                        message: Some(message),
                    })
                    .is_err()
                {
                    break;
                }
                self.request_id = request_id;
                if let Some(drive) = drive {
                    self.previous_drive = Some(drive);
                }
                if let Some(aim) = aim {
                    self.previous_aim = Some(aim);
                }
            }
        });
    }
}
