use super::*;
use crate::{ChatChannel, MessengerBytes};
use glam::Vec3;
use wot_mercury::mercury::{
    app::{
        base::element::{BaseEntityMethod, id},
        dispatch::MethodCall,
        entity::ScriptType,
    },
    net::{bundle::NextElementReader, element::DebugElementVariable16},
    script::Value,
};
use wot_screenplay::Actor;

fn encode(dispatch: &ScriptDispatch, action: Action) -> Bundle {
    let mut bundle = Bundle::new();
    let encoding = Input {
        action,
        avatar: 19,
        seat: Seat {
            battle_id: 7,
            bot_id: 25,
        },
        tick: 125,
    }
    .encode(dispatch, &mut bundle, &Span::none())
    .unwrap();
    assert_eq!(encoding, Encoding::Ready);
    bundle
}

fn base_call(dispatch: &ScriptDispatch, bundle: &Bundle) -> (String, Vec<Value>) {
    let mut reader = bundle.element_reader();
    let methods = &dispatch.entity_from_name("Avatar").unwrap().1.base_methods;
    let frame = reader
        .read::<BaseEntityMethod, _>(methods.as_slice(), true)
        .unwrap();
    assert!(reader.next_element().is_none());
    let MethodCall::Known { name, args, .. } = frame.element.call else {
        panic!("unknown Avatar method")
    };
    (name.to_string(), args)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn avatar_base_messages_round_trip_native_text_coordinates_and_request_ids() {
    let schema = crate::application::bundle_dispatch();
    let driver =
        Actor::named("Driver").who_can(|action| base_call(&schema, &encode(&schema, action)));
    let mut startup = Bundle::new();
    ready(&schema, &mut startup).unwrap();
    assert_eq!(
        base_call(&schema, &startup),
        ("setClientReady".into(), vec![])
    );
    assert_eq!(driver.reads(Action::Leave), ("leaveArena".into(), vec![]));
    for (season, code) in [
        (ArenaSeason::Winter, 1),
        (ArenaSeason::Summer, 2),
        (ArenaSeason::Desert, 4),
    ] {
        assert_eq!(
            driver.reads(Action::ConfirmVehicleSeason {
                request: 222,
                vehicle_type_id: 0x21111,
                season,
            }),
            (
                "doCmdInt2".into(),
                vec![
                    Value::Int16(222),
                    Value::Int16(121),
                    Value::Int64(0x21111),
                    Value::Int64(code),
                ],
            )
        );
    }

    let message = |input, expected: i16, request: u16| {
        let (name, args) = driver.reads(input);
        assert_eq!(name, "messenger_onActionByClient_chat2");
        let [Value::Int16(action), Value::UInt16(correlation), fields] = args.as_slice() else {
            panic!("expected BW_CHAT2 payload")
        };
        assert_eq!((*action, *correlation), (expected, request));
        MessengerArgs::from_value(fields.clone()).unwrap()
    };
    for (channel, action, scope) in [
        (ChatChannel::Team, 22, 0),
        (ChatChannel::Global, 22, 1),
        (ChatChannel::TacticalUnit, 129, 0),
    ] {
        let text = message(Action::chat(channel, 65535, "À gauche !"), action, 65535);
        assert_eq!(text.strArg1.0, "À gauche !".as_bytes());
        assert_eq!(text.int32Arg1, scope);
        assert!(text.strArg2.0.is_empty());
    }
    let marker = message(Action::ping(7, Vec3::new(1.0, 0.0, -2.0)), 29, 7);
    assert_eq!(marker.strArg2.0, [0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 192]);
    let reply = message(
        Action::messenger(
            30,
            8,
            MessengerArgs {
                int32Arg1: 53,
                strArg1: MessengerBytes(b"GOING_THERE".to_vec()),
                ..Default::default()
            },
        ),
        30,
        8,
    );
    assert_eq!(reply.int32Arg1, 53);
    assert_eq!(reply.strArg1.0, b"GOING_THERE");
}

fn cell_calls(dispatch: &ScriptDispatch, action: Action) -> Vec<(u32, String, Vec<u8>)> {
    let bundle = encode(dispatch, action);
    read_cell_calls(dispatch, bundle.element_reader())
}

fn read_cell_calls(
    dispatch: &ScriptDispatch,
    mut reader: wot_mercury::mercury::net::bundle::BundleElementReader<'_>,
) -> Vec<(u32, String, Vec<u8>)> {
    let mut calls = Vec::new();
    while let Some(NextElementReader::Element(element)) = reader.next_element() {
        let wire_id = element.id();
        assert!(id::CELL_ENTITY_METHOD.contains(wire_id));
        let frame = element
            .read_simple::<DebugElementVariable16<0>>()
            .unwrap()
            .element;
        let (target, mut payload) = frame.data.split_first_chunk().unwrap();
        let target = u32::from_le_bytes(*target);
        let class = if target == 0 { "Avatar" } else { "Vehicle" };
        let methods = &dispatch.entity_from_name(class).unwrap().1.cell_methods;
        let slot = id::CELL_ENTITY_METHOD.to_exposed_id(
            methods.len().try_into().unwrap(),
            wire_id,
            || {
                let (&slot, data) = payload.split_first().unwrap();
                payload = data;
                slot
            },
        );
        let definition = &methods[usize::from(slot)];
        let mut bytes = payload;
        definition.read_args(&mut bytes).unwrap();
        assert!(bytes.is_empty());
        calls.push((target, definition.name.to_string(), payload.to_vec()));
    }
    calls
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn all_avatar_and_vehicle_cell_methods_preserve_targets_and_payloads() {
    let schema = crate::application::bundle_dispatch();
    let player = Actor::named("Driver").who_can(|action| cell_calls(&schema, action));
    let check = |action, target, method: &str, payload: &[u8]| {
        assert_eq!(
            player.reads(action),
            [(target, method.to_owned(), payload.to_vec())]
        );
    };
    check(
        Action::Drive(Drive {
            throttle: Throttle::Reverse,
            steering: Steering::Right,
            speed: DriveSpeed::Quarter,
            brake: false,
        }),
        0,
        "vehicle_moveWith",
        &[42],
    );
    check(
        Action::DriveFlags(crate::DriveFlags::new(0x7f).unwrap()),
        0,
        "vehicle_moveWith",
        &[0x7f],
    );
    check(Action::Fire, 0, "vehicle_shoot", &[]);
    check(Action::ServerMarker(true), 0, "setServerMarker", &[1]);
    for enabled in [false, true] {
        check(
            Action::KillCamSimulationData(enabled),
            0,
            "setSendKillCamSimulationData",
            &[u8::from(enabled)],
        );
    }
    check(
        Action::AutoAim {
            target: 512,
            magnetic: true,
        },
        0,
        "autoAim",
        &[0, 2, 0, 0, 1],
    );
    for (action, setting, value) in [
        (Action::SelectShell(258), 0, 258i32),
        (Action::QueueShell(259), 1, 259),
        (Action::set_autorotation(false), 2, 0),
        (Action::set_siege_mode(true), 3, 1),
        (Action::activate_consumable(511), 16, 511),
        (Action::Reload, 17, 0),
        (
            Action::ChangeSetting {
                setting: 18,
                value: 0,
            },
            18,
            0,
        ),
    ] {
        let mut bytes = vec![setting];
        bytes.extend(value.to_le_bytes());
        check(action, 0, "vehicle_changeSetting", &bytes);
    }
    let point = Vec3::new(1.0, 0.0, -2.0);
    let xyz = [0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 192];
    let angles = [0, 0, 128, 63, 0, 0, 0, 192];
    check(
        Action::AimRelative(point),
        0,
        "vehicle_trackRelativePointWithGun",
        &xyz,
    );
    check(
        Action::AimWorld(point),
        0,
        "vehicle_trackWorldPointWithGun",
        &xyz,
    );
    check(
        Action::AimAngles {
            yaw: 1.,
            pitch: -2.,
        },
        0,
        "vehicle_stopTrackingWithGun",
        &angles,
    );
    check(
        Action::AimVehicleRelative(point),
        25,
        "trackRelativePointWithGun",
        &xyz,
    );
    check(
        Action::AimVehicleAngles {
            yaw: 1.,
            pitch: -2.,
        },
        25,
        "stopTrackingWithGun",
        &angles,
    );
    check(
        Action::Spectate {
            vehicle: 513,
            fixed_viewpoint: false,
        },
        0,
        "switchViewPointOrBindToVehicle",
        &[0, 1, 2, 0, 0],
    );
    check(Action::BindVehicle(None), 0, "bindToVehicle", &[255; 4]);
    check(Action::MoveObserverCamera(point), 0, "moveTo", &xyz);
    check(
        Action::BindVehicle(Some(25)),
        0,
        "bindToVehicle",
        &[25, 0, 0, 0],
    );
    check(
        Action::ObserverFirstPerson {
            vehicle: 513,
            enabled: true,
        },
        0,
        "switchObserverFPV",
        &[1, 1, 2, 0, 0],
    );
    let sample = |time: f64, zoom, mode| {
        let mut bytes = time.to_le_bytes().to_vec();
        bytes.extend(xyz);
        bytes.extend([zoom, mode]);
        bytes
    };
    check(
        Action::RemoteCameraAt {
            time: 12.345,
            point,
            zoom: 5,
            mode: 3,
        },
        25,
        "setRemoteCamera",
        &sample(12.345, 5, 3),
    );
    check(
        Action::RemoteCamera {
            point,
            zoom: 8,
            mode: 0,
        },
        25,
        "setRemoteCamera",
        &sample(12.5, 8, 0),
    );
    assert_eq!(
        player.reads(Action::AimStrategic { point, zoom: 40 }),
        [
            (0, "vehicle_trackWorldPointWithGun".into(), xyz.to_vec()),
            (25, "setRemoteCamera".into(), sample(12.5, 40, 1))
        ]
    );
}

#[test]
fn command_groups_count_the_session_key_and_compound_actions() {
    assert!(Action::bundle(vec![], true).is_none());
    let full = Action::bundle(vec![Action::Fire; 255], true).unwrap();
    assert!(Action::bundle(vec![full], true).is_none());
    assert!(Action::bundle(vec![Action::Fire; 256], true).is_none());
    let mut aim = vec![
        Action::AimStrategic {
            point: Vec3::Z,
            zoom: 40
        };
        127
    ];
    aim.push(Action::Fire);
    assert!(Action::bundle(aim.clone(), false).is_some());
    aim.push(Action::Fire);
    assert!(Action::bundle(aim, false).is_none());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn mixed_bundles_keep_the_cell_marker_and_commands_in_order_and_limit_fragments() {
    use crate::EngineElement;
    let schema = crate::application::bundle_dispatch();
    let action = Action::bundle(
        vec![
            Action::Engine(EngineElement::SendToCell),
            Action::Fire,
            Action::ServerMarker(true),
            Action::Fire,
        ],
        false,
    )
    .unwrap();
    let bundle = encode(&schema, action);
    let mut reader = bundle.element_reader();
    let Some(NextElementReader::Element(marker)) = reader.next_element() else {
        panic!("missing marker")
    };
    marker
        .read_simple::<wot_mercury::mercury::app::base::element::SendToCell>()
        .unwrap();
    assert_eq!(
        read_cell_calls(&schema, reader),
        [
            (0, "vehicle_shoot".into(), vec![]),
            (0, "setServerMarker".into(), vec![1]),
            (0, "vehicle_shoot".into(), vec![]),
        ]
    );
    let large = Action::Engine(EngineElement::RequestEntityUpdate(vec![1; 65535]));
    let input = Input {
        action: Action::bundle(vec![large; 6], true).unwrap(),
        avatar: 19,
        seat: Seat {
            battle_id: 7,
            bot_id: 25,
        },
        tick: 125,
    };
    assert_eq!(
        input
            .encode(&schema, &mut Bundle::new(), &Span::none())
            .unwrap(),
        Encoding::Oversized
    );
}
