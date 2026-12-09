use super::{
    Peer, Pickle, ScriptDispatch, Value, ammunition_flow::pickle_value, equipment_flow::full_cache,
    player_fixture, telemetry_capture,
};
use opentelemetry_sdk::trace::SpanData;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wot_accounts::test_support::{self as accounts, GarageCatalog, PostgresAccounts};
use wot_platform::mercury::{net::codec::Codec, script::StringValue};
use wot_player_sessions::{Gateway, GatewayConfig};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR with arena terrain"]
async fn garage_queue_launches_solo_and_multiplayer_random_battles() {
    exercise_match(false).await;
    exercise_match(true).await;
}

async fn exercise_match(with_opponent: bool) {
    telemetry_capture::exporter();
    let resources =
        wot_resources::ResourceBundle::open(Path::new(&std::env::var("WOT_RESOURCE_DIR").unwrap()))
            .unwrap();
    let starting_tag = resources.starting_dog_tag().unwrap();
    let repository = PostgresAccounts::new(
        wot_server_runtime::test_support::connect_database(
            &std::env::var("WOT_TEST_DATABASE_URL").unwrap(),
            4,
        )
        .await
        .unwrap(),
    );
    let login_name = format!(
        "random_{}@example.test",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let tank = ["ussr:R04_T-34".to_owned()];
    let driver = if with_opponent {
        "Matched Driver"
    } else {
        "Solo Driver"
    };
    let account =
        player_fixture::insert_player(&repository, &login_name, driver, "password", &tank)
            .await
            .unwrap();
    let (opponent_login, opponent_account) = if with_opponent {
        let login = format!("guest_{login_name}");
        let account = player_fixture::insert_player(
            &repository,
            &login,
            "Matched Opponent",
            "password",
            &tank,
        )
        .await
        .unwrap();
        (Some(login), Some(account))
    } else {
        (None, None)
    };
    let catalog = Arc::new(GarageCatalog::load(resources.clone(), &tank).unwrap());
    let gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "127.0.0.1:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients: 1 + usize::from(with_opponent),
            max_pending: 1,
            training_room_visible: false,
            periphery_id: 250,
        },
        &resources,
        player_fixture::gateway_accounts(&repository, &catalog),
        wot_social::postgres::service(
            repository.connection_pool(),
            accounts::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let runtime = tokio::runtime::Handle::current();
    let (shutdown, shutdown_rx) = tokio::sync::watch::channel(false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let controller_server = tokio::spawn(gateway.bot_connectors().serve(listener, shutdown_rx));
    let (login, _) = gateway.addresses().unwrap();
    let training = gateway.training_battle_launches();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(stopping));
    let result = tokio::task::spawn_blocking(move || {
        assert!(
            runtime
                .block_on(training.options())
                .unwrap()
                .maps
                .is_empty()
        );
        let script = ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
        let controller = with_opponent.then(|| {
            let (outbox, mut stream, _) = super::admin_battle_flow::connect_bot(
                &runtime,
                address,
                "Fixture Controller",
                None,
            );
            let seats = runtime.spawn(async move {
                let mut bots = BTreeSet::new();
                while bots.len() < 28 {
                    let event = stream
                        .message()
                        .await
                        .unwrap()
                        .expect("registered controller stream");
                    if matches!(
                        event.message,
                        Some(wot_bot_protocol::server_message::Message::BattleStarted(_))
                    ) {
                        let seat = event.seat.unwrap();
                        assert!(bots.insert((seat.battle_id, seat.bot_id)));
                    }
                }
                (bots, stream)
            });
            (outbox, seats)
        });
        let peer = garage_peer(&script, login, &login_name);
        let opponent = opponent_login.map(|login_name| garage_peer(&script, login, &login_name));
        let arena = exercise_queue(&script, peer, opponent, driver, starting_tag);
        if let Some((_outbox, seats)) = controller {
            let (bots, _stream) = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(10), seats)
                    .await
                    .unwrap()
                    .unwrap()
            });
            assert!(bots.iter().all(|(battle, _)| u64::from(*battle) == arena));
        }
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    shutdown.send(true).unwrap();
    controller_server.await.unwrap().unwrap();
    result.unwrap();
    assert_queue_trace(account, opponent_account, starting_tag);
}

fn garage_peer(script: &ScriptDispatch, login: std::net::SocketAddr, login_name: &str) -> Peer {
    let mut peer = Peer::new(None);
    peer.expected_arena_type = 1;
    peer.connect(login, login_name, "password");
    peer.until(script, |p| p.created && p.shown);
    full_cache(&mut peer, script);
    peer
}

fn enqueue(peer: &mut Peer, script: &ScriptDispatch, vehicle: i32) {
    peer.command(
        script,
        "doCmdIntArr",
        vec![
            Value::Int16(202),
            Value::Int16(700),
            Value::Seq([1, vehicle, 1, 0].into_iter().map(Value::Int32).collect()),
        ],
    );
}

fn callback(peer: &Peer, since: usize, method: &str) -> bool {
    peer.methods[since..]
        .iter()
        .any(|(name, args)| name == method && args.first().and_then(Value::as_i64) == Some(1))
}

fn exercise_queue(
    script: &ScriptDispatch,
    mut peer: Peer,
    mut opponent: Option<Peer>,
    driver: &str,
    starting_tag: [i32; 2],
) -> u64 {
    enqueue(&mut peer, script, 9999);
    peer.until(script, |p| callback(p, 0, "onEnqueueFailure"));
    enqueue(&mut peer, script, 1);
    peer.until(script, |p| callback(p, 0, "onEnqueued"));
    peer.command(
        script,
        "doCmdInt",
        vec![Value::Int16(202), Value::Int16(701), Value::Int64(1)],
    );
    peer.until(script, |p| callback(p, 0, "onDequeued"));

    let since = peer.methods.len();
    let start = Instant::now();
    enqueue(&mut peer, script, 1);
    peer.until(script, |p| callback(p, since, "onEnqueued"));
    if let Some(other) = &mut opponent {
        enqueue(other, script, 1);
        other.until(script, |p| callback(p, 0, "onEnqueued"));
    }
    let players = 1 + i64::from(opponent.is_some());
    peer.command(
        script,
        "doCmdInt3",
        vec![
            Value::Int16(202),
            Value::Int16(502),
            Value::Int64(1),
            Value::Int64(0),
            Value::Int64(0),
        ],
    );
    peer.until(script, |p| {
        p.methods[since..].iter().any(|(name, args)| {
            name == "receiveQueueInfo"
                && super::dict(&pickle_value(&args[0]), "players") == Pickle::I64(players)
        })
    });
    peer.until_with_timeout(
        script,
        Duration::from_secs(75),
        |p| p.resets == 1,
        |p| {
            format!(
                " after queue callbacks {:?}",
                p.methods[since..]
                    .iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>()
            )
        },
    );
    assert!(start.elapsed() >= Duration::from_secs(30));
    peer.enable_entities();
    peer.until(script, |p| p.vehicles_info.is_some());
    assert_eq!(peer.global_chat_enabled, Some(false));
    assert!(peer.geometry.is_some());
    let allied_vehicles = assert_roster(script, &peer, driver, opponent.is_some());
    assert_allied_vehicle_creation(script, &mut peer, &allied_vehicles, starting_tag);
    if let Some(other) = &mut opponent {
        other.until(script, |p| p.resets == 1);
        other.enable_entities();
        other.until(script, |p| p.vehicles_info.is_some());
        assert_eq!(other.entered_arena, peer.entered_arena);
        other.command(script, "setClientReady", vec![]);
    }
    peer.command(script, "setClientReady", vec![]);
    let countdown = |p: &Peer| {
        p.methods.iter().any(|(name, args)| {
            if name != "updateArena" {
                return false;
            }
            let [Value::UInt8(3), Value::String(StringValue::Raw(data))] = &args[..] else {
                return false;
            };
            let period = wot_platform::client_formats::pickle::from_reader(
                flate2::read::ZlibDecoder::new(data.as_slice()),
            );
            matches!(period, Ok(Pickle::Tuple(fields)) if fields.first() == Some(&Pickle::I64(2))
                && fields.get(2) == Some(&Pickle::I64(30)))
        })
    };
    peer.until(script, countdown);
    assert_driver_spawn(script, &mut peer);
    if let Some(other) = &mut opponent {
        other.until(script, countdown);
        assert_driver_spawn(script, other);
    }
    peer.entered_arena.unwrap().0
}

fn assert_driver_spawn(script: &ScriptDispatch, peer: &mut Peer) {
    let cell = peer.cell.as_ref().unwrap();
    let parent = cell.vehicle_id;
    let avatar = script.entity_from_name("Avatar").unwrap().1;
    let Value::Dict(properties) =
        Value::read(&mut cell.properties.as_slice(), &avatar.cell_data_ty).unwrap()
    else {
        panic!("expected Avatar cell properties");
    };
    assert_eq!(
        properties["playerVehicleID"].as_i64(),
        Some(i64::from(parent))
    );
    let vehicle_type = script.entity_from_name("Vehicle").unwrap().0;
    let vehicle = peer
        .arena_entities
        .iter()
        .find(|e| e.entity_id == parent)
        .unwrap();
    assert_eq!(vehicle.type_id, vehicle_type);
    let spawn = vehicle.position;

    peer.until(script, |p| {
        p.avatar_position_frames > 0 && p.positions.contains_key(&parent)
    });
    assert!(peer.spectator_bindings.is_empty());
    assert_eq!(peer.positions[&parent], spawn);
}

fn assert_roster(
    script: &ScriptDispatch,
    peer: &Peer,
    driver: &str,
    with_opponent: bool,
) -> BTreeSet<u32> {
    let schema = script.entity_from_name("AvatarVehiclesInfo").unwrap().1;
    let children = schema.properties.len() + schema.client_methods.len() + 1;
    let node = peer.vehicles_info.as_ref().unwrap();
    let mut properties = &node[19 + children + children.div_ceil(8)..];
    let ty = &schema
        .properties
        .iter()
        .find(|p| p.name.as_ref() == "vehiclesInfo")
        .unwrap()
        .ty;
    let Value::Seq(rows) = Value::read(&mut properties, ty).unwrap() else {
        panic!("expected roster rows")
    };
    let mut names = BTreeSet::new();
    let mut teams = [BTreeSet::new(), BTreeSet::new()];
    let mut human_teams = BTreeSet::new();
    for row in rows {
        let Value::Dict(row) = row else {
            panic!("expected roster row")
        };
        let Value::String(StringValue::String(name)) = &row["name"] else {
            panic!("expected roster name")
        };
        assert!(names.insert(name.clone()));
        if name == driver || name == "Matched Opponent" {
            assert!(human_teams.insert(row["team"].as_i64().unwrap()));
        }
        let team = match row["team"].as_i64() {
            Some(1) => &mut teams[0],
            Some(2) => &mut teams[1],
            team => panic!("unexpected team {team:?}"),
        };
        assert!(team.insert(u32::try_from(row["vehicleID"].as_i64().unwrap()).unwrap()));
    }
    assert!(teams.iter().all(|team| team.len() == 15));
    let mut expected = BTreeSet::from([driver.to_owned()]);
    let controller = if with_opponent {
        expected.insert("Matched Opponent".to_owned());
        "Fixture Controller"
    } else {
        "Stationary"
    };
    expected.extend((1..=30 - expected.len()).map(|id| format!("{controller} {id}")));
    assert_eq!(names, expected);
    let own = peer.cell.as_ref().unwrap().vehicle_id;
    teams.into_iter().find(|team| team.contains(&own)).unwrap()
}

fn assert_allied_vehicle_creation(
    script: &ScriptDispatch,
    peer: &mut Peer,
    allies: &BTreeSet<u32>,
    starting_tag: [i32; 2],
) {
    let (vehicle_type, schema) = script.entity_from_name("Vehicle").unwrap();
    peer.until(script, |p| {
        allies.iter().all(|id| {
            p.arena_entities
                .iter()
                .any(|e| e.entity_id == *id && e.type_id == vehicle_type)
        })
    });
    for vehicle in peer
        .arena_entities
        .iter()
        .filter(|e| allies.contains(&e.entity_id))
    {
        let mut properties = vehicle.properties.as_slice();
        let count = u8::read(&mut properties, &()).unwrap();
        let mut tag = None;
        for _ in 0..count {
            let id = u8::read(&mut properties, &()).unwrap();
            let property = &schema.properties[usize::from(id)];
            let value = Value::read(&mut properties, &property.ty).unwrap();
            if property.name.as_ref() == "dogTag" {
                tag = Some(value);
            }
        }
        let Some(Value::Dict(tag)) = tag else {
            panic!("Missing public vehicle dog tag")
        };
        assert_eq!(tag["defaultDogTag"], tag["dogTag"]);
        let Value::Dict(selected) = &tag["dogTag"] else {
            panic!("Invalid dog tag")
        };
        let Value::Seq(components) = &selected["components"] else {
            panic!("Invalid dog tag components")
        };
        assert_eq!(components.len(), starting_tag.len());
        for (component, id) in components.iter().zip(starting_tag) {
            let Value::Dict(component) = component else {
                panic!("Invalid dog tag component")
            };
            assert_eq!(component["id"], Value::Int32(id));
            assert_eq!(component["progress"], Value::Float32(0.));
            assert_eq!(component["grade"], Value::Int8(0));
        }
    }
}

fn has(span: &SpanData, key: &str, value: &str) -> bool {
    span.attributes
        .iter()
        .any(|a| a.key.as_str() == key && a.value.to_string() == value)
}

fn assert_queue_trace(account: i64, opponent: Option<i64>, starting_tag: [i32; 2]) {
    let with_opponent = opponent.is_some();
    let spans = telemetry_capture::exporter().get_finished_spans().unwrap();
    let matched = spans
        .iter()
        .find(|s| {
            s.name == "player_sessions.match_random_battle"
                && spans.iter().any(|root| {
                    root.span_context.trace_id() == s.span_context.trace_id()
                        && root.name == "game.command"
                        && has(root, "user.id", &account.to_string())
                        && has(root, "input.command_id", "700")
                })
        })
        .expect("match retained the native queue entry trace");
    let in_match = |s: &&SpanData| s.span_context.trace_id() == matched.span_context.trace_id();
    let enqueue = spans
        .iter()
        .filter(in_match)
        .find(|s| s.name == "player_sessions.enqueue_random_battle")
        .unwrap();
    let wait = spans
        .iter()
        .filter(in_match)
        .find(|s| s.name == "player_sessions.wait_for_random_battle")
        .unwrap();
    assert_eq!(wait.parent_span_id, enqueue.span_context.span_id());
    assert_eq!(matched.parent_span_id, wait.span_context.span_id());
    let launch = spans
        .iter()
        .filter(in_match)
        .find(|s| {
            s.name == "player_sessions.start_random_battle" && has(s, "output.outcome", "launched")
        })
        .unwrap();
    assert_eq!(launch.parent_span_id, matched.span_context.span_id());
    let bots = if with_opponent { 28 } else { 29 };
    let reservation = if with_opponent {
        "reserved"
    } else {
        "no_available_connector"
    };
    assert_eq!(
        spans
            .iter()
            .filter(in_match)
            .filter(
                |s| s.name == "battles.reserve_random_bot" && has(s, "output.outcome", reservation)
            )
            .count(),
        bots
    );
    assert!(
        spans
            .iter()
            .filter(in_match)
            .any(|s| s.name == "player_sessions.form_random_battle"
                && s.parent_span_id == launch.span_context.span_id()
                && has(s, "input.bots.count", &bots.to_string())
                && has(s, "output.outcome", "prepared"))
    );
    assert!(
        spans
            .iter()
            .filter(in_match)
            .any(|s| s.name == "battles.prepare"
                && has(
                    s,
                    "input.dog_tag.background_id",
                    &starting_tag[0].to_string()
                )
                && has(
                    s,
                    "input.dog_tag.engraving_id",
                    &starting_tag[1].to_string()
                )
                && has(s, "input.battle.spotting_system", "arcade")
                && has(s, "input.battle.global_chat_enabled", "false"))
    );
    assert!(
        spans
            .iter()
            .filter(in_match)
            .any(|s| s.name == "player_sessions.handoff_to_arena"
                && has(s, "output.outcome", "handed_off"))
    );
    assert!(
        spans
            .iter()
            .filter(in_match)
            .any(|s| s.name == "mercury.response"
                && has(s, "rpc.method", "onEnqueued")
                && has(s, "output.delivery", "sent"))
    );
    assert_ready_trace(&spans, account, opponent);
}

fn assert_ready_trace(spans: &[SpanData], account: i64, opponent: Option<i64>) {
    let child_of = |child: &SpanData, parent: &SpanData| {
        child.parent_span_id == parent.span_context.span_id()
            && child.span_context.trace_id() == parent.span_context.trace_id()
    };
    let mut readiness = Vec::new();
    for player in std::iter::once(account).chain(opponent) {
        let command = spans
            .iter()
            .find(|s| {
                s.name == "game.command"
                    && has(s, "rpc.method", "setClientReady")
                    && has(s, "user.id", &player.to_string())
                    && has(s, "output.outcome", "ready")
            })
            .expect("native player readiness");
        readiness.push(command);
    }
    let countdown = spans
        .iter()
        .find(|s| {
            s.name == "battles.period"
                && has(s, "output.phase", "countdown")
                && has(s, "input.players.count", "30")
                && readiness.iter().any(|ready| child_of(s, ready))
        })
        .expect("last ready player started the countdown before the loading timeout");
    assert_eq!(
        spans
            .iter()
            .filter(|s| s.name == "mercury.response"
                && child_of(s, countdown)
                && has(s, "rpc.method", "updateArena")
                && has(s, "output.delivery", "sent"))
            .count(),
        readiness.len()
    );
}
