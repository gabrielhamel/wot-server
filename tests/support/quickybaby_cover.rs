use super::super::{remote_parent, string_attribute, unsigned_attribute};
use super::*;
use std::{fs, path::Path};

const GATE: u32 = 77;
const TARGET_BEHIND_WALL: u32 = 11;
const TARGET_BEHIND_GATE: u32 = 13;
const TRACEPARENT: &str = "00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01";

fn cover_bundle() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let bundle = directory.path();
    wot_resources::ResourceBundle::write_manifest(bundle, Default::default()).unwrap();
    let map = bundle
        .join("res")
        .join(crate::training_room_flow::BATTLE_GEOMETRY);
    let models = bundle.join("res/collision-models");
    fs::create_dir_all(map.join("terrain")).unwrap();
    fs::create_dir_all(&models).unwrap();
    let source = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let public = Path::new(&source).join("res");
    for relative in [
        "scripts/arena_defs",
        "scripts/destructibles.xml",
        "scripts/item_defs/vehicles/usa",
        "scripts/item_defs/vehicles/common",
        "system/data/material_kinds.xml",
    ] {
        let destination = bundle.join("res").join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        super::super::stage_package_file(&public.join(relative), &destination);
    }
    fs::copy(
        Path::new(&source)
            .join("res")
            .join(crate::training_room_flow::BATTLE_GEOMETRY)
            .join("terrain/00000000.hmp"),
        map.join("terrain/00000000.hmp"),
    )
    .unwrap();
    wot_resources::pxml::to_writer(
        fs::File::create(map.join("space.settings")).unwrap(),
        &wot_resources::pxml::Element::new(),
    )
    .unwrap();

    // Both lanes cross the same gate. Only the first lane has a solid wall behind it.
    let mut placements = b"WCP2".to_vec();
    let mode_mask = 1_u32 << (crate::training_room_flow::BATTLE_ARENA_TYPE >> 16);
    for (model, native, part, health, width, z) in [
        (1_u32, GATE, 1, 15, 70.0, 14.0),
        (2, u32::MAX, 0, 0, 25.0, 24.0),
    ] {
        for field in [model, mode_mask, native] {
            placements.extend(field.to_le_bytes());
        }
        for value in
            glam::Affine3A::from_translation(glam::Vec3::new(0.0, 1000.0, z)).to_cols_array()
        {
            placements.extend(value.to_le_bytes());
        }
        let mut mesh = b"WCM5".to_vec();
        let a = [0.0, -2.0, 0.0];
        let b = [0.0, 2.0, 0.0];
        let c = [width, 2.0, 0.0];
        let d = [width, -2.0, 0.0];
        for triangle in [[a, b, c], [c, d, a]] {
            for field in [19_u32, 0, part, health, 0] {
                mesh.extend(field.to_le_bytes());
            }
            for value in triangle.into_iter().flatten() {
                mesh.extend(f32::to_le_bytes(value));
            }
        }
        fs::write(models.join(format!("{model:08x}.mesh")), mesh).unwrap();
    }
    fs::write(map.join("collision.bin"), placements).unwrap();
    directory
}

struct CoverRange(mpsc::Sender<Connection>);
struct Connection {
    input: Streaming<api::ClientMessage>,
    output: mpsc::Sender<Result<api::ServerMessage, Status>>,
    tick: u32,
    seat: api::Seat,
    poses: api::Poses,
}

#[tonic::async_trait]
impl BotConnector for CoverRange {
    type OpenStream = ReceiverStream<Result<api::ServerMessage, Status>>;
    async fn open(
        &self,
        request: Request<Streaming<api::ClientMessage>>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let mut input = request.into_inner();
        assert!(matches!(
            input.message().await?.and_then(|message| message.message),
            Some(client_message::Message::Register(_))
        ));
        let (output, stream) = mpsc::channel(16);
        output
            .send(Ok(api::ServerMessage {
                seat: None,
                message: Some(Message::Registered(api::Registered {
                    session_id: "1".repeat(32),
                })),
            }))
            .await
            .unwrap();
        self.0
            .send(Connection {
                input,
                output,
                seat: api::Seat {
                    battle_id: 17,
                    bot_id: 10,
                },
                tick: 0,
                poses: lane(TARGET_BEHIND_WALL, 10.0),
            })
            .await
            .map_err(|_| Status::cancelled("range closed"))?;
        Ok(Response::new(ReceiverStream::new(stream)))
    }
}

fn lane(target: u32, x: f32) -> api::Poses {
    let start = api::Vector3 {
        x,
        y: 1000.0,
        z: 4.0,
    };
    let enemy = api::Vector3 { z: 34.0, ..start };
    api::Poses {
        own: Some(api::Pose {
            vehicle: 10,
            position: Some(start),
            ..Default::default()
        }),
        visible: vec![api::Pose {
            vehicle: target,
            position: Some(enemy),
            ..Default::default()
        }],
        ..Default::default()
    }
}

impl Connection {
    async fn send(&self, message: Message) {
        self.output
            .send(Ok(api::ServerMessage {
                seat: Some(self.seat),
                message: Some(message),
            }))
            .await
            .unwrap();
    }

    async fn pose(&mut self) -> u32 {
        self.tick += 1;
        self.poses.tick = self.tick;
        self.send(Message::Poses(self.poses.clone())).await;
        self.tick
    }

    // Repeat observations while the executable loads its map. A command acknowledgement
    // and all later observations travel on the same ordered server stream.
    async fn next_gun_action(&mut self) -> Action {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                tokio::select! {
                    command = self.input.message() => {
                        let Some(client_message::Message::Command(command)) = command.unwrap().unwrap().message else { continue };
                        assert_eq!(command.seat, Some(self.seat));
                        let action = command.action.unwrap();
                        let outcome = match action {
                            Action::AimWorld(point) => {
                                follow_aim(self.poses.own.as_mut().unwrap(), point);
                                "accepted"
                            }
                            Action::Fire(_) => "fired",
                            Action::SelectShell(_) => "shell_change_started",
                            _ => "accepted",
                        };
                        self.send(Message::CommandResult(api::CommandResult {
                            request_id: command.request_id, tick: Some(self.tick),
                            outcome: outcome.into(), ..Default::default()
                        })).await;
                        if !matches!(action, Action::Drive(_) | Action::AimWorld(_)) {
                            return action;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(100)) => { self.pose().await; }
                }
            }
        }).await.expect("packaged connector did not send the next expected command")
    }

    async fn state(&self, state: &api::State) {
        self.send(Message::StateChanged(api::StateChanged {
            tick: self.tick,
            state: Some(state.clone()),
        }))
        .await;
    }
}

async fn target_behind_wall(connection: &mut Connection) -> (api::State, u32) {
    let mut assignment = assignment(10);
    let mut state = assignment.state.take().unwrap();
    state.roster.retain(|row| row.vehicle != 12);
    state
        .visible
        .retain(|row| row.vehicle == TARGET_BEHIND_WALL);
    let ap = &mut state.own.as_mut().unwrap().shells[0];
    ap.loaded = 1;
    let shell_id = u32::try_from(ap.shell).unwrap();
    // Exercise the conservative fallback when the target's model is unavailable.
    state.visible[0].appearance = None;
    assignment.state = Some(state.clone());
    assignment.poses = Some(connection.poses.clone());
    connection.send(Message::BattleStarted(assignment)).await;
    (state, shell_id)
}

fn switch_to_gate(mut state: api::State) -> impl AsyncFnOnce(&mut Connection) {
    async move |connection| {
        state.visible[0].health = 0;
        state.visible.push(api::VehicleContact {
            vehicle: TARGET_BEHIND_GATE,
            health: 40,
            ..Default::default()
        });
        connection.state(&state).await;
        connection.poses = lane(TARGET_BEHIND_GATE, 50.0);
        connection.pose().await;
    }
}

async fn destroy_gate(connection: &mut Connection) {
    let tick = connection.tick;
    connection
        .send(Message::SceneryChanged(api::SceneryChanged {
            tick,
            fragments: vec![api::DestroyedFragment {
                native: GATE,
                part: 1,
            }],
            traceparent: Some(TRACEPARENT.into()),
        }))
        .await;
    connection.pose().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires WOT_QUICKYBABY_BIN and WOT_RESOURCE_DIR with a Lakeville elevation tile"]
async fn packaged_quickybaby_clears_a_gate_and_resumes_fire_only_on_a_lane_without_solid_cover() {
    let resources = cover_bundle();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (connection, mut connected) = mpsc::channel(1);
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(BotConnectorServer::new(CoverRange(connection)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );

    let (exported, collector_address) = start_collector().await;
    let _bot =
        PackagedBot::start_with_resources(endpoint, Some(collector_address), resources.path());
    let connection = tokio::time::timeout(Duration::from_secs(15), connected.recv())
        .await
        .unwrap()
        .unwrap();
    let mut range = Actor::named("Range operator").who_can(connection);
    let (state, shell_id) = range.attempts_to_async(target_behind_wall).await;
    let blocked_tick = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            range.attempts_to_async(Connection::pose).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Some(tick) = exported.lock().unwrap().spans.iter().find_map(|span| {
                (span.name == "bot.decide"
                    && unsigned_attribute(span, "output.target.entity_id")
                        == Some(TARGET_BEHIND_WALL)
                    && string_attribute(span, "output.bot.shot_intent").is_none())
                .then(|| unsigned_attribute(span, "input.arena.tick"))
                .flatten()
            }) {
                break tick;
            }
        }
    })
    .await
    .expect("the packaged bot must process the solid wall before changing lanes");

    range.attempts_to_async(switch_to_gate(state)).await;
    assert!(
        matches!(
            range.attempts_to_async(Connection::next_gun_action).await,
            Action::Fire(_)
        ),
        "loaded AP should clear the gate"
    );

    range.attempts_to_async(destroy_gate).await;
    assert!(
        matches!(
            range.attempts_to_async(Connection::next_gun_action).await,
            Action::Fire(_)
        ),
        "the bot should fire again at the exposed target"
    );

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            {
                let export = exported.lock().unwrap();
                let observed = export.spans.iter().any(|span| {
                    span.name == "bot.observe_scenery"
                        && span.trace_id == [0xaa; 16]
                        && span.parent_span_id == [0xbb; 8]
                        && remote_parent(span)
                        && unsigned_attribute(span, "input.scenery.fragments.count") == Some(1)
                        && unsigned_attribute(span, "output.scenery.fragments.count") == Some(1)
                });
                let blocked = export.spans.iter().any(|span| {
                    span.name == "bot.decide"
                        && unsigned_attribute(span, "input.arena.tick") == Some(blocked_tick)
                        && unsigned_attribute(span, "output.target.entity_id")
                            == Some(TARGET_BEHIND_WALL)
                        && string_attribute(span, "output.bot.shot_intent").is_none()
                });
                let decision = |intent, shell, covers| {
                    export.spans.iter().any(|span| {
                        span.name == "bot.decide"
                            && unsigned_attribute(span, "output.target.entity_id")
                                == Some(TARGET_BEHIND_GATE)
                            && string_attribute(span, "output.bot.shot_intent") == Some(intent)
                            && unsigned_attribute(span, "output.shell.compact_descr") == Some(shell)
                            && unsigned_attribute(span, "output.bot.cover_fragments")
                                == Some(covers)
                    })
                };
                if observed
                    && blocked
                    && decision("clear_cover", shell_id, 1)
                    && decision("area", shell_id, 0)
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("missing packaged cover, damage, blocked-lane, or remote scenery trace");
}
