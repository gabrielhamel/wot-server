use super::*;

pub(super) fn status_value(
    component: &EntityDispatch,
    (status, end, seconds): (u8, f32, f32),
) -> Result<WireValue> {
    dict(
        property_type(component, "siegeStateStatus")?,
        [
            ("status", WireValue::UInt8(status)),
            ("endTime", WireValue::Float32(end)),
            ("timeLeft", WireValue::Float32(seconds)),
        ],
    )
}

impl ArenaWire {
    pub(in crate::infrastructure) fn siege_status(
        &self,
        delivery: &mut impl ArenaDelivery,
        driver: ParticipantId,
        entered: bool,
        status: (u8, f32, f32),
    ) -> Result<()> {
        let own = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        self.publish_vehicle_hud_properties(
            delivery,
            driver,
            own,
            Fields::from([("siegeStateStatus", status_value(own, status)?)]),
            entered,
        )
    }

    pub(in crate::infrastructure) fn siege_state(
        &self,
        delivery: &mut impl ArenaDelivery,
        recipient: ParticipantId,
        vehicle: u32,
        state: u8,
    ) -> Result<()> {
        delivery.send_arena_property(
            recipient,
            Some(vehicle),
            self.siege_state_element,
            FixedEntityProperty {
                element_id: self.siege_state_element,
                bytes: [state],
            },
        )?;
        Ok(())
    }
}
