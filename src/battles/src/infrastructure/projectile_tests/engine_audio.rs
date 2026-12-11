use super::*;
use crate::application::{VehicleCommand, VehicleControl};
use wot_platform::mercury::app::client::element::id::ENTITY_PROPERTY;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn driver_receives_gear_changes_with_rpm_drops_and_delivery_trace() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        battle.parameters,
    )
    .unwrap();
    let other = battle.players.get_mut(&VICTIM).unwrap();
    other.tank.position = Vec3::X * 50.0;
    other.vehicle.position = other.tank.position;
    let start = battle.started_at;
    let properties = &wire
        .dispatch
        .entity_from_name("Avatar")
        .unwrap()
        .1
        .properties;
    let element = |name| {
        let index = properties.iter().position(|p| &*p.name == name).unwrap();
        ENTITY_PROPERTY
            .from_exposed_id(properties.len() as u16, index as u16)
            .0
    };
    let gear_element = element("ownVehicleGear");
    let rpm_element = element("ownVehicleAuxPhysicsData");
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("engine-audio")));
    tracing::subscriber::with_default(subscriber, || {
        let mut tick = |tick, speed, flags, reject: bool| {
            delivery.reject_avatar_property = reject.then_some((SHOOTER, gear_element));
            delivery.avatar_properties.clear();
            let battle = simulation.active.get_mut(&id).unwrap();
            battle.physics.seed_vehicle_velocity(
                &mut battle.players,
                SHOOTER,
                Vec3::Z * speed,
                0.0,
            );
            tracing::info_span!("game.command", tick).in_scope(|| {
                simulation.vehicle_control_with_delivery(
                    &mut delivery,
                    VehicleControl {
                        participant: SHOOTER,
                        entity_id: 11,
                        method: "vehicle_moveWith".into(),
                        argument_count: 1,
                        command: VehicleCommand::Drive(flags),
                    },
                );
            });
            simulation.active.get_mut(&id).unwrap().advance_vehicles(
                &mut delivery,
                &wire,
                id,
                start + TICK * tick,
            );
            assert!(
                delivery
                    .avatar_properties
                    .iter()
                    .all(|(recipient, element, _)| {
                        *element != gear_element || *recipient == SHOOTER
                    }),
                "unexpected peer gear update on tick {tick}: {:?}",
                delivery.avatar_properties,
            );
            delivery
                .avatar_properties
                .iter()
                .filter(|(recipient, element, _)| {
                    *recipient == SHOOTER && [gear_element, rpm_element].contains(element)
                })
                .map(|(_, element, bytes)| (*element, *bytes.last().unwrap()))
                .collect::<Vec<_>>()
        };
        let first_gear = tick(1, 2.0, 1, false);
        assert_eq!(first_gear[0].0, rpm_element);
        assert_eq!(first_gear[1..], [(gear_element, 1)]);
        let failed_shift = tick(2, 2.9, 1, true);
        assert_eq!(failed_shift.len(), 1);
        assert_eq!(failed_shift[0].0, rpm_element);
        assert!(failed_shift[0].1 < first_gear[0].1);
        let recovered_shift = tick(3, 2.9, 1, false);
        assert_eq!(recovered_shift[0].0, rpm_element);
        assert!(recovered_shift[0].1 < first_gear[0].1);
        assert_eq!(recovered_shift[1..], [(gear_element, 2)]);
        assert_eq!(
            tick(4, 2.9, 1, false)
                .iter()
                .map(|(element, _)| *element)
                .collect::<Vec<_>>(),
            [rpm_element]
        );
        assert_eq!(
            tick(5, 0.0, 0, false),
            [(rpm_element, 42), (gear_element, 0)]
        );
    });
    let spans = exporter.get_finished_spans().unwrap();
    for (tick, delivered) in [("2", "0"), ("3", "1")] {
        let has = |span: &opentelemetry_sdk::trace::SpanData, key, value| {
            span.attributes
                .iter()
                .any(|field| field.key.as_str() == key && field.value.to_string() == value)
        };
        let command = spans
            .iter()
            .find(|span| span.name == "game.command" && has(span, "tick", tick))
            .unwrap();
        let child_of = |name, parent: &opentelemetry_sdk::trace::SpanData| {
            spans
                .iter()
                .find(|span| {
                    span.name == name
                        && span.parent_span_id == parent.span_context.span_id()
                        && span.span_context.trace_id() == parent.span_context.trace_id()
                })
                .unwrap()
        };
        let control = child_of("battles.control", command);
        let motion = child_of("battles.world_motion", control);
        let replication = spans
            .iter()
            .find(|span| {
                span.name == "battles.replication"
                    && span.parent_span_id == motion.span_context.span_id()
                    && span.span_context.trace_id() == command.span_context.trace_id()
                    && has(span, "input.replication.kind", "hull_aim")
            })
            .unwrap();
        assert!(has(replication, "input.engine.gear", "2"));
        assert!(has(replication, "input.engine.gear_changed", "true"));
        assert!(
            replication
                .attributes
                .iter()
                .any(|field| field.key.as_str() == "input.engine.relative_rpm")
        );
        assert!(has(replication, "output.delivered.count", delivered));
        if delivered == "0" {
            assert!(matches!(
                replication.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            assert!(!replication.events.is_empty());
        }
    }
}
