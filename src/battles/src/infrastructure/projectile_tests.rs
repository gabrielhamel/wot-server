use super::*;

mod accuracy_hud;
mod auto_aim;
mod chat;
mod engine_audio;
mod falling;
mod flight;
mod hazards;
mod lifecycle;
mod observer_camera;
mod overturn;
mod pressure;
mod radio_visibility;
mod ramming;
mod ramming_feedback;
mod simultaneous_ramming;
mod spectator_hud;
mod tactical_pings;
use crate::{
    application::{
        BattleParticipant,
        bots::{BotCombatEvent, BotDevice, BotDeviceChange},
    },
    domain::round::RoundWinner,
    infrastructure::{
        avatar::ShotResult,
        delivery::{BattlePositions, QueuedDelivery},
        worker::BattleOutput,
    },
};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use tracing_subscriber::prelude::*;
use wot_platform::mercury::{
    app::client::element::arena::{ApplyNrlUnlink, ArenaEntityProperties, NrlCreateNode, NrlData},
    net::{
        codec::Codec,
        element::{Element, SimpleElement},
    },
};
use wot_shared_kernel::{
    ArmorMesh, ArmorPlate, ArmorTriangle, ExplosiveShell, GunLoading, GunPerformance, MountedArmor,
    ShellBallistics, ShellEffects, ShellKind, ShellStun, VehiclePerformance,
};

const SHOOTER: ParticipantId = ParticipantId(1);
const VICTIM: ParticipantId = ParticipantId(2);
const NEARBY_VICTIM: ParticipantId = ParticipantId(3);

fn projectile_battle(teams: &[u8]) -> (u32, Battle, Arc<ArenaWire>) {
    prepare_projectile_battle(teams, BattleParameters::default(), None)
}

fn battle_runtime() -> BattleRuntime {
    let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
    let dispatch = Arc::new(ScriptDispatch::new(
        wot_platform::mercury::script::load(&resources).unwrap(),
    ));
    BattleRuntime::load(dispatch, &resources).unwrap()
}

fn battle_launch(
    teams: &[u8],
    parameters: BattleParameters,
    last_bot: Option<crate::contract::BotBehavior>,
) -> (BattleLaunch, Vec<BattleEntityIds>) {
    (
        BattleLaunch {
            parameters,
            arena_type: (1 << 16) | 5,
            duration: Duration::from_secs(60),
            mode: BattleMode::Training,
            participants: teams
                .iter()
                .enumerate()
                .map(|(index, &team)| {
                    let player = index as u64 + 1;
                    let mut vehicle = Entrant::sample().vehicle;
                    vehicle.performance = Some(profile());
                    let bot_behavior = last_bot.filter(|_| index + 1 == teams.len());
                    BattleParticipant {
                        id: if bot_behavior.is_some() {
                            ParticipantId::bot(player as u32 * 10 + 2)
                        } else {
                            ParticipantId(player)
                        },
                        account_id: player as i64,
                        name: format!("Player {player}"),
                        team,
                        tactical_unit: None,
                        is_host: index == 0,
                        observer: false,
                        bot_behavior,
                        customization_display_type: 0,
                        vehicle,
                    }
                })
                .collect(),
        },
        (1..=teams.len() as u32)
            .map(|player| BattleEntityIds {
                avatar: player * 10 + 1,
                vehicle: player * 10 + 2,
                info: player * 10 + 3,
            })
            .collect(),
    )
}

#[test]
fn random_launch_requires_fifteen_combatants_on_each_team() {
    use crate::contract::RANDOM_TEAM_SIZE;
    let teams: Vec<_> = (0..RANDOM_TEAM_SIZE).flat_map(|_| [1, 2]).collect();
    let (mut launch, ids) = battle_launch(&teams, Default::default(), None);
    launch.mode = BattleMode::Random { battle_level: 5 };
    assert_eq!(launch.validate(ids.len()), Ok(()));
    launch.participants[0].observer = true;
    assert_eq!(
        launch.validate(ids.len()),
        Err(BattleLaunchRejection::InvalidRoster)
    );
    launch.participants[0].observer = false;
    launch.participants[0].team = 2;
    assert_eq!(
        launch.validate(ids.len()),
        Err(BattleLaunchRejection::InvalidRoster)
    );
    launch.participants.pop();
    assert_eq!(
        launch.validate(ids.len() - 1),
        Err(BattleLaunchRejection::InvalidRoster)
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn preparation_rejects_an_oversized_arena_clock_and_accepts_the_next_launch() {
    use crate::contract::BattleWorker;
    use tokio::{runtime::Handle, time::timeout};

    async fn prepare(worker: &mut BattleWorker, duration: Duration) -> BattlePreparation {
        let (mut launch, ids) = battle_launch(&[1, 2], Default::default(), None);
        launch.duration = duration;
        let id = worker.prepare(launch, ids).unwrap();
        timeout(Duration::from_secs(30), async {
            loop {
                if let Some(result) = worker.try_prepared() {
                    assert_eq!(result.request, id);
                    break result.result.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap()
    }

    let handle = Handle::current();
    let mut worker = battle_runtime().spawn_worker(
        &handle,
        std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
    );
    let full_clock = Duration::from_secs(u64::from(u32::MAX) / 10);
    assert!(matches!(
        prepare(&mut worker, full_clock).await,
        BattlePreparation::Rejected(BattleLaunchRejection::InvalidRoundLength)
    ));
    let BattlePreparation::Ready(battle) = prepare(&mut worker, Duration::from_secs(60)).await
    else {
        panic!("expected prepared arena");
    };
    assert_eq!(battle.id(), 1);
    tokio::task::spawn_blocking(move || worker.shutdown(&handle))
        .await
        .unwrap()
        .unwrap();
}

pub(super) fn prepare_projectile_battle(
    teams: &[u8],
    parameters: BattleParameters,
    last_bot: Option<crate::contract::BotBehavior>,
) -> (u32, Battle, Arc<ArenaWire>) {
    let mut runtime = battle_runtime();
    let wire = runtime.wire.clone().unwrap();
    let (launch, ids) = battle_launch(teams, parameters, last_bot);
    let BattlePreparation::Ready(prepared) = runtime.prepare(launch, ids).unwrap() else {
        panic!("expected prepared arena")
    };
    let crate::contract::PreparedBattle { id, mut battle } = *prepared;
    battle.round.phase = RoundPhase::Battle;
    battle.ground = Arc::new(terrain::Terrain::flat());
    battle.obstacles = obstacles::Scenery::default();
    let visible = battle
        .players
        .values()
        .map(|participant| participant.vehicle.entity_id)
        .collect::<HashSet<_>>();
    for (&id, participant) in &mut battle.players {
        participant.visible_vehicles = visible.clone();
        participant.ready = true;
        participant.entered = participant.entry.is_some();
        participant.tank.position = if id == SHOOTER {
            Vec3::ZERO
        } else {
            Vec3::new(2.0, 0.0, 3.0)
        };
        participant.tank.yaw = 0.0;
        participant.tank.set_hull_tilt(Vec3::ZERO);
    }
    (id, battle, wire)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn finished_round_returns_the_roster_in_one_output_and_rejects_late_entry() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    let loading = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
    loading.entered = false;
    loading.entry_pending = true;
    assert!(battle.round.advance(battle.round.deadline, false));
    let now = battle.round.deadline;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id), (NEARBY_VICTIM, id)].into(),
        wire: Some(wire),
    };
    let (outbox, mut outputs) = tokio::sync::mpsc::channel(4);
    let mut delivery = QueuedDelivery::new(
        std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
        outbox,
    );
    assert_eq!(simulation.tick_with_delivery(&mut delivery, now), [id]);
    simulation.return_round(&mut delivery, id);
    assert!(simulation.active.is_empty());
    assert!(simulation.engagements.is_empty());
    let BattleOutput::RoundReturn { participants, .. } = outputs.try_recv().unwrap() else {
        panic!("expected one round return");
    };
    let mut participants = participants.into_iter().collect::<HashMap<_, _>>();
    for participant in [SHOOTER, VICTIM] {
        assert!(matches!(
            participants.remove(&participant),
            Some(ParticipantDeparture::Entered)
        ));
    }
    assert!(matches!(
        participants.remove(&NEARBY_VICTIM),
        Some(ParticipantDeparture::Loading)
    ));
    assert!(participants.is_empty());

    simulation
        .complete_entry(
            &mut delivery,
            NEARBY_VICTIM,
            id,
            Err(anyhow::anyhow!("stale")),
        )
        .unwrap();
    assert!(
        outputs.try_recv().is_err(),
        "round close and stale entry sent extra deliveries"
    );
}

#[derive(Default)]
struct ImpactDelivery {
    observer_huds: delivery::ObserverHuds,
    avatar_properties: Vec<(ParticipantId, u8, Vec<u8>)>,
    reject_avatar_property: Option<(ParticipantId, u8)>,
    indicators: Vec<(ParticipantId, AvatarUpdate)>,
    stickers: Vec<(ParticipantId, Vec<u8>)>,
    tracers: Vec<(i32, bool, f32)>,
    tracer_paths: Vec<(Vec3, Vec3)>,
    ground_impacts: Vec<Vec3>,
    enemy_artillery_impacts: Vec<(ParticipantId, Vec3)>,
    scene_impact_recipients: Vec<ParticipantId>,
    scene_impact_details: Vec<(i32, u8, Vec<u32>)>,
    tracer_recipients: Vec<ParticipantId>,
    received_tracers: Vec<(ParticipantId, AvatarUpdate)>,
    stops: Vec<i32>,
    stop_endpoints: Vec<Vec3>,
    health_changes: Vec<u32>,
    round_results: Vec<(ParticipantId, i8, u8, usize)>,
    heals: Vec<(ParticipantId, u32, Vec<ScriptValue>)>,
    fire_damage: Vec<(ParticipantId, Vec<ScriptValue>)>,
    fall_health: Vec<(ParticipantId, u32, Vec<ScriptValue>)>,
    reject_fall_health: Option<ParticipantId>,
    ramming_health: Vec<(ParticipantId, u32, Vec<ScriptValue>)>,
    ramming_effects: Vec<(ParticipantId, u32, Vec<ScriptValue>)>,
    ramming_logs: Vec<(ParticipantId, avatar::BattleEvent)>,
    reject_ramming_effect: Option<ParticipantId>,
    reject_hud: Option<ParticipantId>,
    disconnected: Vec<ParticipantId>,
    messenger: Vec<(ParticipantId, i16, u16, avatar::MessengerArgs)>,
    fire_logs: Vec<(ParticipantId, avatar::BattleEvent)>,
    damage_logs: usize,
    damage_event_recipients: Vec<(ParticipantId, u8)>,
    feedback_events: Vec<(ParticipantId, avatar::BattleEvent)>,
    shot_results: Vec<(ParticipantId, ShotResult)>,
    shooter_impact_order: Vec<&'static str>,
    viewpoints: Vec<(ParticipantId, u32)>,
    reject_viewpoint: Option<ParticipantId>,
    auto_aim_losses: Vec<(ParticipantId, u8)>,
    reject_auto_aim_loss: Option<ParticipantId>,
    track_updates: Vec<(ParticipantId, u8, Vec<u8>)>,
    device_changes: Vec<(ParticipantId, BotDevice, BotDeviceChange, Option<u32>)>,
    impacts: Vec<(ParticipantId, Vec<ScriptValue>)>,
    reject_nrl_node: Option<[u8; 2]>,
    positions: Option<BattlePositions>,
}

impl ArenaDelivery for ImpactDelivery {
    fn observer_huds(&mut self) -> &mut delivery::ObserverHuds {
        &mut self.observer_huds
    }

    fn bot_combat(&mut self, recipient: ParticipantId, event: BotCombatEvent) {
        if let BotCombatEvent::DeviceChanged {
            device,
            change,
            attacker,
        } = event
        {
            self.device_changes
                .push((recipient, device, change, attacker));
        }
    }

    fn disconnect(&mut self, participant: ParticipantId) {
        assert_eq!(
            self.reject_ramming_effect
                .or(self.reject_hud)
                .or(self.reject_fall_health)
                .or(self.reject_auto_aim_loss)
                .or(self.reject_viewpoint)
                .or(self.reject_avatar_property.map(|(recipient, _)| recipient)),
            Some(participant),
            "Unexpected disconnect"
        );
        self.disconnected.push(participant);
    }

    fn bootstrap(
        &mut self,
        _: ParticipantId,
        _: wire::EntryBootstrap,
        _: CreateArenaEntity,
        _: u32,
    ) -> std::io::Result<()> {
        Ok(())
    }

    fn enable_arena_cell(&mut self, _: ParticipantId, _: u32) -> std::io::Result<()> {
        Ok(())
    }

    fn send_avatar(
        &mut self,
        recipient: ParticipantId,
        update: AvatarUpdate,
    ) -> std::io::Result<()> {
        match update {
            AvatarUpdate::RoundFinished { winner, reason } => {
                self.round_results
                    .push((recipient, winner, reason, self.track_updates.len()));
            }
            AvatarUpdate::Messenger {
                action,
                request,
                args,
            } => {
                self.messenger.push((recipient, action, request, args));
            }
            AvatarUpdate::HitDirection { .. } => {
                let _delivery = tracing::info_span!("test.hit_direction_delivery").entered();
                self.indicators.push((recipient, update));
            }
            AvatarUpdate::BattleEvents(events) => {
                let _delivery =
                    tracing::info_span!("test.hud_delivery", count = events.len()).entered();
                if self.reject_hud == Some(recipient) {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                for event in events {
                    if !matches!(event.eventType, 7 | 10) {
                        self.feedback_events.push((recipient, event));
                        continue;
                    }
                    self.damage_logs += 1;
                    self.damage_event_recipients
                        .push((recipient, event.eventType));
                    if (event.details >> 17) & 255 == 1 {
                        self.fire_logs.push((recipient, event));
                    } else if (event.details >> 17) & 255
                        == u64::from(avatar::RAMMING_ATTACK_REASON)
                    {
                        self.ramming_logs.push((recipient, event));
                    }
                }
            }
            AvatarUpdate::Viewpoint { vehicle, .. } => {
                let _delivery = tracing::info_span!("test.viewpoint_delivery").entered();
                if self.reject_viewpoint == Some(recipient) {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                self.viewpoints.push((recipient, vehicle));
            }
            AvatarUpdate::AutoAimLost { reason } => {
                let _delivery = tracing::info_span!("test.auto_aim_loss_delivery").entered();
                if self.reject_auto_aim_loss == Some(recipient) {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                self.auto_aim_losses.push((recipient, reason));
            }
            AvatarUpdate::ShotResults(results) => {
                if recipient == SHOOTER {
                    self.shooter_impact_order.push("showShotResults");
                }
                let _delivery =
                    tracing::info_span!("test.shot_result_delivery", targets = results.len())
                        .entered();
                self.shot_results
                    .extend(results.into_iter().map(|result| (recipient, result)));
            }
            AvatarUpdate::EnemyArtilleryImpact(endpoint) => {
                tracing::info_span!("test.artillery_marker_delivery", recipient = recipient.0)
                    .in_scope(|| {});
                self.enemy_artillery_impacts.push((recipient, endpoint));
            }
            AvatarUpdate::Tracer {
                id,
                ricochet,
                range,
                start,
                velocity,
                ..
            } => {
                tracing::info_span!("test.tracer_recipient_delivery", recipient = recipient.0)
                    .in_scope(|| {});
                self.tracer_recipients.push(recipient);
                if recipient == SHOOTER {
                    let _delivery = tracing::info_span!("test.tracer_delivery").entered();
                    self.tracers.push((id, ricochet, range));
                    self.tracer_paths.push((start, velocity));
                }
                self.received_tracers.push((recipient, update));
            }
            AvatarUpdate::Impact {
                id,
                endpoint,
                material,
                destructibles,
                ..
            } => {
                self.scene_impact_recipients.push(recipient);
                if recipient != SHOOTER {
                    return Ok(());
                }
                let _delivery = tracing::info_span!("test.scene_impact_delivery").entered();
                self.shooter_impact_order.push("explodeProjectile");
                self.ground_impacts.push(endpoint);
                self.scene_impact_details
                    .push((id, material, destructibles));
            }
            AvatarUpdate::StopTracer { id, endpoint } if recipient == SHOOTER => {
                self.shooter_impact_order.push("stopTracer");
                self.stops.push(id);
                self.stop_endpoints.push(endpoint);
            }
            _ => {}
        }
        Ok(())
    }

    fn send_arena_element<E: SimpleElement + Send + 'static>(
        &mut self,
        recipient: ParticipantId,
        element: E,
    ) -> std::io::Result<()> {
        if matches!(
            E::ID,
            NrlData::ID
                | ArenaEntityProperties::ID
                | NrlCreateNode::ID
                | ApplyNrlUnlink::ID
                | CreateArenaEntity::ID
                | wot_platform::mercury::app::client::element::arena::SetVehicle::ID
                | wot_platform::mercury::app::client::element::arena::AvatarPosition::ID
                | LeaveArenaEntity::ID
        ) {
            let mut payload = Vec::new();
            element.write(&mut payload, &())?;
            let _delivery = tracing::info_span!("test.track_delivery").entered();
            if E::ID == NrlData::ID
                && self
                    .reject_nrl_node
                    .is_some_and(|node| payload.starts_with(&node))
            {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            self.track_updates.push((recipient, E::ID, payload));
        }
        Ok(())
    }

    fn send_arena_property(
        &mut self,
        recipient: ParticipantId,
        entity: Option<u32>,
        element: u8,
        property: impl Element<()> + Send + 'static,
    ) -> std::io::Result<()> {
        if entity.is_none() {
            let _span = tracing::info_span!("test.avatar_property_delivery").entered();
            if self.reject_avatar_property == Some((recipient, element)) {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            let mut payload = Vec::new();
            assert_eq!(property.write(&mut payload, &())?, element);
            self.avatar_properties.push((recipient, element, payload));
        } else if entity == Some(22) {
            let _delivery = tracing::info_span!("test.damage_sticker_delivery").entered();
            let mut payload = Vec::new();
            property.write(&mut payload, &())?;
            self.stickers.push((recipient, payload));
        }
        Ok(())
    }

    fn arena_vehicle_method(
        &mut self,
        recipient: ParticipantId,
        entity: u32,
        name: &str,
        args: Vec<ScriptValue>,
    ) -> std::io::Result<()> {
        if name == "showRammingEffect" {
            let _delivery = tracing::info_span!("test.ramming_effect_delivery").entered();
            if self.reject_ramming_effect == Some(recipient) {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            self.ramming_effects.push((recipient, entity, args));
            return Ok(());
        }
        if name == "onHealthChanged" {
            let _delivery = tracing::info_span!("test.health_delivery").entered();
            self.health_changes.push(entity);
            if args.get(3) == Some(&ScriptValue::UInt8(1)) {
                self.fire_damage.push((recipient, args));
            } else if args.get(3) == Some(&ScriptValue::UInt8(avatar::RAMMING_ATTACK_REASON)) {
                self.ramming_health.push((recipient, entity, args));
            } else if args.get(3)
                == Some(&ScriptValue::UInt8(avatar::WORLD_COLLISION_ATTACK_REASON))
            {
                if self.reject_fall_health == Some(recipient) {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                self.fall_health.push((recipient, entity, args));
            } else if args.get(3) == Some(&ScriptValue::UInt8(avatar::NO_ATTACK_REASON)) {
                self.heals.push((recipient, entity, args));
            }
            return Ok(());
        }
        if recipient == SHOOTER {
            match name {
                "showDamageFromShot" => self.shooter_impact_order.push("showDamageFromShot"),
                "showDamageFromExplosion" => {
                    self.shooter_impact_order.push("showDamageFromExplosion")
                }
                _ => {}
            }
        }
        if name == "showDamageFromShot" {
            let _delivery = tracing::info_span!("test.impact_delivery").entered();
            self.impacts.push((recipient, args));
        }
        Ok(())
    }

    fn publish_positions(&mut self, positions: BattlePositions) {
        self.positions = Some(positions);
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn blocked_impacts_publish_direction_and_vehicle_marks() {
    use crate::domain::vehicle::Aim;

    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    tank.performance.as_mut().unwrap().gun.shell_effects.insert(
        10,
        ShellEffects {
            caliber_mm: 20.0,
            pierced_sticker: Some(12),
            resisted_sticker: Some(1),
            prefab_index: 2,
            ..ShellEffects::default()
        },
    );
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("hit-direction-test")));
    tracing::subscriber::with_default(subscriber, || {
        for (i, (ricochet_cos, damage_factor, hit_effect)) in
            [(0.0, 1.0, 3), (0.9, 1.0, 2), (0.0, 0.0, 3)]
                .into_iter()
                .enumerate()
        {
            let now = battle.started_at + Duration::from_secs(i as u64 * 2);
            let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
            let hull = target.performance.as_mut().unwrap().armor[1]
                .as_mut()
                .unwrap();
            for triangle in &mut Arc::get_mut(&mut hull.mesh).unwrap().triangles {
                triangle.plate.ricochets = true;
                triangle.plate.damage_factor = damage_factor;
            }
            let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let gun = &mut tank.performance.as_mut().unwrap().gun;
            gun.shell_ballistics.insert(
                10,
                ShellBallistics {
                    kind: ShellKind::ArmorPiercing,
                    caliber_mm: 20.0,
                    penetration_mm: [1.0; 2],
                    penetration_randomization: 0.0,
                    damage_randomization: 0.0,
                    uniform_penetration: true,
                    uniform_damage: true,
                    far_damage: 100.0,
                    damage_limited_range: f32::INFINITY,
                    device_damage: [0.0; 2],
                    explosive: None,
                    speed: 100.0,
                    gravity: 0.0,
                    normalization: 0.0,
                    ricochet_cos,
                    device_protection: Default::default(),
                    trace_ricochet: true,
                    obstacle_damage: None,
                    obstacle_penetration_loss: None,
                },
            );
            let bearing = 1.5_f32.atan2(3.0 + 0.25 * i as f32);
            tank.aim_at(Aim::HullAngles {
                yaw: bearing,
                pitch: 0.0,
            });
            tank.advance_gun(1.0);
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_secs(1));
            let [
                (
                    VICTIM,
                    AvatarUpdate::HitDirection {
                        yaw,
                        attacker: 12,
                        damage: 100,
                        criticals: 0,
                        blocked: true,
                        explosive: false,
                        victim: 22,
                    },
                ),
            ] = delivery.indicators.as_slice()
            else {
                panic!("Expected one blocked hit direction for the victim");
            };
            assert!((*yaw - bearing).abs() < 0.001);
            assert_eq!(battle.players[&VICTIM].tank.health, 100);
            assert!(delivery.health_changes.is_empty());
            assert_eq!(delivery.damage_logs, 0);
            let [(VICTIM, blocked)] = delivery.feedback_events.as_slice() else {
                panic!("Expected one blocked-damage feedback entry");
            };
            assert_eq!(blocked.eventType, 5);
            assert_eq!(blocked.targetID.0, 12);
            assert_eq!((blocked.details >> 25) & 65535, 100);
            delivery.feedback_events.clear();
            delivery.indicators.clear();
            delivery.stickers.sort_by_key(|(recipient, _)| recipient.0);
            let [(SHOOTER, shooter_marks), (VICTIM, victim_marks)] = delivery.stickers.as_slice()
            else {
                panic!("Expected the vehicle sticker array for both viewers");
            };
            assert_eq!(shooter_marks, victim_marks);
            assert_eq!(victim_marks[0] as usize, i + 1);
            assert_eq!(victim_marks.len(), 1 + 16 * (i + 1));
            let mark = &victim_marks[1 + 16 * i..];
            assert_eq!(&mark[..4], &[0; 4]);
            assert_eq!(mark[4], 1);
            assert_eq!(mark[5], 1);
            assert_ne!(mark[6..9], mark[9..12]);
            assert_eq!(
                u32::from_le_bytes(mark[12..].try_into().unwrap()),
                (2 << 24) | (200 << 8) | (2 << 4) | hit_effect,
            );
            delivery.stickers.clear();
        }
        battle.players.get_mut(&SHOOTER).unwrap().pending_reload = None;
    });

    let spans = exporter.get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key, value| {
        span.attributes
            .iter()
            .any(|field| field.key.as_str() == key && field.value.to_string() == value)
    };
    let child_of = |child: &opentelemetry_sdk::trace::SpanData,
                    parent: &opentelemetry_sdk::trace::SpanData| {
        child.parent_span_id == parent.span_context.span_id()
            && child.span_context.trace_id() == parent.span_context.trace_id()
    };
    for (outcome, count) in [
        ("armor_blocked", "1"),
        ("ricochet", "2"),
        ("screen_blocked", "3"),
    ] {
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot" && has(span, "output.outcome", outcome))
            .unwrap();
        assert!(has(shot, "output.damage", "0"));
        assert!(has(shot, "output.hit_direction.blocked", "true"));
        assert!(has(shot, "output.hit_direction.damage", "100"));
        assert!(has(shot, "output.damage_stickers.count", count));
        let stickers: Vec<_> = spans
            .iter()
            .filter(|span| span.name == "battles.damage_stickers" && child_of(span, shot))
            .collect();
        assert_eq!(stickers.len(), 2);
        for sticker in stickers {
            assert!(has(sticker, "input.entity_id", "22"));
            assert!(has(sticker, "input.damage_stickers.count", count));
            assert!(
                spans
                    .iter()
                    .any(|delivery| delivery.name == "test.damage_sticker_delivery"
                        && child_of(delivery, sticker))
            );
        }
        assert_eq!(
            spans
                .iter()
                .filter(|delivery| delivery.name == "test.hit_direction_delivery"
                    && child_of(delivery, shot))
                .count(),
            1,
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn ricochet_retains_the_shot_id_and_remaining_range_across_visible_vehicle_contacts() {
    for (first_part, second_part, second_target, second_entity, distance, penetrates) in [
        (2, 1, VICTIM, 22, 0.75, true),
        (1, 2, VICTIM, 22, 0.75, true),
        (2, 1, NEARBY_VICTIM, 32, 0.99, true),
        (2, 1, NEARBY_VICTIM, 32, 15.0, true),
        (2, 1, NEARBY_VICTIM, 32, 98.0, false),
    ] {
        let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
        for participant in [VICTIM, NEARBY_VICTIM] {
            battle
                .players
                .get_mut(&participant)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .armor = Default::default();
        }
        let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        let gun = &mut shooter.performance.as_mut().unwrap().gun;
        gun.shell_damage.insert(10, 40);
        gun.shell_ballistics.insert(
            10,
            ShellBallistics {
                kind: ShellKind::ArmorPiercing,
                caliber_mm: 100.0,
                penetration_mm: [90.0; 2],
                penetration_randomization: 0.0,
                damage_randomization: 0.0,
                uniform_penetration: false,
                uniform_damage: false,
                far_damage: 40.0,
                damage_limited_range: f32::INFINITY,
                device_damage: [0.0; 2],
                explosive: None,
                speed: 100.0,
                gravity: 0.0,
                normalization: 0.0,
                ricochet_cos: 70.0_f32.to_radians().cos(),
                device_protection: Default::default(),
                trace_ricochet: true,
                obstacle_damage: None,
                obstacle_penetration_loss: None,
            },
        );
        let ray = shooter.gun_ray();
        let contact = ray.origin + ray.direction * 3.0;
        let normal = Vec3::new(
            15.0_f32.to_radians().cos(),
            0.0,
            -15.0_f32.to_radians().sin(),
        );
        let reflected = Vec3::new(0.5, 0.0, 3.0_f32.sqrt() / 2.0);
        mount_test_plate(&mut battle, VICTIM, first_part, contact, normal, true);
        mount_test_plate(
            &mut battle,
            second_target,
            second_part,
            contact + reflected * distance,
            -reflected,
            false,
        );

        let mut delivery = ImpactDelivery::default();
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ricochet-test")));
        tracing::subscriber::with_default(subscriber, || {
            let now = battle.started_at;
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_millis(32));
            assert_eq!(battle.players[&VICTIM].tank.health, 100);
            assert_eq!(battle.players[&NEARBY_VICTIM].tank.health, 100);
            assert!(matches!(
                delivery.indicators.as_slice(),
                [(
                    VICTIM,
                    AvatarUpdate::HitDirection {
                        blocked: true,
                        victim: 22,
                        ..
                    }
                )]
            ));
            let &[(direct_id, false, _), (reflected_id, true, range)] = delivery.tracers.as_slice()
            else {
                panic!("Expected a direct and a reflected tracer");
            };
            assert_eq!(direct_id, reflected_id);
            for (_, args) in &delivery.impacts {
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("expected ricochet point")
                };
                let [ScriptValue::Dict(point)] = points.as_slice() else {
                    panic!("expected one point")
                };
                let ScriptValue::UInt64(segment) = point["segment"] else {
                    panic!("missing segment")
                };
                let ScriptValue::UInt32(params) = point["params"] else {
                    panic!("missing params")
                };
                assert_eq!((segment as u8, params & 0xf), (1, 2));
            }
            assert!((range - 96.998).abs() < 1e-3);
            assert_eq!(delivery.stops, [direct_id]);

            battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_secs(2));
            if penetrates {
                assert_eq!(battle.players[&second_target].tank.health, 60);
                assert!(matches!(
                    delivery.indicators.get(1),
                    Some((target, AvatarUpdate::HitDirection { blocked: false, damage: 40, victim, .. }))
                        if *target == second_target && *victim == second_entity
                ));
                assert_eq!(delivery.stops, [direct_id, reflected_id]);
                assert_eq!(delivery.health_changes, [second_entity; 3]);
                assert_eq!(delivery.damage_logs, 2);
            } else {
                assert_eq!(battle.players[&second_target].tank.health, 100);
                assert_eq!(delivery.indicators.len(), 1);
                assert_eq!(delivery.stops, [direct_id]);
                assert!(delivery.health_changes.is_empty());
                assert_eq!(delivery.damage_logs, 0);
            }
            battle.players.get_mut(&SHOOTER).unwrap().pending_reload = None;
        });

        let spans = exporter.get_finished_spans().unwrap();
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        let field = |span: &opentelemetry_sdk::trace::SpanData, key: &str| {
            span.attributes
                .iter()
                .rfind(|field| field.key.as_str() == key)
                .map(|field| field.value.to_string())
                .unwrap()
        };
        assert_eq!(field(shot, "output.projectile.ricocheted"), "true");
        let traced_range: f64 = field(shot, "output.projectile.ricochet_range_metres")
            .parse()
            .unwrap();
        assert!((traced_range - 96.998).abs() < 1e-3);
        assert_eq!(
            field(shot, "output.outcome"),
            if penetrates { "penetrated" } else { "ricochet" }
        );
        let children = |name: &str| {
            spans
                .iter()
                .filter(|span| span.name == name)
                .inspect(|span| {
                    assert_eq!(span.parent_span_id, shot.span_context.span_id());
                    assert_eq!(span.span_context.trace_id(), shot.span_context.trace_id());
                })
                .collect::<Vec<_>>()
        };
        let armor = children("battles.resolve_armor");
        assert_eq!(armor.len(), if penetrates { 2 } else { 1 });
        assert_eq!(field(armor[0], "output.outcome"), "ricochet");
        assert_eq!(field(armor[0], "output.part.index"), first_part.to_string());
        if penetrates {
            assert_eq!(field(armor[1], "output.outcome"), "penetrated");
            assert_eq!(
                field(armor[1], "output.part.index"),
                second_part.to_string()
            );
            assert_eq!(
                field(armor[1], "input.target.entity_id"),
                second_entity.to_string()
            );
            assert_eq!(field(armor[1], "output.penetration.remaining_mm"), "17.5");
        }
        assert_eq!(children("test.tracer_delivery").len(), 2);
        assert_eq!(
            children("test.health_delivery").len(),
            if penetrates { 3 } else { 0 }
        );
    }
}

fn mount_test_plate(
    battle: &mut Battle,
    participant: ParticipantId,
    part: usize,
    center: Vec3,
    normal: Vec3,
    ricochets: bool,
) {
    let tank = &mut battle.players.get_mut(&participant).unwrap().tank;
    let (origin, rotation) = tank.armor_pose(part, Vec3::ZERO);
    let across = Vec3::Y.cross(normal).try_normalize().unwrap_or(Vec3::X) * 0.15;
    let up = normal.cross(across);
    let [a, b, c, d] = [-across - up, across - up, across + up, -across + up]
        .map(|offset| rotation.inverse() * (center + offset - origin));
    let padding = Vec3::splat(0.001);
    tank.performance.as_mut().unwrap().armor[part] = Some(MountedArmor {
        offset: Vec3::ZERO,
        mesh: Arc::new(ArmorMesh {
            engine_compartment: None,
            bounds: [
                a.min(b).min(c).min(d) - padding,
                a.max(b).max(c).max(d) + padding,
            ],
            triangles: [[a, b, c], [a, c, d]]
                .map(|vertices| ArmorTriangle {
                    vertices,
                    material: 1,
                    plate: ArmorPlate {
                        uses_spall_liner: true,
                        thickness_mm: 50.0,
                        damage_factor: 1.0,
                        angled: ricochets,
                        ricochets,
                        caliber_ricochet: true,
                        caliber_normalization: false,
                        once: false,
                        device: None,
                    },
                })
                .to_vec(),
        }),
    });
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn ground_explosion_damages_and_stuns_vehicles_only_for_artillery() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let shooter = SHOOTER;
    let victim = VICTIM;
    set_spotting_profile(battle.players.get_mut(&victim).unwrap(), 400.0, 0.0);
    let shot_profile = |artillery: bool| ShellBallistics {
        kind: ShellKind::HighExplosive {
            shield_penetration: false,
            obstacle_penetration: false,
        },
        caliber_mm: 100.0,
        penetration_mm: [100.0; 2],
        penetration_randomization: 0.0,
        damage_randomization: 0.0,
        uniform_penetration: false,
        uniform_damage: false,
        far_damage: 100.0,
        damage_limited_range: f32::INFINITY,
        device_damage: [0.0; 2],
        explosive: Some(ExplosiveShell {
            scenery_radius: 6.0,
            artillery_radius: if artillery { 6.0 } else { 0.0 },
            splash_factor: 0.5,
            edge_factor: 0.05,
            armor_absorption: 1.0,
            stun: artillery.then_some(ShellStun {
                radius: 6.0,
                duration: 10.0,
                guaranteed: 1.0,
                damage_coefficient: 0.0,
                minimum: 1.0,
                turret_traverse: 0.6,
                view_range: 0.75,
                guaranteed_effect: 0.75,
                damage_effect_coefficient: 0.25,
            }),
            ..ExplosiveShell::default()
        }),
        speed: 100.0,
        gravity: if artillery { 20.0 } else { 0.0 },
        normalization: 0.0,
        ricochet_cos: 0.0,
        device_protection: Default::default(),
        trace_ricochet: false,
        obstacle_damage: None,
        obstacle_penetration_loss: None,
    };
    let (outbox, mut receiver) = tokio::sync::mpsc::channel(256);
    let mut delivery = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("explosion-test")));
    let now = battle.started_at;
    tracing::subscriber::with_default(subscriber, || {
        for (i, artillery) in [false, true].into_iter().enumerate() {
            let now = now + Duration::from_secs(i as u64 * 2);
            let tank = &mut battle.players.get_mut(&shooter).unwrap().tank;
            tank.performance
                .as_mut()
                .unwrap()
                .gun
                .shell_ballistics
                .insert(10, shot_profile(artillery));
            tank.aim_at(crate::domain::vehicle::Aim::HullAngles {
                yaw: 0.0,
                pitch: 0.4,
            });
            tank.advance_gun(1.0);
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, shooter, now).unwrap(),
                "launched"
            );
            battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_secs(1));
            let target = &battle.players[&victim];
            assert_eq!(target.tank.health < 100, artillery);
            assert_eq!(target.pending_stun.is_some(), artillery);
            let damage_fraction = f32::from(100 - target.tank.health) / 100.0;
            let expected = if artillery {
                400.0 * (1.0 - 0.25 * (0.75 + 0.25 * damage_fraction))
            } else {
                400.0
            };
            assert!((target.tank.view_range() - expected).abs() < 0.0001);
            battle.advance_spotting(&mut delivery, &wire, id, now + Duration::from_secs(1), &[]);
            assert_eq!(
                battle.players[&victim].last_view_range,
                Some(expected as u16)
            );
        }
        battle.expire_stuns(&mut delivery, &wire, now + Duration::from_secs(20));
        assert!(battle.players[&victim].pending_stun.is_none());
        battle.advance_spotting(&mut delivery, &wire, id, now + Duration::from_secs(20), &[]);
        assert_eq!(battle.players[&victim].last_view_range, Some(400));
        battle.players.get_mut(&shooter).unwrap().pending_reload = None;
    });
    let delivered = std::iter::from_fn(|| receiver.try_recv().ok())
        .filter(|output| matches!(output, BattleOutput::Deliver(_)))
        .count();
    assert!(delivered > 0);
    let spans = exporter.get_finished_spans().unwrap();
    let splash = spans
        .iter()
        .find(|span| {
            span.name == "battles.explosion"
                && span.attributes.iter().any(|field| {
                    field.key.as_str() == "output.explosion.targets"
                        && field.value.to_string() == "1"
                })
        })
        .unwrap();
    assert!(spans.iter().any(|span| span.name == "battles.spotting"
        && span.parent_span_id == splash.span_context.span_id()
        && span.attributes.iter().any(|field| field.key.as_str()
            == "output.view_range_updates.count"
            && field.value.to_string() == "1")));
    let shot = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot"
                && splash.parent_span_id == span.span_context.span_id()
                && splash.span_context.trace_id() == span.span_context.trace_id()
        })
        .unwrap();
    assert!(
        shot.attributes
            .iter()
            .any(|field| field.key.as_str() == "input.shell.gravity_mps2"
                && field.value.to_string() == "20")
    );
}

pub(super) fn prepare_spotting_vehicle(
    player: &mut Participant,
    x: f32,
    view_range: f32,
    threat_search: f32,
) {
    player.tank.position = Vec3::X * x;
    player.vehicle.position = player.tank.position;
    set_spotting_profile(player, view_range, threat_search);
    player.visible_vehicles = HashSet::from([player.vehicle.entity_id]);
    player.minimap_positions.clear();
}

fn set_spotting_profile(player: &mut Participant, view_range: f32, threat_search: f32) {
    player.tank.performance.as_mut().unwrap().spotting = Some(wot_shared_kernel::VehicleSpotting {
        view_range,
        radio_range: 80.0,
        still_concealment: 0.0,
        moving_concealment: 0.0,
        firing_multiplier: 1.0,
        hull_bounds: [-Vec3::ONE, Vec3::ONE],
        hull_offset: Vec3::ZERO,
        turret_offset: Vec3::Y,
        turret_top: 1.0,
        gun_mount: Vec3::ZERO,
        modifiers: wot_shared_kernel::SpottingModifiers {
            threat_search_view_bonus: threat_search,
            ..Default::default()
        },
    });
    player.last_view_range = Some(view_range as u16);
}

pub(super) fn profile() -> VehiclePerformance {
    let plate = ArmorPlate {
        uses_spall_liner: true,
        thickness_mm: 10.0,
        damage_factor: 1.0,
        angled: true,
        ricochets: false,
        caliber_ricochet: false,
        caliber_normalization: false,
        once: false,
        device: None,
    };
    let corners = [
        Vec3::new(-0.5, 0.0, -1.0),
        Vec3::new(-0.5, 2.0, -1.0),
        Vec3::new(-0.5, 2.0, 1.0),
        Vec3::new(-0.5, 0.0, 1.0),
    ];
    let [a, b, c, d] = corners;
    let armor = ArmorMesh {
        engine_compartment: None,
        bounds: [Vec3::new(-0.5, 0.0, -1.0), Vec3::new(0.5, 2.0, 1.0)],
        triangles: [[a, b, c], [a, c, d]]
            .map(|vertices| ArmorTriangle {
                vertices,
                plate,
                material: 1,
            })
            .to_vec(),
    };
    VehiclePerformance {
        artillery: false,
        forward_speed: 10.0,
        reverse_speed: 5.0,
        hull_traverse: 1.0,
        mobility: Default::default(),
        ramming: Default::default(),
        turret_bounds: None,
        turret_pivot: None,
        armor: [
            None,
            Some(MountedArmor {
                offset: Vec3::ZERO,
                mesh: Arc::new(armor),
            }),
            None,
            None,
        ],
        spotting: None,
        spotting_crew: None,
        device_health: Default::default(),
        crew_hit_chance_factor: 1.0,
        gunner_materials: vec![],
        gun: GunPerformance {
            turret_traverse: 1.0,
            gun_traverse: 1.0,
            yaw_limits: None,
            min_pitch: vec![(0.0, -0.5), (1.0, -0.5)],
            max_pitch: vec![(0.0, 0.5), (1.0, 0.5)],
            aiming_time: 1.0,
            base_dispersion_angle: None,
            dispersion_turret_rotation: 0.0,
            dispersion_after_shot: 0.0,
            dispersion_multiplier: 1.0,
            dispersion_additive_multiplier: 1.0,
            dispersion_while_damaged: 1.0,
            shot_position: None,
            barrel_tip_z: None,
            overturned_shot_interval_factor: 1.0,
            loading: GunLoading {
                capacity: 1,
                reload_time: 1.0,
                intra_clip_time: 0.0,
                forced_reload_time: 0.0,
                autoreload_times: Vec::new(),
            },
            shell_damage: [(10, 100)].into(),
            shell_ranges: [(10, 100.0)].into(),
            shell_effects: Default::default(),
            shell_ballistics: Default::default(),
        },
    }
}

fn break_device(
    device: wot_shared_kernel::Device,
    repair_seconds: f32,
) -> crate::domain::devices::DeviceStrike {
    crate::domain::devices::DeviceStrike {
        explosion: false,
        device,
        can_ignite_engine: false,
        damage: 10,
        health: Some(wot_shared_kernel::DeviceHealth {
            maximum: 10,
            repaired: 5,
            repair_seconds,
            fire_chance: 0.0,
        }),
        impact: crate::domain::armor::ImpactSegment {
            part: 0,
            start: [0; 3],
            end: [0; 3],
        },
    }
}

fn owner_hud_updates(
    delivery: &ImpactDelivery,
    wire: &ArenaWire,
    owner: ParticipantId,
    name: &str,
) -> Vec<ScriptValue> {
    let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let (index, property) = own
        .properties
        .iter()
        .enumerate()
        .find(|(_, property)| property.name.as_ref() == name)
        .unwrap();
    let node = (1026 + index as u16).to_be_bytes();
    delivery
        .track_updates
        .iter()
        .filter_map(|(recipient, id, bytes)| {
            if *id != NrlData::ID || !bytes.starts_with(&node) {
                return None;
            }
            assert_eq!(*recipient, owner);
            let mut body = &bytes[4..];
            assert_eq!(usize::from(bytes[3]), body.len());
            Some(ScriptValue::read(&mut body, &property.ty).unwrap())
        })
        .collect()
}

fn owner_device_updates(
    delivery: &ImpactDelivery,
    wire: &ArenaWire,
    owner: ParticipantId,
    name: &str,
) -> Vec<Vec<BTreeMap<Arc<str>, ScriptValue>>> {
    owner_hud_updates(delivery, wire, owner, name)
        .into_iter()
        .map(|value| {
            let ScriptValue::Seq(rows) = value else {
                panic!("Expected device property rows")
            };
            rows.into_iter()
                .map(|row| {
                    let ScriptValue::Dict(fields) = row else {
                        panic!("Expected a device row")
                    };
                    fields
                })
                .collect()
        })
        .collect()
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn shot_breaks_both_tracks_and_repair_restores_drive_with_client_feedback() {
    use crate::domain::{devices::TRACKS, movement::GroundContact, vehicle::Aim};
    use wot_shared_kernel::{ArmorDevice, DeviceHealth};

    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let shooter_id = battle.players[&SHOOTER].vehicle.entity_id;
    assert!(
        battle.players[&VICTIM]
            .visible_vehicles
            .contains(&shooter_id)
    );
    let left_and_right = [BotDevice::LeftTrack, BotDevice::RightTrack];
    let extras = wire.track_extras;
    let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    target.position = Vec3::new(8.0, 0.0, 0.0);
    let target_profile = target.performance.as_mut().unwrap();
    let hull = Arc::get_mut(&mut target_profile.armor[1].as_mut().unwrap().mesh).unwrap();
    let entry = hull.triangles.clone();
    hull.triangles.extend(entry.iter().map(|entry| {
        let mut exit = *entry;
        exit.vertices.iter_mut().for_each(|point| point.x += 1.0);
        exit.vertices.swap(1, 2);
        exit
    }));
    for triangle in &mut hull.triangles {
        triangle.plate.damage_factor = 0.02;
    }
    hull.bounds[0].x = -0.75;
    hull.bounds[1].x = 0.75;
    for (side, device) in TRACKS.into_iter().enumerate() {
        hull.triangles.extend(entry.iter().map(|entry| {
            let mut track = *entry;
            track
                .vertices
                .iter_mut()
                .for_each(|point| point.x = [-0.75, 0.75][side]);
            track.material = 2 + side as u32;
            track.plate.damage_factor = 0.0;
            track.plate.once = true;
            track.plate.device = Some(ArmorDevice {
                device,
                can_ignite_engine: false,
                health: None,
                projectile_chance: 1.0,
                explosion_chance: 0.0,
            });
            track
        }));
        target_profile.device_health.insert(
            device,
            DeviceHealth {
                maximum: 100,
                repaired: 50,
                repair_seconds: [1.0, 2.0][side],
                fire_chance: 0.0,
            },
        );
    }
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let gun = &mut tank.performance.as_mut().unwrap().gun;
    gun.shell_damage.insert(10, 60);
    gun.loading.reload_time = 0.1;
    gun.shell_ballistics.insert(
        10,
        ShellBallistics {
            kind: ShellKind::ArmorPiercing,
            caliber_mm: 90.0,
            penetration_mm: [100.0; 2],
            far_damage: 60.0,
            device_damage: [1.0; 2],
            speed: 100.0,
            penetration_randomization: 0.0,
            damage_randomization: 0.0,
            uniform_penetration: true,
            uniform_damage: true,
            damage_limited_range: f32::INFINITY,
            explosive: None,
            gravity: 0.0,
            normalization: 0.0,
            ricochet_cos: 0.0,
            device_protection: Default::default(),
            trace_ricochet: false,
            obstacle_damage: None,
            obstacle_penetration_loss: None,
        },
    );
    assert!(tank.aim_at(Aim::HullAngles {
        yaw: std::f32::consts::FRAC_PI_2,
        pitch: 0.0
    }));
    tank.advance_gun(2.0);

    let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let property_updates =
        |delivery: &ImpactDelivery, name| owner_device_updates(delivery, &wire, VICTIM, name);
    let vehicle = wire.dispatch.entity_from_name("Vehicle").unwrap().1;
    let public_index = vehicle
        .properties
        .iter()
        .position(|property| property.name.as_ref() == "publicStateModifiers")
        .unwrap() as u8;
    let public_updates = |delivery: &ImpactDelivery| {
        let mut updates = delivery
            .track_updates
            .iter()
            .filter(|(_, id, bytes)| {
                *id == ArenaEntityProperties::ID && bytes.starts_with(&[1, public_index])
            })
            .map(|(recipient, _, bytes)| (*recipient, bytes[2..].to_vec()))
            .collect::<Vec<_>>();
        updates.sort_by_key(|(recipient, _)| recipient.0);
        updates
    };

    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("track-test")));
    tracing::subscriber::with_default(subscriber, || {
        let mut now = battle.started_at;
        for damage_code in [3, 4] {
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            now += Duration::from_millis(200);
            battle.advance_projectiles(&mut delivery, &wire, id, now);
            let (recipient, result) = delivery.shot_results.pop().unwrap();
            assert_eq!(recipient, SHOOTER);
            assert_ne!(result.hitFlags & (1 << 11), 0);
            let rows = property_updates(&delivery, "vehicleDamageInfoList");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].len(), 2);
            for (row, extra) in rows[0].iter().zip(extras) {
                assert_eq!(row["extraIndex"], ScriptValue::UInt8(extra));
                assert_eq!(row["damageIndex"], ScriptValue::UInt8(damage_code));
                assert_eq!(row["entityID"], ScriptValue::Int32(12));
            }
            let change = if damage_code == 3 {
                BotDeviceChange::Damaged
            } else {
                BotDeviceChange::Broken
            };
            assert_eq!(
                std::mem::take(&mut delivery.device_changes),
                left_and_right.map(|device| (VICTIM, device, change, Some(shooter_id)))
            );
            let target = &battle.players[&VICTIM].tank;
            assert_eq!(target.condition.immobilized(), damage_code == 4);
            assert_eq!(target.health, if damage_code == 3 { 99 } else { 98 });
            if damage_code == 3 {
                assert!(public_updates(&delivery).is_empty());
                delivery.track_updates.clear();
                now += Duration::from_secs(2);
            }
        }
        let node = |name| {
            (1026
                + own
                    .properties
                    .iter()
                    .position(|p| p.name.as_ref() == name)
                    .unwrap() as u16)
                .to_be_bytes()
        };
        let nrl = &delivery.track_updates;
        let update_position = |name| {
            nrl.iter()
                .position(|(_, id, payload)| *id == NrlData::ID && payload.starts_with(&node(name)))
                .unwrap()
        };
        assert!(
            update_position("vehicleDamageInfoList")
                < update_position("destroyedDevicesIsRepairing")
        );
        let rows = property_updates(&delivery, "destroyedDevicesIsRepairing");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), 2);
        for (row, seconds) in rows[0].iter().zip([1.0, 2.0]) {
            assert_eq!(row["progress"], ScriptValue::UInt8(0));
            assert_eq!(row["timeLeft"], ScriptValue::Float32(seconds));
        }
        let both_broken = vec![2, extras[0], extras[1]];
        assert_eq!(
            public_updates(&delivery),
            [(SHOOTER, both_broken.clone()), (VICTIM, both_broken)]
        );
        let ground = GroundContact {
            surface_loads: [1.0, 0.0, 0.0],
            pitch: 0.0,
        };
        let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
        assert!(target.drive(1 | 4));
        assert_eq!(target.engine_mode(), [1, 0]);
        assert_eq!(target.scenery_push_load(0.1, false), 0.0);
        assert_eq!(target.scenery_push_load(0.1, true), 0.0);
        assert_eq!(
            target
                .drive_demand(0.1, ground, 0.0, 0.0)
                .longitudinal_acceleration,
            0.0
        );

        // Stop the follow-up shot at the hull after it strikes the near track.
        let hull = target.performance.as_mut().unwrap().armor[1]
            .as_mut()
            .unwrap();
        for triangle in &mut Arc::get_mut(&mut hull.mesh).unwrap().triangles {
            if triangle.plate.damage_factor > 0.0 {
                triangle.plate.thickness_mm = 200.0;
            }
        }
        let repair_deadlines = |battle: &Battle| {
            battle
                .bot_state(&battle.players[&VICTIM], None)
                .own
                .device_repairs_end_at_ms
        };
        let original = repair_deadlines(&battle);
        delivery.track_updates.clear();
        now += Duration::from_millis(300);
        assert_eq!(
            battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
            "launched"
        );
        now += Duration::from_millis(200);
        battle.advance_projectiles(&mut delivery, &wire, id, now);
        assert_eq!(battle.players[&VICTIM].tank.health, 98);
        assert!(property_updates(&delivery, "vehicleDamageInfoList").is_empty());
        assert!(delivery.device_changes.is_empty());
        let restarted = repair_deadlines(&battle);
        assert!(restarted[0].unwrap() > original[0].unwrap());
        assert_eq!(restarted[1..], original[1..]);
        assert!(public_updates(&delivery).is_empty());
        let timers = property_updates(&delivery, "destroyedDevicesIsRepairing");
        assert_eq!(timers.len(), 1);
        assert_eq!(timers[0].len(), 2);
        for ((row, extra), (seconds, progress)) in
            timers[0].iter().zip(extras).zip([(1.0, 0), (1.5, 25)])
        {
            assert_eq!(row["extraIndex"], ScriptValue::UInt8(extra));
            assert_eq!(row["timeLeft"], ScriptValue::Float32(seconds));
            assert_eq!(row["progress"], ScriptValue::UInt8(progress));
        }

        delivery.track_updates.clear();
        now += Duration::from_millis(500);
        battle.advance_damage(&mut delivery, &wire, id, now);
        assert!(delivery.track_updates.is_empty());
        assert!(battle.players[&VICTIM].tank.condition.immobilized());

        for (side, state) in [vec![1, extras[1]], vec![0]].into_iter().enumerate() {
            delivery.track_updates.clear();
            now += Duration::from_millis(500);
            battle.advance_damage(&mut delivery, &wire, id, now);
            let rows = property_updates(&delivery, "vehicleDamageInfoList");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].len(), 1);
            assert_eq!(rows[0][0]["extraIndex"], ScriptValue::UInt8(extras[side]));
            assert_eq!(rows[0][0]["damageIndex"], ScriptValue::UInt8(15));
            assert_eq!(rows[0][0]["entityID"], ScriptValue::Int32(0));
            assert_eq!(
                std::mem::take(&mut delivery.device_changes),
                [(
                    VICTIM,
                    left_and_right[side],
                    BotDeviceChange::RepairedCritical,
                    None
                )]
            );
            assert_eq!(
                public_updates(&delivery),
                [(SHOOTER, state.clone()), (VICTIM, state)]
            );
            assert_eq!(
                battle
                    .players
                    .get_mut(&VICTIM)
                    .unwrap()
                    .tank
                    .drive_demand(0.1, ground, 0.0, 0.0)
                    .longitudinal_acceleration
                    > 0.0,
                side == 1
            );
        }
        battle.players.get_mut(&SHOOTER).unwrap().pending_reload = None;
    });

    let spans = exporter.get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key, value| {
        span.attributes
            .iter()
            .any(|field| field.key.as_str() == key && field.value.to_string() == value)
    };
    let shot = spans
        .iter()
        .find(|span| span.name == "battles.shot" && has(span, "output.tracks.left", "broken"))
        .unwrap();
    assert!(has(shot, "output.tracks.right", "broken"));
    let armor = spans
        .iter()
        .find(|span| {
            span.name == "battles.resolve_armor"
                && span.parent_span_id == shot.span_context.span_id()
        })
        .unwrap();
    assert!(has(armor, "output.tracks.left_damage_hp", "60"));
    assert!(has(armor, "output.tracks.right_damage_hp", "60"));

    let restarted = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot" && has(span, "output.tracks.left", "repair_restarted")
        })
        .unwrap();
    assert!(has(restarted, "output.devices.destroyed", "0"));
    assert!(has(restarted, "output.tracks.hit_count", "1"));
    assert!(spans.iter().any(|span| span.name == "test.track_delivery"
        && span.parent_span_id == restarted.span_context.span_id()));
    for (side, parent) in [("left", restarted), ("right", shot)] {
        let repair = spans
            .iter()
            .find(|span| span.name == "battles.repair_track" && has(span, "input.track.side", side))
            .unwrap();
        assert_eq!(repair.parent_span_id, parent.span_context.span_id());
        assert_eq!(
            repair.span_context.trace_id(),
            parent.span_context.trace_id()
        );
        assert!(has(repair, "output.outcome", "repaired_critical"));
        assert!(has(repair, "output.recipients", "2"));
        assert!(spans.iter().any(|span| span.name == "test.track_delivery"
            && span.parent_span_id == repair.span_context.span_id()));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn track_only_hits_show_a_chassis_critical_even_when_the_hull_ricochets() {
    use crate::domain::vehicle::Aim;
    use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};

    for (ricochet_cos, outcome, contact_flag) in [
        (0.0, "screen_penetrated", 1 << 6),
        (0.0, "armor_blocked", 1 << 5),
        (1.0, "ricochet", 1 << 3),
    ] {
        let (id, mut battle, wire) = projectile_battle(&[1, 2]);
        let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
        target.position = Vec3::new(8.0, 0.0, 0.0);
        let profile = target.performance.as_mut().unwrap();
        let hull = Arc::get_mut(&mut profile.armor[1].as_mut().unwrap().mesh).unwrap();
        for triangle in &mut hull.triangles {
            triangle.plate.ricochets = true;
        }
        let mut tracks = hull.triangles.clone();
        for triangle in &mut tracks {
            triangle.plate.thickness_mm = 1.0;
            triangle.plate.damage_factor = 0.0;
            triangle.plate.ricochets = false;
            triangle.plate.device = Some(ArmorDevice {
                device: Device::TrackLeft,
                can_ignite_engine: false,
                health: Some(DeviceHealth {
                    maximum: 80,
                    repaired: 40,
                    repair_seconds: 2.0,
                    fire_chance: 0.0,
                }),
                projectile_chance: 1.0,
                explosion_chance: 1.0,
            });
        }
        profile.armor[0] = Some(MountedArmor {
            offset: Vec3::new(-0.25, 0.0, 0.0),
            mesh: Arc::new(ArmorMesh {
                engine_compartment: None,
                bounds: hull.bounds,
                triangles: tracks,
            }),
        });
        if outcome == "screen_penetrated" {
            profile.armor[1] = None;
        }
        let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        shooter
            .performance
            .as_mut()
            .unwrap()
            .gun
            .shell_ballistics
            .insert(
                10,
                ShellBallistics {
                    kind: ShellKind::ArmorPiercing,
                    caliber_mm: 20.0,
                    penetration_mm: [5.0; 2],
                    penetration_randomization: 0.0,
                    damage_randomization: 0.0,
                    uniform_penetration: true,
                    uniform_damage: true,
                    far_damage: 100.0,
                    damage_limited_range: f32::INFINITY,
                    device_damage: [0.0; 2],
                    explosive: None,
                    speed: 100.0,
                    gravity: 0.0,
                    normalization: 0.0,
                    ricochet_cos,
                    device_protection: Default::default(),
                    trace_ricochet: true,
                    obstacle_damage: None,
                    obstacle_penetration_loss: None,
                },
            );
        assert!(shooter.aim_at(Aim::HullAngles {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0
        }));
        shooter.advance_gun(2.0);

        let mut delivery = ImpactDelivery::default();
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("track-only-hit")));
        tracing::subscriber::with_default(subscriber, || {
            let now = battle.started_at;
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_millis(100));
            let target = &battle.players[&VICTIM].tank;
            assert_eq!(target.health, 100);
            assert!(target.condition.disabled(Device::TrackLeft));
        });
        drop(battle);

        let mut outcomes = vec![(1 << 20) | contact_flag];
        if outcome == "ricochet" {
            // The reflected shell crosses the same exposed track on its way back out.
            outcomes.push((1 << 23) | (1 << 6));
        }
        let device_flags = (1 << 11) | (1 << 10) | (1 << 8) | (1 << 6);
        let expected = outcomes
            .iter()
            .map(|flags| (SHOOTER, 22, flags | device_flags))
            .collect::<Vec<_>>();
        let results = delivery
            .shot_results
            .iter()
            .map(|(peer, result)| (*peer, result.vehicleID, result.hitFlags))
            .collect::<Vec<_>>();
        assert_eq!(results, expected);
        assert_eq!(delivery.indicators.len(), outcomes.len());
        assert!(
            delivery
                .indicators
                .iter()
                .all(|(peer, update)| *peer == VICTIM
                    && matches!(
                        update,
                        AvatarUpdate::HitDirection {
                            damage: 0,
                            criticals: 0x10000,
                            blocked: false,
                            ..
                        }
                    ))
        );
        assert!(delivery.health_changes.is_empty());
        assert_eq!(delivery.impacts.len(), 2 * outcomes.len());
        for (_, args) in &delivery.impacts {
            let ScriptValue::Seq(points) = &args[1] else {
                panic!("Expected impact points");
            };
            let [ScriptValue::Dict(point)] = points.as_slice() else {
                panic!("Expected one track impact");
            };
            let ScriptValue::UInt64(segment) = point["segment"] else {
                panic!("Expected packed segment");
            };
            let [effect, part, ..] = segment.to_le_bytes();
            assert_eq!((effect, part), (5, 0));
            assert_eq!(point["params"].as_i64().unwrap() & 0xf, 0);
            assert_eq!(args[4], ScriptValue::Int32(0));
            assert_eq!(args[6], ScriptValue::UInt8(1));
        }

        let spans = exporter.get_finished_spans().unwrap();
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        for (key, value) in [
            (
                "output.outcome",
                if outcome == "ricochet" {
                    "screen_penetrated"
                } else {
                    outcome
                },
            ),
            ("output.hit_direction.blocked", "false"),
            ("output.hit_direction.critical_flags", "65536"),
        ] {
            assert!(
                shot.attributes
                    .iter()
                    .any(|field| field.key.as_str() == key && field.value.to_string() == value)
            );
        }
        for name in ["test.impact_delivery", "test.hit_direction_delivery"] {
            assert!(spans.iter().any(
                |span| span.name == name && span.parent_span_id == shot.span_context.span_id()
            ));
        }
    }
}

fn engine_fire_battle() -> (u32, Battle, Arc<ArenaWire>) {
    use crate::domain::vehicle::Aim;
    use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth, EngineCompartment};

    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    battle.parameters.fire_ticks = 3;
    battle.parameters.fire_damage_percent = 12.0;
    let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    target.parameters = battle.parameters;
    target.position = Vec3::new(8.0, 0.0, 0.65);
    let profile = target.performance.as_mut().unwrap();
    let hull = Arc::get_mut(&mut profile.armor[1].as_mut().unwrap().mesh).unwrap();
    for triangle in &mut hull.triangles {
        triangle.plate.damage_factor = 0.1;
    }
    hull.engine_compartment = Some(EngineCompartment {
        exhaust_z: -0.9,
        material: 21,
        device: ArmorDevice {
            device: Device::Engine,
            can_ignite_engine: true,
            health: None,
            projectile_chance: 1.0,
            explosion_chance: 0.0,
        },
    });
    profile.device_health.insert(
        Device::Engine,
        DeviceHealth {
            maximum: 200,
            repaired: 100,
            repair_seconds: 10.0,
            fire_chance: 1.0,
        },
    );
    battle
        .players
        .get_mut(&NEARBY_VICTIM)
        .unwrap()
        .tank
        .position = Vec3::new(18.0, 0.0, 10.0);
    let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    shooter
        .performance
        .as_mut()
        .unwrap()
        .gun
        .shell_ballistics
        .insert(
            10,
            ShellBallistics {
                kind: ShellKind::ArmorPiercing,
                caliber_mm: 90.0,
                penetration_mm: [100.0; 2],
                far_damage: 100.0,
                device_damage: [50.0; 2],
                speed: 100.0,
                penetration_randomization: 0.0,
                damage_randomization: 0.0,
                uniform_penetration: true,
                uniform_damage: true,
                damage_limited_range: f32::INFINITY,
                explosive: None,
                gravity: 0.0,
                normalization: 0.0,
                ricochet_cos: 0.0,
                device_protection: Default::default(),
                trace_ricochet: false,
                obstacle_damage: None,
                obstacle_penetration_loss: None,
            },
        );
    assert!(shooter.aim_at(Aim::HullAngles {
        yaw: std::f32::consts::FRAC_PI_2,
        pitch: 0.0
    }));
    shooter.advance_gun(2.0);

    (id, battle, wire)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn max_hp_and_regeneration_apply_independently_to_players_and_bots() {
    for (max_hp, regeneration) in [(false, false), (true, false), (false, true), (true, true)] {
        let parameters = BattleParameters {
            max_hp,
            regeneration,
            regeneration_delay_seconds: 2,
            ..BattleParameters::default()
        };
        let (_, mut battle, wire) = prepare_projectile_battle(
            &[1, 2, 2],
            parameters,
            Some(crate::contract::BotBehavior::Stationary),
        );
        let bot = ParticipantId::bot(32);
        assert!(battle.players[&bot].entry.is_none());
        let expected = if max_hp { i16::MAX } else { 100 };
        let (_, vehicle) = wire.dispatch.entity_from_name("Vehicle").unwrap();
        let now = battle.started_at;
        for player in battle.players.values_mut() {
            assert_eq!(
                (player.tank.health, player.tank.max_health),
                (expected, expected)
            );
            let (&count, mut payload) = player.vehicle.properties.split_first().unwrap();
            let mut properties = BTreeMap::new();
            for _ in 0..count {
                let (&index, rest) = payload.split_first().unwrap();
                payload = rest;
                let property = &vehicle.properties[usize::from(index)];
                properties.insert(
                    property.name.as_ref(),
                    ScriptValue::read(&mut payload, &property.ty).unwrap(),
                );
            }
            assert_eq!(properties["health"], ScriptValue::Int16(expected));
            let ScriptValue::Dict(ref info) = properties["publicInfo"] else {
                panic!("Expected public vehicle information");
            };
            assert_eq!(info["maxHealth"], ScriptValue::UInt16(expected as u16));
            player.apply_damage(10, now, &tracing::Span::none());
        }
        let mut delivery = ImpactDelivery::default();
        battle.advance_regeneration(&mut delivery, &wire, now + Duration::from_secs(1));
        assert!(delivery.heals.is_empty());
        battle.advance_regeneration(&mut delivery, &wire, now + Duration::from_secs(2));
        let health = if regeneration {
            expected
        } else {
            expected - 10
        };
        assert!(
            battle
                .players
                .values()
                .all(|player| player.tank.health == health)
        );
        assert_eq!(
            delivery.heals.iter().any(|(_, entity, _)| *entity == 32),
            regeneration
        );
        assert!(delivery.heals.iter().all(|(peer, _, _)| *peer != bot));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn fire_restarts_regeneration_and_visible_clients_receive_healing_under_the_damage_trace() {
    let (id, mut battle, wire) = engine_fire_battle();
    battle.parameters.regeneration = true;
    battle.parameters.regeneration_delay_seconds = 2;
    battle.players.get_mut(&VICTIM).unwrap().tank.parameters = battle.parameters;
    battle
        .players
        .get_mut(&NEARBY_VICTIM)
        .unwrap()
        .visible_vehicles
        .remove(&22);

    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("regeneration-test")));
    tracing::subscriber::with_default(subscriber, || {
        let start = battle.started_at;
        let command = tracing::info_span!("game.command");
        command.in_scope(|| {
            assert_eq!(
                battle
                    .fire(&mut delivery, &wire, id, SHOOTER, start)
                    .unwrap(),
                "launched"
            );
        });
        let impact = start + Duration::from_millis(100);
        battle.advance_projectiles(&mut delivery, &wire, id, impact);
        assert_eq!(battle.players[&VICTIM].tank.health, 90);
        for tick in 1..=3 {
            battle.advance_damage(
                &mut delivery,
                &wire,
                id,
                impact + Duration::from_millis(tick * 500),
            );
        }
        assert!(battle.players[&VICTIM].active_fire.is_none());
        let damaged = battle.players[&VICTIM].tank.health;
        assert!(damaged < 90);
        delivery.track_updates.clear();
        battle.advance_regeneration(&mut delivery, &wire, impact + Duration::from_millis(3499));
        assert!(delivery.heals.is_empty());
        battle.advance_regeneration(&mut delivery, &wire, impact + Duration::from_millis(3500));
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        assert_eq!(delivery.heals.len(), 2);
        for peer in [SHOOTER, VICTIM] {
            assert!(delivery.heals.contains(&(
                peer,
                22,
                vec![
                    ScriptValue::Int16(100),
                    ScriptValue::Int16(damaged),
                    ScriptValue::Int32(0),
                    ScriptValue::UInt8(avatar::NO_ATTACK_REASON),
                    ScriptValue::Int8(-1),
                ]
            )));
        }
        assert!(
            delivery
                .track_updates
                .iter()
                .any(|(peer, kind, _)| *peer == VICTIM && *kind == NrlData::ID)
        );
    });

    drop(battle);
    provider.force_flush().unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let restored = spans
        .iter()
        .find(|span| {
            span.name == "battles.regenerate_health"
                && span.attributes.iter().any(|attr| {
                    attr.key.as_str() == "output.outcome" && attr.value.as_str() == "restored"
                })
        })
        .unwrap();
    let last_fire_tick = spans
        .iter()
        .find(|span| {
            span.name == "battles.vehicle_damage_tick"
                && span.attributes.iter().any(|attr| {
                    attr.key.as_str() == "output.fire.ended"
                        && attr.value == opentelemetry::Value::Bool(true)
                })
        })
        .unwrap();
    assert_eq!(
        restored.parent_span_id,
        last_fire_tick.span_context.span_id()
    );
    let command = spans
        .iter()
        .find(|span| span.name == "game.command")
        .unwrap();
    assert_eq!(
        restored.span_context.trace_id(),
        command.span_context.trace_id()
    );
    assert!(
        restored
            .attributes
            .iter()
            .any(|attr| attr.key.as_str() == "output.recipients.count"
                && attr.value == opentelemetry::Value::I64(2))
    );
    assert!(spans.iter().any(|span| span.name == "test.health_delivery"
        && span.parent_span_id == restored.span_context.span_id()));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn lethal_projectile_cancels_due_regeneration() {
    let (id, mut battle, wire) = engine_fire_battle();
    battle.parameters.regeneration = true;
    battle.parameters.regeneration_delay_seconds = 1;
    let start = battle.started_at;
    let victim = battle.players.get_mut(&VICTIM).unwrap();
    victim.tank.parameters = battle.parameters;
    assert_eq!(
        victim.apply_damage(95, start, &tracing::Span::none()),
        (100, 5)
    );
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle
            .fire(
                &mut delivery,
                &wire,
                id,
                SHOOTER,
                start + Duration::from_millis(900)
            )
            .unwrap(),
        "launched"
    );
    let due = start + Duration::from_secs(1);
    let mut simulation = BattleSimulation {
        active: BTreeMap::from([(id, battle)]),
        engagements: HashMap::new(),
        wire: Some(wire),
    };
    simulation.tick_with_delivery(&mut delivery, due);
    let victim = &simulation.active[&id].players[&VICTIM];
    assert_eq!(victim.tank.health, 0);
    assert!(victim.regeneration_span.is_none());
    assert!(delivery.heals.is_empty());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn engine_hit_replicates_fire_to_driver_attacker_and_observer() {
    use wot_shared_kernel::Device;

    let (id, mut battle, wire) = engine_fire_battle();
    let tank = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    tank.performance.as_mut().unwrap().spotting = Some(wot_shared_kernel::VehicleSpotting {
        modifiers: wot_shared_kernel::SpottingModifiers {
            fire_penalty: 0.2,
            ..Default::default()
        },
        view_range: 400.0,
        radio_range: 500.0,
        still_concealment: 0.3,
        moving_concealment: 0.2,
        firing_multiplier: 0.25,
        hull_bounds: [-Vec3::ONE, Vec3::ONE],
        hull_offset: Vec3::ZERO,
        turret_offset: Vec3::ZERO,
        turret_top: 1.0,
        gun_mount: Vec3::Z,
    });
    let concealment = |tank: &Tank, at| tank.spotting_state(0, 2, false, false, at).concealment;
    assert!((concealment(tank, battle.started_at) - 0.3).abs() < 0.0001);
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("fire-test")));
    let (fire_type, fire_component) = wire.dispatch.entity_from_name("Fire").unwrap();
    let nrl_type = wire
        .dispatch
        .component_nrl_id(fire_type)
        .unwrap()
        .to_le_bytes();
    let remote_root = 4100u16.to_be_bytes();
    let fire_node = 4101u16.to_be_bytes();
    let info_node = 4102u16.to_be_bytes();
    tracing::subscriber::with_default(subscriber, || {
        let command = tracing::info_span!("test.fire_command");
        let now = battle.started_at;
        {
            let _entered = command.enter();
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
        }
        let impact = now + Duration::from_secs_f32(0.075);
        battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_millis(100));
        let target = &battle.players[&VICTIM];
        assert_eq!(target.tank.health, 90);
        assert!(!target.tank.condition.disabled(Device::Engine));
        assert!(target.tank.condition.burning());
        assert!((concealment(&target.tank, impact) - 0.1).abs() < 0.0001);
        assert_ne!(delivery.shot_results[0].1.hitFlags & 4, 0);

        let mut created: Vec<_> = delivery
            .track_updates
            .iter()
            .filter(|(_, kind, _)| *kind == NrlCreateNode::ID)
            .collect();
        created.sort_by_key(|record| record.0.0);
        assert_eq!(created.len(), 3);
        for (peer, _, bytes) in created {
            let bytes = if *peer == VICTIM {
                bytes.as_slice()
            } else {
                assert_eq!(bytes[..2], remote_root);
                assert_eq!(&bytes[2..10], &[0, 1, 1, 22, 0, 0, 0, 0]);
                &bytes[10..]
            };
            assert_eq!(bytes[..2], fire_node);
            assert_eq!(
                &bytes[2..4],
                if *peer == VICTIM {
                    &[4, 0]
                } else {
                    &remote_root
                }
            );
            assert_eq!(bytes[4], 2);
            assert_eq!(&bytes[5..7], &nrl_type);
            assert_eq!(&bytes[8..], &[1, 1, 0x82, 3, 0]);
        }
        let details: Vec<_> = delivery
            .track_updates
            .iter()
            .filter(|(_, kind, bytes)| *kind == NrlData::ID && bytes.starts_with(&info_node))
            .collect();
        let [(VICTIM, _, bytes)] = details.as_slice() else {
            panic!("Expected fireInfo for the driver only");
        };
        let mut body = &bytes[4..];
        let ScriptValue::Dict(info) =
            ScriptValue::read(&mut body, &fire_component.properties[0].ty).unwrap()
        else {
            panic!("Expected a Fire.fireInfo dictionary");
        };
        assert!(body.is_empty());
        assert_eq!(info["attackerID"], ScriptValue::Int32(12));
        assert!(matches!(info["deviceExtraIndex"], ScriptValue::UInt8(value) if value > 0));
        assert_eq!(info["equipmentID"], ScriptValue::UInt16(0));
        assert_eq!(info["notificationIndex"], ScriptValue::UInt8(0));
        assert_eq!(
            info["startTime"],
            ScriptValue::Float64(impact.duration_since(now).as_secs_f64())
        );

        battle.advance_damage(
            &mut delivery,
            &wire,
            id,
            impact + Duration::from_millis(499),
        );
        assert!(delivery.fire_damage.is_empty());
        for (tick, expected) in [(1, 78), (2, 70), (3, 66)] {
            battle.advance_damage(
                &mut delivery,
                &wire,
                id,
                impact + Duration::from_millis(500 * tick),
            );
            assert_eq!(battle.players[&VICTIM].tank.health, expected);
            let stopped = delivery
                .track_updates
                .iter()
                .filter(|(_, kind, _)| *kind == ApplyNrlUnlink::ID)
                .count();
            assert_eq!(stopped, if tick == 3 { 3 } else { 0 });
        }
        assert!(!battle.players[&VICTIM].tank.condition.burning());
        assert!(
            (concealment(
                &battle.players[&VICTIM].tank,
                impact + Duration::from_secs(2)
            ) - 0.3)
                .abs()
                < 0.0001
        );
        assert!(battle.players[&VICTIM].active_fire.is_none());
        assert_eq!(delivery.fire_damage.len(), 9);
        for (broadcast, (previous, health)) in
            delivery
                .fire_damage
                .as_chunks::<3>()
                .0
                .iter()
                .zip([(90, 78), (78, 70), (70, 66)])
        {
            for (_, args) in broadcast {
                assert_eq!(
                    args,
                    &[
                        ScriptValue::Int16(health),
                        ScriptValue::Int16(previous),
                        ScriptValue::Int32(12),
                        ScriptValue::UInt8(1),
                        ScriptValue::Int8(-1),
                    ]
                );
            }
        }
        assert_eq!(delivery.fire_logs.len(), 6);
        for (peer, event) in &delivery.fire_logs {
            if *peer == VICTIM {
                assert_eq!(event.eventType, 10);
                assert_eq!(event.targetID.0, 12);
            } else {
                assert_eq!(*peer, SHOOTER);
                assert_eq!(event.eventType, 7);
                assert_eq!(event.targetID.0, 22);
            }
        }
        assert_eq!(
            delivery
                .track_updates
                .iter()
                .filter(|(_, kind, bytes)| *kind == NrlData::ID && bytes.as_slice() == fire_node)
                .count(),
            3
        );
        delivery.track_updates.clear();
        delivery.fire_damage.clear();
        battle.players.get_mut(&VICTIM).unwrap().tank.health = 16;
        let again = now + Duration::from_secs(2);
        command.in_scope(|| {
            assert_eq!(
                battle
                    .fire(&mut delivery, &wire, id, SHOOTER, again)
                    .unwrap(),
                "launched"
            );
        });
        let again = again + Duration::from_millis(100);
        battle.advance_projectiles(&mut delivery, &wire, id, again);
        let components: Vec<_> = delivery
            .track_updates
            .iter()
            .filter(|(_, id, _)| *id == NrlCreateNode::ID)
            .collect();
        assert_eq!(components.len(), 3);
        assert!(
            components
                .iter()
                .all(|(_, _, bytes)| bytes.starts_with(&fire_node))
        );
        assert_eq!(battle.players[&VICTIM].tank.health, 6);
        assert!(battle.players[&VICTIM].active_fire.is_some());
        battle.advance_damage(&mut delivery, &wire, id, again + Duration::from_millis(500));
        assert_eq!(battle.players[&VICTIM].tank.health, 0);
        assert!(battle.players[&VICTIM].active_fire.is_none());
        assert_eq!(delivery.fire_damage.len(), 3);
        assert_eq!(
            delivery
                .track_updates
                .iter()
                .filter(|(_, kind, _)| *kind == ApplyNrlUnlink::ID)
                .count(),
            3
        );
        battle.advance_damage(&mut delivery, &wire, id, again + Duration::from_secs(1));
        assert_eq!(delivery.fire_damage.len(), 3);
        battle.players.get_mut(&SHOOTER).unwrap().pending_reload = None;
    });
    provider.force_flush().unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let command = spans
        .iter()
        .find(|span| span.name == "test.fire_command")
        .unwrap();
    let shots: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.shot")
        .collect();
    assert_eq!(shots.len(), 2);
    for shot in &shots {
        assert_eq!(shot.parent_span_id, command.span_context.span_id());
        assert!(
            shot.attributes
                .iter()
                .any(|field| field.key.as_str() == "output.fire.origin"
                    && field.value.as_str() == "engine")
        );
    }
    let ticks: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.vehicle_damage_tick")
        .collect();
    assert_eq!(ticks.len(), 4);
    for tick in ticks {
        assert!(
            shots
                .iter()
                .any(|shot| tick.parent_span_id == shot.span_context.span_id())
        );
        assert!(
            tick.attributes
                .iter()
                .any(|field| field.key.as_str() == "output.recipients"
                    && field.value == opentelemetry::Value::I64(3))
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn engine_and_fuel_damage_update_only_the_driver_and_show_repairs() {
    use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};
    let (id, mut battle, wire) = engine_fire_battle();
    let extras = wire.engine_and_fuel_extras();
    let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    target.parameters.fire_ticks = 0;
    let profile = target.performance.as_mut().unwrap();
    let hull = Arc::get_mut(&mut profile.armor[1].as_mut().unwrap().mesh).unwrap();
    hull.engine_compartment = None;
    let entry = hull.triangles.clone();
    for (index, device) in [Device::Engine, Device::Fuel].into_iter().enumerate() {
        hull.triangles.extend(entry.iter().map(|&triangle| {
            let mut internal = triangle;
            internal
                .vertices
                .iter_mut()
                .for_each(|point| point.x += 0.2);
            internal.material = [21, 29][index];
            internal.plate.damage_factor = 0.0;
            internal.plate.thickness_mm = 0.0;
            internal.plate.device = Some(ArmorDevice {
                device,
                can_ignite_engine: false,
                health: None,
                projectile_chance: 1.0,
                explosion_chance: 0.0,
            });
            internal
        }));
        profile.device_health.insert(
            device,
            DeviceHealth {
                maximum: 100,
                repaired: 60,
                repair_seconds: (index + 1) as f32,
                fire_chance: 0.0,
            },
        );
    }
    let mut delivery = ImpactDelivery::default();
    let damage_updates = |delivery: &ImpactDelivery| {
        owner_device_updates(delivery, &wire, VICTIM, "vehicleDamageInfoList")
    };
    let repair_updates = |delivery: &ImpactDelivery| {
        owner_device_updates(delivery, &wire, VICTIM, "destroyedDevicesIsRepairing")
    };
    let state = |delivery: &ImpactDelivery, expected: &[(u8, u8)]| {
        let rows = damage_updates(delivery);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), expected.len());
        for (row, &(extra, code)) in rows[0].iter().zip(expected) {
            assert_eq!(row["extraIndex"], ScriptValue::UInt8(extra));
            assert_eq!(row["damageIndex"], ScriptValue::UInt8(code));
        }
    };
    let timers = |delivery: &ImpactDelivery, expected: &[u8]| {
        let rows = repair_updates(delivery);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]
                .iter()
                .map(|row| row["extraIndex"].clone())
                .collect::<Vec<_>>(),
            expected
                .iter()
                .copied()
                .map(ScriptValue::UInt8)
                .collect::<Vec<_>>()
        );
    };
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("module-hud-test")));
    tracing::subscriber::with_default(subscriber, || {
        let mut impact = battle.started_at;
        for code in [3, 4] {
            delivery.track_updates.clear();
            assert_eq!(
                battle
                    .fire(&mut delivery, &wire, id, SHOOTER, impact)
                    .unwrap(),
                "launched"
            );
            impact += Duration::from_millis(100);
            battle.advance_projectiles(&mut delivery, &wire, id, impact);
            state(&delivery, &[(extras[0], code), (extras[1], code)]);
            timers(&delivery, if code == 3 { &[] } else { &extras });
            if code == 3 {
                impact += Duration::from_secs(1);
            }
        }
        assert!(battle.players[&VICTIM].tank.condition.immobilized());
        for (index, remaining) in [extras[1..].as_ref(), &[]].into_iter().enumerate() {
            delivery.track_updates.clear();
            impact += Duration::from_secs(1);
            battle.advance_damage(&mut delivery, &wire, id, impact);
            state(&delivery, &[(extras[index], 15)]);
            timers(&delivery, remaining);
            assert!(!battle.players[&VICTIM].tank.condition.immobilized());
        }
        battle.players.get_mut(&SHOOTER).unwrap().pending_reload = None;
    });
    let spans = exporter.get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key, value| {
        span.attributes
            .iter()
            .any(|field| field.key.as_str() == key && field.value.to_string() == value)
    };
    let shot = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot"
                && has(span, "output.engine.state", "broken")
                && has(span, "output.fuel.state", "broken")
        })
        .unwrap();
    for device in ["engine", "fuel_tank"] {
        let repair = spans
            .iter()
            .find(|span| span.name == "battles.repair_device" && has(span, "input.device", device))
            .unwrap();
        assert_eq!(repair.parent_span_id, shot.span_context.span_id());
        assert!(has(repair, "output.outcome", "repaired_critical"));
        assert!(has(repair, "output.recipients", "1"));
    }
}

fn created_vehicle<'a>(
    delivery: &ImpactDelivery,
    wire: &'a ArenaWire,
    viewer: ParticipantId,
    target: u32,
) -> (CreateArenaEntity, BTreeMap<&'a str, ScriptValue>) {
    let (_, _, creation) = delivery
        .track_updates
        .iter()
        .find(|(peer, kind, body)| {
            *peer == viewer
                && *kind == CreateArenaEntity::ID
                && body.get(1..5) == Some(target.to_le_bytes().as_slice())
        })
        .unwrap();
    let entity = <CreateArenaEntity as Codec<()>>::read(&mut creation.as_slice(), &()).unwrap();
    let (_, vehicle) = wire.dispatch.entity_from_name("Vehicle").unwrap();
    let (&count, mut payload) = entity.properties.split_first().unwrap();
    let mut state = BTreeMap::new();
    for _ in 0..count {
        let (&index, rest) = payload.split_first().unwrap();
        payload = rest;
        let property = &vehicle.properties[usize::from(index)];
        state.insert(
            property.name.as_ref(),
            ScriptValue::read(&mut payload, &property.ty).unwrap(),
        );
    }
    assert!(payload.is_empty());
    (entity, state)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn arcade_creates_unspotted_wrecks_when_the_viewer_enters_and_reenters_draw_range() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    for (&id, player) in &mut battle.players {
        player.visible_vehicles = HashSet::from([player.vehicle.entity_id]);
        if id != SHOOTER {
            player.tank.position = Vec3::Z * 600.0;
            player.vehicle.position = player.tank.position;
        }
    }
    let wreck = battle.players[&VICTIM].vehicle.entity_id;
    let live_enemy = battle.players[&NEARBY_VICTIM].vehicle.entity_id;
    let now = battle.started_at;
    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .tank
        .hit(u16::MAX, now);
    for (tick, viewer_z) in [(0, 0.0), (1, 100.0), (2, 0.0), (3, 100.0)] {
        let mut delivery = ImpactDelivery::default();
        let viewer = battle.players.get_mut(&SHOOTER).unwrap();
        viewer.tank.position = Vec3::Z * viewer_z;
        viewer.vehicle.position = viewer.tank.position;
        if tick == 3 {
            let wreck = battle.players.get_mut(&VICTIM).unwrap();
            wreck.tank.position += Vec3::X;
            wreck.vehicle.position = wreck.tank.position;
        }
        battle.advance_spotting(&mut delivery, &wire, id, now + TICK * tick, &[]);
        let visible = &battle.players[&SHOOTER].visible_vehicles;
        assert!(!visible.contains(&live_enemy));
        if viewer_z == 100.0 {
            assert!(visible.contains(&wreck));
            let (entity, state) = created_vehicle(&delivery, &wire, SHOOTER, wreck);
            assert_eq!(entity.position, battle.players[&VICTIM].tank.position);
            assert_eq!(state["health"], ScriptValue::Int16(0));
            assert_eq!(state["isCrewActive"], ScriptValue::UInt8(0));
        } else {
            assert!(!visible.contains(&wreck));
            if tick == 2 {
                assert!(
                    delivery
                        .track_updates
                        .iter()
                        .any(|(peer, kind, body)| *peer == SHOOTER
                            && *kind == LeaveArenaEntity::ID
                            && body == &wreck.to_le_bytes())
                );
            }
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn spotting_delivers_vehicle_transitions_and_preserves_the_movement_trace() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let tracer = provider.tracer("spotting-test");
    let subscriber =
        tracing_subscriber::registry().with(tracing_opentelemetry::layer().with_tracer(tracer));
    tracing::subscriber::with_default(subscriber, || {
        let (id, mut battle, wire) = projectile_battle(&[1, 2]);
        for player in battle.players.values_mut() {
            player.visible_vehicles = HashSet::from([player.vehicle.entity_id]);
        }
        let enemy = battle.players[&VICTIM].vehicle.entity_id;
        let observer = battle.players[&SHOOTER].vehicle.entity_id;
        let target = battle.players.get_mut(&VICTIM).unwrap();
        target.tank.health = 47;
        target.tank.aim_at(crate::domain::vehicle::Aim::HullAngles {
            yaw: 0.75,
            pitch: -0.1,
        });
        target.tank.advance_gun(1.0);
        target.last_engine_mode = [3, 1];
        let gun_angles = target.tank.packed_gun_angles();
        let (_, own_vehicle) = wire.dispatch.entity_from_name("OwnVehicle").unwrap();
        let method = own_vehicle
            .client_methods
            .iter()
            .position(|method| method.name.as_ref() == "onObservedByEnemy")
            .unwrap();
        let node = 1026 + u16::try_from(own_vehicle.properties.len() + method).unwrap();
        let [high, low] = node.to_be_bytes();
        let alert = [high, low, 0, 0];
        let is_alert = |(_, kind, body): &(ParticipantId, u8, Vec<u8>)| {
            *kind == NrlData::ID && body.as_slice() == alert
        };
        let start = battle.started_at + Duration::from_secs(1);
        let mut delivery = ImpactDelivery::default();
        let drive = tracing::info_span!("test.spotting_drive");
        battle.advance_spotting(
            &mut delivery,
            &wire,
            id,
            start,
            &[(observer, drive.clone())],
        );
        let (_, state) = created_vehicle(&delivery, &wire, SHOOTER, enemy);
        assert_eq!(state["health"], ScriptValue::Int16(47));
        assert_eq!(state["gunAnglesPacked"], ScriptValue::UInt16(gun_angles));
        assert_eq!(
            state["engineMode"],
            ScriptValue::Seq(vec![ScriptValue::UInt8(3), ScriptValue::UInt8(1)])
        );
        assert!(battle.players[&SHOOTER].visible_vehicles.contains(&enemy));
        assert!(!delivery.track_updates.iter().any(is_alert));
        battle.advance_spotting(
            &mut delivery,
            &wire,
            id,
            start + Duration::from_secs(3),
            &[],
        );
        assert_eq!(
            delivery
                .track_updates
                .iter()
                .filter(|entry| entry.0 == VICTIM && is_alert(entry))
                .count(),
            1
        );
        let target = battle.players.get_mut(&VICTIM).unwrap();
        target.tank.position = Vec3::Z * 600.0;
        target.vehicle.position = target.tank.position;
        battle.advance_spotting(
            &mut delivery,
            &wire,
            id,
            start + Duration::from_secs(4),
            &[],
        );
        assert!(delivery.track_updates.iter().any(|(peer, kind, body)| {
            *peer == SHOOTER && *kind == LeaveArenaEntity::ID && body == &enemy.to_le_bytes()
        }));
        assert!(!battle.players[&SHOOTER].visible_vehicles.contains(&enemy));
        assert_eq!(
            delivery
                .track_updates
                .iter()
                .filter(|entry| entry.0 == VICTIM && is_alert(entry))
                .count(),
            1
        );
        battle.parameters.spotting_system =
            crate::domain::parameters::SpottingSystem::EveryoneVisible;
        battle.advance_spotting(
            &mut delivery,
            &wire,
            id,
            start + Duration::from_secs(5),
            &[],
        );
        assert!(battle.players[&SHOOTER].visible_vehicles.contains(&enemy));
        assert!(delivery.track_updates.iter().any(|(peer, kind, body)| {
            *peer == SHOOTER
                && *kind == CreateArenaEntity::ID
                && body.get(1..5) == Some(enemy.to_le_bytes().as_slice())
        }));
    });
    let spans = exporter.get_finished_spans().unwrap();
    let drive = spans
        .iter()
        .find(|span| span.name == "test.spotting_drive")
        .unwrap();
    let visibility = spans
        .iter()
        .find(|span| {
            span.name == "battles.spotting" && span.parent_span_id == drive.span_context.span_id()
        })
        .unwrap();
    assert!(
        visibility
            .attributes
            .iter()
            .any(|field| field.key.as_str() == "output.vehicles.entered"
                && field.value.to_string() == "2")
    );
    let everyone_visible = spans
        .iter()
        .find(|span| {
            span.name == "battles.spotting"
                && span.attributes.iter().any(|field| {
                    field.key.as_str() == "input.battle.spotting_system"
                        && field.value.as_str() == "everyone_visible"
                })
        })
        .unwrap();
    for key in [
        "input.spotting.fresh_shooters",
        "output.pairs.count",
        "output.rays.count",
        "output.radio_links.count",
        "output.alerts.count",
    ] {
        assert!(
            everyone_visible
                .attributes
                .iter()
                .any(|field| { field.key.as_str() == key && field.value.to_string() == "0" }),
            "{key}: {:?}",
            everyone_visible.attributes
        );
    }
    assert!(spans.iter().any(|span| span.name == "test.track_delivery"
        && span.parent_span_id == visibility.span_context.span_id()));
    assert!(spans.iter().any(|span| {
        span.name == "battles.sixth_sense"
            && span.parent_span_id == visibility.span_context.span_id()
            && span.attributes.iter().any(|field| {
                field.key.as_str() == "output.outcome" && field.value.to_string() == "enqueued"
            })
    }));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn bot_visibility_reaps_stalled_controllers_and_preserves_uncontrolled_vehicles() {
    use crate::contract::bots::{BotCombatEvent, BotId};

    let parameters = BattleParameters {
        spotting_retention_ticks: 0,
        ..BattleParameters::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(
        &[1, 2],
        parameters,
        Some(crate::contract::BotBehavior::Stationary),
    );
    let bot = ParticipantId::bot(22);
    let start = battle.started_at + Duration::from_secs(1);
    for player in battle.players.values_mut() {
        player.vehicle.position = player.tank.position;
        player.visible_vehicles.clear();
    }
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire.clone()),
    };
    let (outbox, _outputs) = tokio::sync::mpsc::channel(256);
    let mut delivery = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    let controller = simulation
        .attach_bot(&mut delivery, id, BotId(22), start)
        .unwrap();
    let battle = simulation.active.get_mut(&id).unwrap();
    assert_eq!(battle.players[&bot].visible_vehicles, HashSet::from([22]));
    battle.advance_spotting(&mut delivery, &wire, id, start, &[]);
    assert!(battle.players[&bot].visible_vehicles.contains(&12));
    let human = battle.players.get_mut(&SHOOTER).unwrap();
    human.tank.position = Vec3::Z * 800.0;
    human.vehicle.position = human.tank.position;
    battle.advance_spotting(
        &mut delivery,
        &wire,
        id,
        start + Duration::from_secs(1),
        &[],
    );
    assert!(!battle.players[&bot].visible_vehicles.contains(&12));
    assert!(!battle.players[&bot].minimap_positions.contains_key(&12));

    let driver = battle.players.get_mut(&bot).unwrap();
    assert!(driver.tank.drive(1));
    for _ in 0..256 {
        delivery.bot_combat(bot, BotCombatEvent::SixthSense);
    }
    assert!(delivery.bot(bot).unwrap().closed());
    simulation.reap_bots(&mut delivery);
    assert!(delivery.bot(bot).is_none());
    let driver = &simulation.active[&id].players[&bot];
    assert!(!driver.entered);
    assert!(driver.ready);
    assert!(!driver.tank.is_driving());
    drop(controller);
    assert!(
        simulation
            .attach_bot(&mut delivery, id, BotId(22), start)
            .is_ok()
    );
}
