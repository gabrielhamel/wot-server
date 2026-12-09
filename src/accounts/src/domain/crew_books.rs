use super::{
    AccountSnapshot, CrewMember, CrewRoster, CrewVehicle, MAX_EFFICIENCY_XP, ProgressionError,
};

pub(crate) struct CrewBookTraining {
    pub item: i32,
    pub xp: u32,
    pub audience: CrewBookAudience,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrewBookAudience {
    Personal,
    Vehicle { nation: Option<u8> },
}

pub(crate) trait CrewBookVehicles {
    fn owned(
        &self,
        account: &AccountSnapshot,
        vehicle: i64,
    ) -> Result<CrewVehicle, ProgressionError>;
    fn specialization_class(
        &self,
        member: &CrewMember,
    ) -> Result<Option<&'static str>, ProgressionError>;
}

impl CrewBookTraining {
    #[tracing::instrument(name = "accounts.crew.use_book", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account.id, user.name = %account.display_name, input.item = self.item,
        input.count = count, input.inventory_id = vehicle, input.member = member,
        output.outcome = tracing::field::Empty, output.recipients.count = tracing::field::Empty,
    ), err)]
    pub(crate) fn apply(
        &self,
        account: &mut AccountSnapshot,
        crew: &mut CrewRoster,
        count: u32,
        vehicle: Option<i64>,
        member: Option<i64>,
        catalog: &impl CrewBookVehicles,
    ) -> Result<(), ProgressionError> {
        let span = tracing::Span::current();
        span.record("output.outcome", "rejected");
        let stock = account
            .progression
            .depot
            .get(&self.item)
            .copied()
            .unwrap_or_default();
        let remaining = stock
            .checked_sub(count)
            .filter(|_| (1..=100).contains(&count))
            .ok_or(ProgressionError::InsufficientDepotStock)?;
        let xp = self
            .xp
            .checked_mul(count)
            .ok_or(ProgressionError::InvalidRequest)?;
        let recipients = match self.audience {
            CrewBookAudience::Personal => {
                let id = member.ok_or(ProgressionError::InvalidRequest)?;
                let recipient = crew.active(id)?;
                if let Some(seat) = recipient.seat
                    && catalog.owned(account, seat.vehicle)?.perks_locked
                {
                    return Err(ProgressionError::InvalidRequest);
                }
                if recipient.training.xp_capacity() == 0 {
                    return Err(ProgressionError::InvalidRequest);
                }
                vec![id]
            }
            CrewBookAudience::Vehicle { nation } => {
                let id = vehicle.ok_or(ProgressionError::InvalidRequest)?;
                let vehicle = catalog.owned(account, id)?;
                if vehicle.perks_locked || nation.is_some_and(|nation| nation != vehicle.nation) {
                    return Err(ProgressionError::InvalidRequest);
                }
                vehicle.crew_book_recipients(id, crew, catalog)?
            }
        };
        let trained = recipients.len();
        for id in recipients {
            crew.active_mut(id)?.training.add_xp(xp);
        }
        if remaining == 0 {
            account.progression.depot.remove(&self.item);
        } else {
            account.progression.depot.insert(self.item, remaining);
        }
        span.record("output.recipients.count", trained);
        span.record("output.outcome", "trained");
        Ok(())
    }
}

impl CrewVehicle {
    pub(crate) fn perks_active_for(
        &self,
        member: &CrewMember,
        catalog: &impl CrewBookVehicles,
    ) -> Result<bool, ProgressionError> {
        Ok(member.specialization == self.specialization
            || self.no_transfer_penalty
            || (self.premium
                && self.class_tag.is_some()
                && self.class_tag == catalog.specialization_class(member)?))
    }

    fn crew_book_recipients(
        &self,
        inventory_id: i64,
        crew: &CrewRoster,
        catalog: &impl CrewBookVehicles,
    ) -> Result<Vec<i64>, ProgressionError> {
        let mut recipients = Vec::new();
        let mut can_gain_xp = false;
        for seat in crew.seats(inventory_id, self.roles.len()) {
            let id = seat.ok_or(ProgressionError::InvalidRequest)?;
            let member = crew.active(id)?;
            let trained = self.perks_active_for(member, catalog)?;
            if !trained || member.training.efficiency_xp < MAX_EFFICIENCY_XP {
                return Err(ProgressionError::InvalidRequest);
            }
            can_gain_xp |= member.training.xp_capacity() > 0;
            recipients.push(id);
        }
        if !can_gain_xp {
            return Err(ProgressionError::InvalidRequest);
        }
        Ok(recipients)
    }
}
