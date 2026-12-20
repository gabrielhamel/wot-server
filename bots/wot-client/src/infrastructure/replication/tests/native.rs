use super::*;

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn every_battle_method_preserves_target_slot_arguments_and_packet_bytes() {
    let dispatch = crate::application::bundle_dispatch();
    let mut world = World::new(&dispatch, None).unwrap();
    world.avatar = 51;
    let mut driver = Actor::named("Driver").who_can(world);
    let avatar = [
        "onAutoAimVehicleLost",
        "onRoundFinished",
        "onVehicleHealthChanged",
        "enemySPGHit",
        "onSwitchViewpoint",
        "stopTracer",
        "showOwnVehicleHitDirection",
        "showTracer",
        "messenger_onActionByServer_chat2",
        "showShotResults",
        "onBattleEvents",
        "updateArena",
        "explodeProjectile",
    ];
    let vehicle = [
        "showShooting",
        "showAmmoBayEffect",
        "onHealthChanged",
        "showRammingEffect",
        "showDamageFromExplosion",
        "showDamageFromShot",
    ];
    for (entity, names, expected) in [
        ("Avatar", avatar.as_slice(), 51),
        ("Vehicle", vehicle.as_slice(), 7),
    ] {
        let methods = &dispatch.entity_from_name(entity).unwrap().1.client_methods;
        for &name in names {
            let slot = methods
                .iter()
                .position(|m| m.name.as_ref() == name)
                .unwrap();
            let args = methods[slot]
                .read_args(&mut std::io::repeat(0).take(8192))
                .unwrap();
            let wire = method(&dispatch, entity, name, args.clone());
            let bytes: Vec<_> = wire.iter().map(|p| p.slice().to_vec()).collect();
            let batch = driver
                .attempts_to_async(async |world| world.receive(wire).await)
                .await
                .unwrap();
            assert!(batch.packets().eq(bytes.iter().map(Vec::as_slice)));
            let [
                selection,
                NativeElement::EntityMethod {
                    entity_id,
                    call:
                        MethodCall::Known {
                            exposed_id,
                            name: actual,
                            args: decoded,
                        },
                },
            ] = batch.elements.as_slice()
            else {
                panic!("Missing {entity}.{name}")
            };
            assert!(matches!(
                (entity, selection),
                ("Avatar", NativeElement::SelectPlayerEntity)
                    | (
                        "Vehicle",
                        NativeElement::SelectEntity(client::SelectEntity { entity_id: 7 })
                    )
            ));
            assert_eq!(
                (
                    *entity_id,
                    usize::from(*exposed_id),
                    actual.as_ref(),
                    decoded
                ),
                (expected, slot, name, &args)
            );
        }
    }
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn repeated_updates_and_post_round_elements_keep_their_order_across_bundles() {
    let dispatch = crate::application::bundle_dispatch();
    let mut world = World::new(&dispatch, None).unwrap();
    world.avatar = 17;
    let mut driver = Actor::named("Spectator").who_can(world);
    let mut wire = method(
        &dispatch,
        "Avatar",
        "onRoundFinished",
        vec![Value::Int8(2), Value::UInt8(1)],
    );
    let hp = property(&dispatch, "Vehicle", "health");
    let mut writer = wire.element_writer();
    writer
        .write_simple(client::SetGameTime { game_time: 25 })
        .unwrap();
    writer
        .write_simple(EnterArenaEntity {
            entity_id: 9,
            alias: 3,
        })
        .unwrap();
    writer
        .write_simple(CreateArenaEntity {
            entity_id: 9,
            type_id: dispatch.entity_from_name("Vehicle").unwrap().0,
            position: Vec3::X,
            direction: Vec3::Z,
            properties: vec![1, hp, 27, 0],
        })
        .unwrap();
    writer
        .write_simple(client::SelectEntity { entity_id: 9 })
        .unwrap();
    let frame = driver
        .attempts_to_async(async |world| world.receive(wire).await)
        .await
        .unwrap();
    let [
        NativeElement::SelectPlayerEntity,
        NativeElement::EntityMethod {
            entity_id: 17,
            call: MethodCall::Known { args, .. },
        },
        NativeElement::SetGameTime(_),
        NativeElement::EnterArenaEntity(_),
        NativeElement::CreateArenaEntity { properties, .. },
        NativeElement::SelectEntity(_),
    ] = frame.elements.as_slice()
    else {
        panic!("Missing battle result or vehicle")
    };
    assert_eq!(args, &[Value::Int8(2), Value::UInt8(1)]);
    assert_eq!(
        properties,
        &[crate::NativeProperty {
            slot: u16::from(hp),
            name: "health".into(),
            value: Value::Int16(27)
        }]
    );
    let mut wire = Bundle::new();
    let mut writer = wire.element_writer();
    for _ in 0..2 {
        writer
            .write_simple(ArenaEntityProperties(vec![1, hp, 11, 0]))
            .unwrap();
    }
    writer
        .write_simple(AvatarPosition {
            reference: 1,
            position: Vec3::Y,
            direction: Vec3::X,
        })
        .unwrap();
    writer
        .write_simple(SetVehicle {
            passenger_id: 17,
            vehicle_id: 9,
        })
        .unwrap();
    writer
        .write_simple(ControlEntity {
            entity_id: 9,
            is_locally_controlled: false,
        })
        .unwrap();
    writer
        .write_simple(ResetEntities {
            keep_player_on_base: false,
        })
        .unwrap();
    let frame = driver
        .attempts_to_async(async |world| world.receive(wire).await)
        .await
        .unwrap();
    assert_eq!(frame.tick, 25);
    let [
        NativeElement::ArenaEntityProperties {
            entity_id: 9,
            properties: first,
        },
        NativeElement::ArenaEntityProperties {
            entity_id: 9,
            properties: second,
        },
        NativeElement::AvatarPosition(position),
        NativeElement::SetVehicle(binding),
        NativeElement::ControlEntity(control),
        NativeElement::ResetEntities(_),
    ] = frame.elements.as_slice()
    else {
        panic!("Lost a repeated property or post-round element")
    };
    assert_eq!(first, second);
    assert_eq!(first[0].value, Value::Int16(11));
    assert_eq!(position.position, Vec3::Y);
    assert_eq!((binding.passenger_id, binding.vehicle_id), (17, 9));
    assert!(!control.is_locally_controlled);
    assert!(matches!(
        frame.observations.as_slice(),
        [Message::BattleEnded]
    ));
}
