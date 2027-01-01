use super::{AccountSnapshot, ProgressionError, ProgressionState, unix_now};
use std::collections::BTreeMap;
use wot_shared_kernel::Device;

mod service;
pub(crate) use service::ServicePrices;
#[cfg(test)]
mod tests;

pub(crate) const DAILY_XP_FACTOR: u32 = 2;
const SECONDS_PER_DAY: u32 = 86_400;

#[derive(Clone, Debug)]
pub(crate) struct BattleEconomics {
    pub repair_per_hp: f32,
    pub module_repair_per_hp: BTreeMap<Device, f32>,
    pub crew_xp_factor: f32,
    pub premium_xp_percent: u32,
}

/// Account and loadout facts captured at admission, before the player can return early.
#[derive(Clone, Debug)]
pub struct BattleParticipation {
    pub(crate) account_id: i64,
    pub(crate) inventory_id: i64,
    pub(crate) vehicle_type_id: i64,
    pub(crate) economics: BattleEconomics,
    pub(crate) crew: Vec<Option<i64>>,
    pub(crate) accelerated_training: bool,
    pub(crate) premium_expires_at: u32,
    pub(crate) directive: Option<i32>,
    pub(crate) consumables: super::ConsumableLayout,
}

/// Server-computed contributions and eligible garage participation for one arena.
#[derive(Clone, Debug)]
pub struct BattleSettlement {
    pub arena_id: u64,
    pub started_at: u32,
    pub victory: bool,
    pub base_xp: u32,
    /// Courageous Resistance XP already included in the base award.
    pub achievement_xp: u32,
    pub base_credits: u32,
    pub health_lost: u32,
    pub module_hp_lost: Vec<(Device, u16)>,
    pub shells_fired: Vec<(i32, u16)>,
    pub consumables_used: Vec<i32>,
    pub participation: Option<BattleParticipation>,
}

/// Gross awards and actual service expenses, in native currency and XP units.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BattlePayout {
    pub base_xp: u32,
    pub base_credits: u32,
    pub premium: bool,
    pub first_victory: bool,
    pub premium_vehicle_xp_percent: u32,
    pub premium_vehicle_xp: u32,
    pub xp: u32,
    pub free_xp: u32,
    pub original_crew_xp: u32,
    pub crew_xp: u32,
    pub xp_by_tmen: Vec<(i64, u32)>,
    pub credits: u32,
    pub repair_cost: u32,
    pub ammo_cost: u32,
    pub consumables_cost: u32,
    pub directive_credits: u32,
    pub directive_bonds: u32,
}

fn percent(value: u32, rate: u32) -> u32 {
    u32::try_from((u64::from(value) * u64::from(rate) + 50) / 100).unwrap_or(u32::MAX)
}

impl BattlePayout {
    fn subtotal(&self, value: u32) -> u32 {
        if self.premium {
            percent(value, 150)
        } else {
            value
        }
    }

    pub fn subtotal_xp(&self) -> u32 {
        self.subtotal(self.base_xp)
    }

    pub fn subtotal_crew_xp(&self) -> u32 {
        self.subtotal(self.original_crew_xp)
    }

    pub fn original_free_xp(&self) -> u32 {
        let bonus = self.base_xp.saturating_sub(self.original_crew_xp);
        percent(self.original_crew_xp, 5) + percent(bonus, 5)
    }

    pub fn subtotal_free_xp(&self) -> u32 {
        self.subtotal(self.original_free_xp())
    }

    pub fn subtotal_credits(&self) -> u32 {
        self.subtotal(self.base_credits)
    }

    fn calculate(
        battle: &BattleSettlement,
        seat: &BattleParticipation,
        first_victory: bool,
    ) -> Self {
        let mut payout = Self {
            base_xp: battle.base_xp,
            original_crew_xp: battle.base_xp.saturating_sub(battle.achievement_xp),
            base_credits: battle.base_credits,
            premium: seat.premium_expires_at > battle.started_at,
            first_victory,
            premium_vehicle_xp_percent: seat.economics.premium_xp_percent,
            ..Default::default()
        };
        let daily_factor = if first_victory { DAILY_XP_FACTOR } else { 1 };
        let subtotal = payout.subtotal_xp();
        payout.premium_vehicle_xp = percent(subtotal, payout.premium_vehicle_xp_percent);
        payout.xp = subtotal
            .saturating_mul(daily_factor)
            .saturating_add(payout.premium_vehicle_xp);
        let crew = payout.subtotal_crew_xp();
        payout.crew_xp = crew
            .saturating_mul(daily_factor)
            .saturating_add(percent(crew, payout.premium_vehicle_xp_percent));
        payout.free_xp = payout.subtotal_free_xp().saturating_mul(daily_factor);
        payout.credits = payout.subtotal_credits();
        payout
    }
}

impl ProgressionState {
    fn record_victory(&mut self, started_at: u32, vehicle: i32) -> bool {
        let day = started_at / SECONDS_PER_DAY;
        let first = self.first_victories.entry(day).or_default().insert(vehicle);
        // Keep the preceding day for rounds which overlap midnight.
        if self.first_victories.len() > 2 {
            self.first_victories.pop_first();
        }
        first
    }

    pub(crate) fn multiplied_vehicles(&self) -> impl Iterator<Item = i32> + '_ {
        let today = unix_now() / u64::from(SECONDS_PER_DAY);
        self.first_victories
            .get(&(today as u32))
            .into_iter()
            .flatten()
            .copied()
    }
}

impl AccountSnapshot {
    #[tracing::instrument(name = "accounts.battle.apply", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = self.id, input.arena.id = battle.arena_id,
        input.vehicle_type = seat.vehicle_type_id, input.inventory_id = seat.inventory_id,
        input.victory = battle.victory, input.combat_xp = battle.base_xp,
        input.achievement_xp = battle.achievement_xp, input.credits = battle.base_credits,
        input.health_lost = battle.health_lost,
        input.damaged_modules.count = battle.module_hp_lost.len(), input.shell_types.count = battle.shells_fired.len(),
        input.consumables.count = battle.consumables_used.len(),
        output.first_victory = tracing::field::Empty, output.premium = tracing::field::Empty,
        output.combat_xp = tracing::field::Empty, output.free_xp = tracing::field::Empty,
        output.credits = tracing::field::Empty, output.expenses = tracing::field::Empty,
        output.bonds_spent = tracing::field::Empty,
    ), err)]
    pub(crate) fn apply_battle(
        &mut self,
        battle: &BattleSettlement,
        seat: &BattleParticipation,
        prices: ServicePrices<'_>,
    ) -> Result<BattlePayout, ProgressionError> {
        if seat.account_id != self.id {
            return Err(ProgressionError::InvalidRequest);
        }
        let vehicle =
            i32::try_from(seat.vehicle_type_id).map_err(|_| ProgressionError::InvalidRequest)?;
        let first_victory = battle.victory
            && battle.base_xp > 0
            && self.progression.record_victory(battle.started_at, vehicle);
        let mut payout = BattlePayout::calculate(battle, seat, first_victory);
        self.balances.credits = self
            .balances
            .credits
            .checked_add(i64::from(payout.credits))
            .ok_or(ProgressionError::InvalidRequest)?;
        self.balances.free_xp = self
            .balances
            .free_xp
            .checked_add(i64::from(payout.free_xp))
            .ok_or(ProgressionError::InvalidRequest)?;
        let present: Vec<_> = seat
            .crew
            .iter()
            .map(|member| member.filter(|id| self.crew.members.contains_key(id)))
            .collect();
        payout.xp_by_tmen = self.award_battle_experience(
            vehicle,
            &present,
            seat.accelerated_training,
            payout.xp,
            payout.crew_xp,
            seat.economics.crew_xp_factor,
        )?;
        let gross_balance = self.balances.credits;
        prices.service(self, battle, seat, &mut payout)?;
        let span = tracing::Span::current();
        span.record("output.first_victory", first_victory);
        span.record("output.premium", payout.premium);
        span.record("output.combat_xp", payout.xp);
        span.record("output.free_xp", payout.free_xp);
        span.record("output.credits", payout.credits);
        span.record(
            "output.expenses",
            gross_balance.saturating_sub(self.balances.credits),
        );
        span.record("output.bonds_spent", payout.directive_bonds);
        Ok(payout)
    }
}
