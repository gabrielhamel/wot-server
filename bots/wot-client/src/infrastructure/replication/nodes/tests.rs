use super::*;
use wot_mercury::{
    client_formats::WgWriteExt,
    mercury::script::{TyDict, TyDictProp, TySeq, TySystem},
};

#[test]
fn roster_patch_changes_only_the_named_field_and_rejects_bad_paths() {
    let mut tys = TySystem::default();
    let ty = tys.find("UINT32").unwrap();
    let row = tys.register(
        None,
        TyKind::Dict(TyDict {
            properties: vec![TyDictProp {
                name: "__generation".into(),
                ty,
                default: None,
            }],
            allow_none: false,
        }),
    );
    let ty = tys.register(
        None,
        TyKind::Array(TySeq {
            ty: row,
            size: None,
        }),
    );
    let row = Value::Dict(BTreeMap::from([("__generation".into(), Value::UInt32(3))]));
    let mut slot = Some(Value::Seq(vec![row.clone(), row.clone()]));
    let patch = [0b1111_0000, 7, 0, 0, 0];
    assert!(patch_field(&patch, 2, 0, &ty, &mut slot).is_err());
    assert!(patch_field(&patch[..4], 2, 1, &ty, &mut slot).is_err());
    assert_eq!(slot, Some(Value::Seq(vec![row.clone(), row.clone()])));
    let update = patch_field(&patch, 2, 1, &ty, &mut slot).unwrap();
    assert_eq!(update, (1, "__generation".into(), Value::UInt32(7)));
    let second = Value::Dict(BTreeMap::from([("__generation".into(), Value::UInt32(7))]));
    assert_eq!(slot, Some(Value::Seq(vec![row, second])));
}

#[test]
fn unlink_is_explicit_and_reset_discards_even_staged_data() {
    let mut replica = Replica::default();
    replica.roots.insert(2, 15);
    replica.stage(&[0, 2]).unwrap();
    assert!(replica.stage(&[0, 3]).is_err());
    assert_eq!(replica.roots.get(&2), Some(&15));
    assert_eq!(
        replica.unlink().unwrap(),
        NrlChange::Unlinked {
            node: 2,
            entity: 15
        }
    );
    replica.stage(&[0, 2]).unwrap();
    assert!(matches!(
        replica.unlink().unwrap(),
        NrlChange::Unknown { .. }
    ));
    replica.stage(&[0, 3]).unwrap();
    replica.reset();
    assert!(replica.unlink().is_err());
}

fn create(
    dispatch: &ScriptDispatch,
    name: &str,
    root: u16,
    node: u16,
    entity: Option<u32>,
    nullable: &str,
) -> NrlCreateNode {
    let (id, schema) = dispatch.entity_from_name(name).unwrap();
    let mut data = Vec::new();
    if let Some(entity) = entity {
        data.extend(root.to_be_bytes());
        data.extend([0, 1, 1]);
        data.extend(entity.to_le_bytes());
        data.push(0);
    }
    data.extend(node.to_be_bytes());
    data.extend(root.to_be_bytes());
    data.push(2);
    data.extend(dispatch.component_nrl_id(id).unwrap().to_le_bytes());
    data.push(0);
    let count = schema.properties.len() + schema.client_methods.len() + 1;
    data.extend(std::iter::repeat_n(1, count));
    data.push(0x82);
    let mut mask = vec![0; count.div_ceil(8)];
    for index in 0..count {
        if schema
            .properties
            .get(index)
            .is_none_or(|p| p.name.as_ref() == nullable)
        {
            mask[index / 8] |= 1 << (index % 8);
        }
    }
    data.extend(mask);
    let property = schema
        .properties
        .iter()
        .find(|p| p.name.as_ref() == nullable)
        .unwrap();
    Value::None.write(&mut data, &property.ty).unwrap();
    for index in 0..schema.client_methods.len() {
        data.write_packed_u24(index.try_into().unwrap()).unwrap();
    }
    NrlCreateNode(data)
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
async fn dynamic_huds_receive_methods_and_properties_only_while_attached() {
    let dispatch = crate::application::bundle_dispatch();
    let mut world = World::new(&dispatch, None).unwrap();
    world.seat.bot_id = 7;
    let mut first = Bundle::new();
    let mut writer = first.element_writer();
    writer
        .write_simple(create(
            &dispatch,
            "OwnVehicle",
            1024,
            1025,
            Some(7),
            "fixAngles",
        ))
        .unwrap();
    writer
        .write_simple(create(
            &dispatch,
            "GunMarkerComponent",
            1024,
            2048,
            None,
            "gunMarker",
        ))
        .unwrap();
    writer
        .write_simple(create(
            &dispatch,
            "OwnVehicle",
            3072,
            3073,
            Some(9),
            "fixAngles",
        ))
        .unwrap();
    writer
        .write_simple(create(&dispatch, "Fire", 4096, 4097, Some(10), "fireInfo"))
        .unwrap();
    let (_, own) = dispatch.entity_from_name("OwnVehicle").unwrap();
    let (index, angles) = own
        .properties
        .iter()
        .enumerate()
        .find(|(_, p)| p.name.as_ref() == "fixAngles")
        .unwrap();
    for (first_slot, yaw) in [(1026, 0.25), (3074, 0.75)] {
        let slot = first_slot + u16::try_from(index).unwrap();
        let mut data = slot.to_be_bytes().to_vec();
        let mut value = Vec::new();
        Value::Dict(BTreeMap::from([
            ("turretYaw".into(), Value::Float32(yaw)),
            ("gunPitch".into(), Value::Float32(0.0)),
        ]))
        .write(&mut value, &angles.ty)
        .unwrap();
        if angles.volatile {
            data.extend(value);
        } else {
            data.push(0);
            data.write_blob_variable(&value).unwrap();
        }
        writer.write_simple(NrlData(data)).unwrap();
        writer.write_simple(ApplyNrlUpdate {}).unwrap();
    }
    let slot = own
        .client_methods
        .iter()
        .position(|m| m.name.as_ref() == "onObservedByEnemy")
        .unwrap();
    let node = 3074 + u16::try_from(own.properties.len() + slot).unwrap();
    let mut call = node.to_be_bytes().to_vec();
    call.extend(1_i16.to_le_bytes());
    writer.write_simple(NrlData(call.clone())).unwrap();
    let first = world.receive(first).await.unwrap();
    assert_eq!(first.nrl.len(), 6);
    assert_eq!(world.own_node, Some(1025));
    assert_eq!(world.fixed.as_ref().unwrap().yaw, 0.25);
    assert!(
        matches!(&first.nrl[5].change, NrlChange::Property { entity:9, value, .. }
        if float(value, "turretYaw").unwrap() == 0.75)
    );
    assert!(
        matches!(&first.nrl[1].change, NrlChange::Created { entity:7, component, properties, .. }
        if component.as_ref() == "GunMarkerComponent" &&
           properties.iter().any(|(name, value)| name.as_ref() == "gunMarker" && value == &Some(Value::None)))
    );
    assert!(
        matches!(&first.nrl[2].change, NrlChange::Created { entity:9, methods, .. }
        if methods[slot].as_deref() == Some("onObservedByEnemy"))
    );
    assert!(
        matches!(&first.nrl[3].change, NrlChange::Created { entity:10, component, .. }
        if component.as_ref() == "Fire")
    );

    let mut next = Bundle::new();
    let mut writer = next.element_writer();
    writer.write_simple(ApplyNrlUpdate {}).unwrap();
    let (_, marker) = dispatch.entity_from_name("GunMarkerComponent").unwrap();
    let marker_slot = marker
        .properties
        .iter()
        .position(|p| p.name.as_ref() == "gunMarker")
        .unwrap();
    let marker_node = 2049 + u16::try_from(marker_slot).unwrap();
    let mut marker_value = marker_node.to_be_bytes().to_vec();
    Value::None
        .write(&mut marker_value, &marker.properties[marker_slot].ty)
        .unwrap();
    writer.write_simple(NrlData(marker_value)).unwrap();
    writer.write_simple(ApplyNrlUpdate {}).unwrap();
    writer.write_simple(NrlData(vec![16, 2, 0, 1, 0])).unwrap();
    writer.write_simple(ApplyNrlUpdate {}).unwrap();
    writer.write_simple(NrlData(vec![12, 0])).unwrap();
    writer.write_simple(ApplyNrlUnlink {}).unwrap();
    writer.write_simple(NrlData(call)).unwrap();
    writer.write_simple(ApplyNrlUpdate {}).unwrap();
    writer.write_simple(NrlData(vec![16, 1])).unwrap();
    writer.write_simple(ApplyNrlUnlink {}).unwrap();
    writer
        .write_simple(create(&dispatch, "Fire", 4096, 4097, None, "fireInfo"))
        .unwrap();
    let next = world.receive(next).await.unwrap();
    assert_eq!(
        next.nrl
            .iter()
            .map(|event| event.element_index)
            .collect::<Vec<_>>(),
        [0, 2, 4, 6, 8, 10, 11]
    );
    assert!(
        matches!(&next.nrl[0].change, NrlChange::Method {entity:9, name, args,..}
        if name.as_ref() == "onObservedByEnemy" && args == &[Value::Int16(1)])
    );
    assert!(
        matches!(&next.nrl[1].change, NrlChange::Property { entity:7,name,value:Value::None,.. } if name.as_ref() == "gunMarker")
    );
    assert!(
        matches!(&next.nrl[2].change, NrlChange::Property { entity:10,name,value:Value::None,.. } if name.as_ref() == "fireInfo")
    );
    assert_eq!(
        next.nrl[3].change,
        NrlChange::Unlinked {
            node: 3072,
            entity: 9
        }
    );
    assert!(matches!(next.nrl[4].change, NrlChange::Unknown { .. }));
    assert_eq!(
        next.nrl[5].change,
        NrlChange::Unlinked {
            node: 4097,
            entity: 10
        }
    );
    assert!(matches!(
        &next.nrl[6].change,
        NrlChange::Created { entity: 10, .. }
    ));
    assert_eq!(world.own_node, Some(1025));
}
