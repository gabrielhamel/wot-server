use super::*;
use std::io::Write;
use wot_mercury::mercury::script;
use wot_screenplay::Actor;

#[test]
fn round_phase_decodes_only_bounded_native_period_messages() {
    fn payload(phase: i32) -> Vec<u8> {
        let data = if phase == 4 {
            wot_mercury::pickle!(((phase), (100.0), (60.0), (1, 1)))
        } else {
            wot_mercury::pickle!(((phase), (100.0), (10), []))
        };
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&pickle::to_bytes(&data)).unwrap();
        encoder.finish().unwrap()
    }
    let driver = Actor::named("Driver").who_can(period);
    for (id, phase, duration_seconds) in [
        (2, RoundPhase::Countdown, 10.),
        (3, RoundPhase::Active, 10.),
        (4, RoundPhase::Finished, 60.),
    ] {
        assert_eq!(
            driver.reads(&payload(id)).unwrap(),
            (
                phase,
                PeriodClock {
                    ends_at_seconds: 100.,
                    duration_seconds
                }
            )
        );
    }
    assert!(driver.reads(&payload(5)).is_err());
    assert!(driver.reads(&[0x78, 0x9c]).is_err());
}

pub(super) fn dispatch() -> ScriptDispatch {
    let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let resources = wot_resources::ResourceBundle::open(std::path::Path::new(&path)).unwrap();
    ScriptDispatch::new(script::load(&resources).unwrap())
}

fn property(dispatch: &ScriptDispatch, name: &str, field: &str) -> u8 {
    let (_, entity) = dispatch.entity_from_name(name).unwrap();
    entity
        .properties
        .iter()
        .position(|p| p.name.as_ref() == field)
        .unwrap()
        .try_into()
        .unwrap()
}

fn method(dispatch: &ScriptDispatch, entity: &str, name: &str, args: Vec<Value>) -> Bundle {
    let (_, schema) = dispatch.entity_from_name(entity).unwrap();
    let methods = schema.client_methods.as_slice();
    let slot = methods
        .iter()
        .position(|m| m.name.as_ref() == name)
        .unwrap();
    let mut bundle = Bundle::new();
    if entity == "Avatar" {
        bundle
            .element_writer()
            .write_simple(client::SelectPlayerEntity {})
            .unwrap();
    } else {
        bundle
            .element_writer()
            .write_simple(client::SelectEntity { entity_id: 7 })
            .unwrap();
    }
    let call = MethodCall::Known {
        exposed_id: slot.try_into().unwrap(),
        name: name.into(),
        args,
    };
    bundle
        .element_writer()
        .write(client::EntityMethod { call }, methods)
        .unwrap();
    bundle
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn each_replica_tracks_its_own_received_entities_through_the_final_reset() {
    let dispatch = dispatch();
    let mut world = World::new(&dispatch, None).unwrap();
    world.previous = Some(State::default());
    world.seat.bot_id = 7;
    let mut driver = Actor::named("Driver").who_can(world);
    let other = Actor::named("Other team").who_can(World::new(&dispatch, None).unwrap());
    let mut bundle = Bundle::new();
    let mut writer = bundle.element_writer();
    writer
        .write_simple(client::SetGameTime { game_time: 255 })
        .unwrap();
    writer
        .write_simple(CreateArenaEntity {
            entity_id: 9,
            type_id: dispatch.entity_from_name("Vehicle").unwrap().0,
            position: Vec3::ZERO,
            direction: Vec3::ZERO,
            properties: vec![1, property(&dispatch, "Vehicle", "health"), 12, 0],
        })
        .unwrap();
    writer.write_simple(client::TickSync { tick: 0 }).unwrap();
    writer
        .write_simple(VehiclePosition {
            reference: 0,
            entity_id: 9,
            position: Vec3::X,
            direction: Vec3::Z,
        })
        .unwrap();
    let seen = driver
        .attempts_to_async(async |world| world.update(&bundle).await)
        .await
        .unwrap();
    let [Message::StateChanged(state), Message::Poses(poses)] = seen.as_slice() else {
        panic!("Expected vehicle then its first pose")
    };
    let contacts = &state.state.as_ref().unwrap().visible;
    assert_eq!((contacts[0].vehicle, contacts[0].health), (9, 12));
    assert_eq!(poses.tick, 256);
    assert_eq!(poses.visible[0].position, Some(Vec3::X));
    assert_eq!(poses.visible[0].yaw, 1.);
    assert!(other.asks(|world| world.state().visible.is_empty()));
    let mut leave = Bundle::new();
    leave
        .element_writer()
        .write_simple(LeaveArenaEntity { entity_id: 9 })
        .unwrap();
    driver
        .attempts_to_async(async |world| world.update(&leave).await)
        .await
        .unwrap();
    assert!(driver.asks(|world| world.poses().visible.is_empty()));

    let shooting = method(
        &dispatch,
        "Vehicle",
        "showShooting",
        vec![Value::UInt8(1), Value::Int8(0), Value::UInt8(2)],
    );
    let events = driver
        .attempts_to_async(async |world| world.update(&shooting).await)
        .await
        .unwrap();
    assert!(matches!(events.as_slice(), [Message::Fired]));
    let result = method(
        &dispatch,
        "Avatar",
        "onRoundFinished",
        vec![Value::Int8(1), Value::UInt8(1)],
    );
    driver
        .attempts_to_async(async |world| world.update(&result).await)
        .await
        .unwrap();
    assert_eq!(
        driver.asks(|world| world.state().phase),
        RoundPhase::Finished
    );
    assert_eq!(
        driver.asks(|world| world.state().result),
        Some(RoundResult {
            winner: 1,
            reason: 1
        })
    );
    assert!(!driver.asks(World::finished));
    let mut reset = Bundle::new();
    reset
        .element_writer()
        .write_simple(ResetEntities {
            keep_player_on_base: false,
        })
        .unwrap();
    let events = driver
        .attempts_to_async(async |world| world.update(&reset).await)
        .await
        .unwrap();
    assert!(matches!(events.as_slice(), [Message::BattleEnded]));
    assert!(driver.asks(World::finished));
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn scenery_updates_decode_native_ids_and_repeated_history_only_once() {
    let dispatch = dispatch();
    let mut driver = Actor::named("Driver").who_can(World::new(&dispatch, None).unwrap());
    let records = vec![
        2,
        property(&dispatch, "AreaDestructibles", "destroyedModules"),
        1,
        0,
        0x12,
        147,
        property(&dispatch, "AreaDestructibles", "fallenTrees"),
        1,
        1,
        0x23,
        189,
        234,
        130,
    ];
    let mut bundle = Bundle::new();
    let mut writer = bundle.element_writer();
    writer
        .write_simple(CreateArenaEntity {
            entity_id: 12,
            type_id: dispatch.entity_from_name("AreaDestructibles").unwrap().0,
            position: Vec3::new(-48., 0., 153.),
            direction: Vec3::ZERO,
            properties: records.clone(),
        })
        .unwrap();
    writer
        .write_simple(client::SelectEntity { entity_id: 12 })
        .unwrap();
    writer.write_simple(ArenaEntityProperties(records)).unwrap();
    driver
        .attempts_to_async(async |world| world.update(&bundle).await)
        .await
        .unwrap();
    assert_eq!(
        driver.asks(|world| world.new_fragments.as_slice()),
        &[
            DestroyedFragment {
                native: 0x7e80_0012,
                part: 73
            },
            DestroyedFragment {
                native: 0x7e80_0123,
                part: 3
            },
        ]
    );
}

mod native;
