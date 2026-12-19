use super::*;
use crate::mercury::net::packet::{Packet, PacketConfig};
use blowfish::cipher::KeyInit;
use wot_screenplay::Actor;

fn receive_packet(peer: &mut PacketSocket) -> Packet {
    peer.recv().unwrap().0
}

fn connect_player(gateway: &mut Actor<App>) -> (Actor<PacketSocket>, SocketAddr, ClientKey) {
    let localhost = "127.0.0.1:0".parse().unwrap();
    let mut player = Actor::named("Player").who_can(PacketSocket::bind(localhost).unwrap());
    player
        .attempts_to(|peer| peer.set_recv_timeout(Some(Duration::from_secs(1))))
        .unwrap();
    let addr = player.asks(PacketSocket::addr).unwrap();
    let server = gateway.asks(App::addr).unwrap();
    let cipher = Arc::new(Blowfish::new_from_slice(&[42; 56]).unwrap());
    player.attempts_to(|peer| peer.set_encryption(server, cipher.clone()));
    gateway.attempts_to(|app| app.pending_clients.insert(addr, (1, Instant::now())));
    let client = gateway
        .attempts_to(|app| app.answer_login_success(addr, cipher))
        .unwrap();
    player.attempts_to(receive_packet);

    (player, server, client)
}

fn mark_idle(client: ClientKey, timeout: Duration) -> impl FnOnce(&mut App) {
    move |app| app.clients.get_mut(client.slot).unwrap().last_received = Instant::now() - timeout
}

fn poll_now(app: &mut App) -> Event {
    app.poll_until(Instant::now())
}

#[test]
fn arena_snapshot_depends_on_reliable_vehicle_creation() {
    use crate::mercury::app::client::element::arena::{
        AvatarPosition, CreateArenaEntity, VehiclePosition,
    };
    use glam::Vec3;

    let localhost = "127.0.0.1:0".parse().unwrap();
    let mut gateway =
        Actor::named("Gateway").who_can(App::new(localhost, Script::default()).unwrap());
    let (mut player, server, client) = connect_player(&mut gateway);

    gateway
        .attempts_to(|app| {
            app.send_arena_element(
                client,
                CreateArenaEntity {
                    entity_id: 42,
                    type_id: 6,
                    position: Vec3::ZERO,
                    direction: Vec3::ZERO,
                    properties: vec![],
                },
            )
        })
        .unwrap();
    gateway
        .attempts_to(|app| {
            app.arena_tick(
                client,
                1,
                AvatarPosition {
                    reference: 0,
                    position: Vec3::ZERO,
                    direction: Vec3::ZERO,
                },
                std::iter::once(VehiclePosition {
                    reference: 0,
                    entity_id: 42,
                    position: Vec3::X,
                    direction: Vec3::ZERO,
                }),
            )
        })
        .unwrap();

    let creation = player.attempts_to(receive_packet);
    let pose = player.attempts_to(receive_packet);
    let mut reliable = PacketConfig::new();
    creation.read_config(&mut reliable).unwrap();
    let mut unreliable = PacketConfig::new();
    pose.read_config(&mut unreliable).unwrap();
    assert!(reliable.reliable());
    assert!(!unreliable.reliable());
    assert_eq!(
        unreliable.last_reliable_sequence_num(),
        Some(reliable.sequence_num())
    );
    let mut receiver = Protocol::new();
    assert!(receiver.accept(pose.clone(), server).is_err());
    assert!(receiver.accept(creation, server).is_ok());
    assert!(receiver.accept(pose, server).is_ok());
}

#[test]
fn udp_transport_counts_acks_as_activity_and_exports_diagnostics() {
    use opentelemetry::trace::TracerProvider;
    use opentelemetry::{Value, metrics::MeterProvider};
    use opentelemetry_sdk::{
        metrics::{
            InMemoryMetricExporter, SdkMeterProvider,
            data::{AggregatedMetrics, MetricData},
        },
        trace::{InMemorySpanExporter, SdkTracerProvider},
    };
    use tracing_subscriber::{filter::LevelFilter, prelude::*};

    let _idle_disconnect = IDLE_DISCONNECT_TEST_LOCK.lock().unwrap();
    let metrics = InMemoryMetricExporter::default();
    let meters = SdkMeterProvider::builder()
        .with_periodic_exporter(metrics.clone())
        .build();
    let traces = InMemorySpanExporter::default();
    let tracers = SdkTracerProvider::builder()
        .with_simple_exporter(traces.clone())
        .build();
    let subscriber = tracing_subscriber::registry().with(
        tracing_opentelemetry::layer()
            .with_tracer(tracers.tracer("mercury-test"))
            .with_filter(LevelFilter::INFO),
    );
    let _subscriber = tracing::subscriber::set_default(subscriber);

    let localhost = "127.0.0.1:0".parse().unwrap();
    let mut gateway =
        Actor::named("Gateway").who_can(App::new(localhost, Script::default()).unwrap());
    gateway.attempts_to(|app| app.configure_metrics(&meters.meter("mercury-test")));
    let (mut player, server_addr, client) = connect_player(&mut gateway);
    gateway.attempts_to(|app| app.enable_arena_cell(client, 1));
    let idle_timeout = Duration::from_secs(120);

    for (cumulative, retransmit) in [(false, false), (true, false), (false, true)] {
        gateway
            .attempts_to(|app| app.send_simple(client, client::element::TickSync { tick: 1 }))
            .unwrap();
        assert!(matches!(gateway.attempts_to(poll_now), Event::Timeout));
        let sent = player.attempts_to(receive_packet);
        assert!(gateway.asks(|app| app.has_pending_reliable(client)));
        let mut config = PacketConfig::new();
        sent.read_config(&mut config).unwrap();
        let sequence = config.sequence_num();
        if retransmit {
            gateway
                .attempts_to(|app| app.retry_reliable(Duration::ZERO, RESEND_GIVE_UP))
                .unwrap();
            let resent = player.attempts_to(receive_packet);
            assert_eq!(resent.slice(), sent.slice());
            assert!(gateway.asks(|app| app.has_pending_reliable(client)));
        }

        let mut ack = Packet::new();
        let mut config = PacketConfig::new();
        config.set_on_channel(true);
        if cumulative {
            config.set_cumulative_ack(sequence + 1);
        } else {
            config.single_acks_mut().push_back(sequence);
        }
        ack.write_config(&mut config);
        gateway.attempts_to(mark_idle(client, idle_timeout));
        player
            .attempts_to(|peer| peer.send(&ack, server_addr))
            .unwrap();
        assert!(matches!(gateway.attempts_to(poll_now), Event::Timeout));
        assert!(!gateway.asks(|app| app.has_pending_reliable(client)));
        gateway.attempts_to(|app| app.disconnect_idle_clients(idle_timeout));
        assert!(
            gateway.asks(|app| app.client(client)).is_ok(),
            "ACK-only traffic should keep the arena client connected"
        );
    }

    gateway
        .attempts_to(|app| app.send_simple(client, client::element::TickSync { tick: 2 }))
        .unwrap();
    assert!(matches!(gateway.attempts_to(poll_now), Event::Timeout));
    player.attempts_to(receive_packet);
    gateway
        .attempts_to(|app| app.retry_reliable(Duration::ZERO, RESEND_GIVE_UP))
        .unwrap();
    player.attempts_to(receive_packet);
    gateway
        .attempts_to(|app| app.retry_reliable(RESEND_TIMEOUT, Duration::ZERO))
        .unwrap();

    gateway.attempts_to(mark_idle(client, idle_timeout));
    let mut invalid = Packet::new();
    invalid.write_flags(0x8000);
    for _ in 0..10 {
        player
            .attempts_to(|peer| peer.send(&invalid, server_addr))
            .unwrap();
        assert!(matches!(gateway.attempts_to(poll_now), Event::Timeout));
    }
    let unknown = std::net::UdpSocket::bind(localhost).unwrap();
    unknown.send_to(&[0], server_addr).unwrap();
    assert!(matches!(gateway.attempts_to(poll_now), Event::IoError(_)));

    gateway.attempts_to(|app| app.disconnect_idle_clients(idle_timeout));
    assert_eq!(
        gateway.attempts_to(App::take_disconnected_clients),
        vec![client]
    );

    meters.force_flush().unwrap();
    let exports = metrics.get_finished_metrics().unwrap();
    let metrics: HashMap<_, _> = exports
        .last()
        .unwrap()
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .map(|metric| (metric.name(), metric.data()))
        .collect();
    for (name, expected) in [
        (
            "wot.mercury.ack.rtt",
            HashMap::from([("single", 1), ("cumulative", 1)]),
        ),
        ("wot.mercury.outbox.age", HashMap::from([("sent", 4)])),
    ] {
        let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metrics[name] else {
            panic!("expected histogram for {name}");
        };
        let counts = histogram
            .data_points()
            .map(|point| {
                let label = point.attributes().next().unwrap();
                assert_eq!(point.attributes().count(), 1);
                (label.value.as_str().into_owned(), point.count())
            })
            .collect::<HashMap<_, _>>();
        assert_eq!(
            counts,
            expected
                .into_iter()
                .map(|(label, count)| (label.to_owned(), count))
                .collect()
        );
    }

    let AggregatedMetrics::U64(MetricData::Sum(sum)) = metrics["wot.mercury.packet.rejections"]
    else {
        panic!("expected rejection counter");
    };
    let counts: HashMap<_, _> = sum
        .data_points()
        .map(|point| {
            let labels: HashMap<_, _> = point
                .attributes()
                .map(|kv| (kv.key.as_str(), kv.value.as_str()))
                .collect();
            assert_eq!(labels.len(), 3);
            assert_eq!(labels["listener"], "base");
            (
                (labels["session.stage"].clone(), labels["reason"].clone()),
                point.value(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        HashMap::from([
            (("established".into(), "unknown_flags".into()), 10),
            (("unestablished".into(), "datagram_size".into()), 1),
        ])
    );

    let AggregatedMetrics::U64(MetricData::Sum(retransmits)) =
        metrics["wot.mercury.retransmissions"]
    else {
        panic!("expected retransmissions counter");
    };
    let sent = retransmits
        .data_points()
        .find(|point| {
            point
                .attributes()
                .any(|kv| kv.key.as_str() == "outcome" && kv.value.as_str() == "sent")
        })
        .unwrap();
    assert_eq!(sent.value(), 2);
    let AggregatedMetrics::U64(MetricData::Sum(exhaustions)) =
        metrics["wot.mercury.retry.exhaustion"]
    else {
        panic!("expected exhaustion counter");
    };
    let established = exhaustions
        .data_points()
        .find(|point| {
            point
                .attributes()
                .any(|kv| kv.key.as_str() == "session.stage" && kv.value.as_str() == "established")
        })
        .unwrap();
    assert_eq!(established.value(), 1);

    let spans = traces.get_finished_spans().unwrap();
    let [exhaustion, burst, idle] = spans.as_slice() else {
        panic!("expected retry, rejection and idle diagnostics, got {spans:?}");
    };
    assert_eq!(exhaustion.name, "mercury.retry_exhausted");
    assert_eq!(
        exhaustion.parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
    assert!(matches!(
        exhaustion.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert_eq!(exhaustion.events.len(), 1);
    let attrs: HashMap<_, _> = exhaustion
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str(), &kv.value))
        .collect();
    assert_eq!(
        attrs["mercury.session.id"],
        &Value::I64(client.slot.diagnostic_id())
    );
    assert_eq!(attrs["output.retries.scheduled_count"], &Value::I64(1));
    assert_eq!(burst.name, "mercury.packet_reject_burst");
    assert_eq!(burst.parent_span_id, opentelemetry::trace::SpanId::INVALID);
    assert!(matches!(
        burst.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert_eq!(burst.events.len(), 1);
    let attrs: HashMap<_, _> = burst
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str(), &kv.value))
        .collect();
    assert_eq!(
        attrs["mercury.session.id"],
        &Value::I64(client.slot.diagnostic_id())
    );
    assert_eq!(attrs["output.rejections.count"], &Value::I64(8));
    assert_eq!(attrs["output.reason"].as_str(), "unknown_flags");
    assert_eq!(idle.name, "mercury.idle_disconnect");
    assert_eq!(idle.parent_span_id, opentelemetry::trace::SpanId::INVALID);
    assert!(matches!(
        idle.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert_eq!(idle.events.len(), 1);
    let attrs: HashMap<_, _> = idle
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str(), &kv.value))
        .collect();
    assert_eq!(
        attrs["mercury.session.id"],
        &Value::I64(client.slot.diagnostic_id())
    );
    assert_eq!(attrs["input.arena.active"], &Value::Bool(true));
    assert_eq!(attrs["input.idle.timeout_ms"], &Value::I64(120_000));
    assert!(matches!(attrs["input.idle.elapsed_ms"], Value::I64(elapsed) if *elapsed >= 120_000));
    assert_eq!(attrs["output.outcome"].as_str(), "disconnected");
}
