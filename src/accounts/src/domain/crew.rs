use super::{AccountSnapshot, CrewRecruitment, ProgressionError, VehicleCost};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

pub const MAX_CREW_MEMBERS: usize = 8192;
pub const MAX_BERTHS: i64 = 2048;
pub const BERTH_PACK_SIZE: i64 = 16;
pub const BERTH_PACK_GOLD: i64 = 300;
pub const FREE_XP_RATE: u32 = 5;
pub const MAX_EFFICIENCY_XP: u32 = 100_000;
pub const MAX_MAJOR_PERKS: usize = 6;
const MAX_BONUS_PERKS_PER_ROLE: usize = 3;
pub const CREW_RESTORE_LIMIT: usize = 100;
pub const CREW_RESTORE_DURATION: u64 = 2_764_800;
pub const CREW_FREE_RESTORE_DURATION: u64 = 172_800;
pub const CREW_RESTORE_CREDITS: i64 = 60_000;

pub(crate) struct CrewSkinPurchaseLimit {
    pub depot: u32,
    pub equipped: usize,
    pub limit: u32,
}

impl CrewSkinPurchaseLimit {
    pub fn check(&self, count: u32) -> Result<(), ProgressionError> {
        let owned = u64::from(self.depot) + u64::from(count) + self.equipped as u64;
        if owned > u64::from(self.limit) {
            return Err(ProgressionError::InvalidRequest);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrewRoster {
    pub members: BTreeMap<i64, CrewMember>,
    pub previous_crews: BTreeMap<i64, Vec<Option<i64>>>,
    pub auto_return: BTreeMap<i64, bool>,
    pub(super) accelerated_training: BTreeSet<i64>,
    next_id: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrewSeat {
    pub vehicle: i64,
    pub slot: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrewPassport {
    pub first_name: u16,
    pub last_name: u16,
    pub portrait: u16,
}

#[derive(Debug, Clone, Copy)]
pub struct PassportChoice {
    pub group: u16,
    pub id: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrewMember {
    pub nation: u8,
    pub specialization: u16,
    pub role: u8,
    pub passport: CrewPassport,
    #[serde(deserialize_with = "Option::deserialize")]
    pub seat: Option<CrewSeat>,
    pub training: CrewTraining,
    #[serde(deserialize_with = "Option::deserialize")]
    pub dismissed_at: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub role_change_target: Option<u16>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub skin: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub special_recruit: Option<u16>,
    pub female: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrewTraining {
    pub efficiency_xp: u32,
    pub unspent_xp: u32,
    pub perks: Vec<u8>,
    pub bonus_perks: Vec<u8>,
    pub last_perk_level: u8,
}

impl Default for CrewTraining {
    fn default() -> Self {
        Self {
            efficiency_xp: MAX_EFFICIENCY_XP,
            unspent_xp: 0,
            perks: Vec::new(),
            bonus_perks: Vec::new(),
            last_perk_level: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CrewVehicle {
    pub inventory_id: Option<i64>,
    pub nation: u8,
    pub specialization: u16,
    pub roles: Vec<Vec<u8>>,
    pub crew_locked: bool,
    pub perks_locked: bool,
    pub premium: bool,
    pub no_transfer_penalty: bool,
    pub class_tag: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub enum CrewCommand {
    Hire {
        vehicle: i32,
        role: u8,
        course: CrewRecruitment,
    },
    HireAndSeat {
        vehicle: i64,
        slot: usize,
        course: CrewRecruitment,
    },
    Assign {
        vehicle: i64,
        slot: Option<usize>,
        member: Option<i64>,
    },
    Return(i64),
    AutoReturn {
        vehicle: i64,
        enabled: bool,
    },
    AcceleratedTraining {
        vehicle: i64,
        enabled: bool,
    },
    Dismiss(i64),
    Restore(i64),
    BuyBerths(u32),
    ConvertUndertrained,
    Train {
        member: i64,
        free_xp: u32,
    },
    Learn {
        member: i64,
        bonus: bool,
        perks: Vec<u8>,
    },
    Reset {
        member: i64,
        course: u8,
    },
    Retrain {
        member: i64,
        vehicle: i32,
        course: CrewRecruitment,
    },
    ChangeRole {
        member: i64,
        vehicle: i32,
        role: u8,
    },
    EquipSkin {
        member: i64,
        skin: Option<u16>,
    },
    ChangePassport {
        member: i64,
        first_name: Option<PassportChoice>,
        last_name: Option<PassportChoice>,
        portrait: Option<PassportChoice>,
    },
    UseBook {
        book: i32,
        count: u32,
        vehicle: Option<i64>,
        member: Option<i64>,
    },
}

impl CrewMember {
    fn validate_specialization(
        &self,
        vehicle: &CrewVehicle,
        role: u8,
    ) -> Result<(), ProgressionError> {
        if self.nation != vehicle.nation
            || vehicle.crew_locked
            || !vehicle
                .roles
                .iter()
                .any(|roles| roles.first() == Some(&role))
        {
            return Err(ProgressionError::InvalidRequest);
        }
        Ok(())
    }
}

impl CrewRoster {
    #[tracing::instrument(name = "accounts.crew.change_role", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.member = member_id, input.role = role,
        input.specialization = target.specialization, output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn change_role(
        &mut self,
        member_id: i64,
        role: u8,
        target: &CrewVehicle,
        seated_vehicle: Option<&CrewVehicle>,
        recruit_roles: &[u8],
    ) -> Result<(), ProgressionError> {
        let span = tracing::Span::current();
        span.record("output.outcome", "rejected");
        let member = self.active_mut(member_id)?;
        if seated_vehicle.is_some_and(|vehicle| vehicle.crew_locked)
            || (!recruit_roles.is_empty() && !recruit_roles.contains(&role))
        {
            return Err(ProgressionError::InvalidRequest);
        }
        member.validate_specialization(target, role)?;
        if member.role == role {
            span.record("output.outcome", "unchanged");
            return Ok(());
        }
        member.training.change_role(role);
        member.role = role;
        member.seat = None;
        member.role_change_target = Some(target.specialization);
        span.record("output.outcome", "changed");
        Ok(())
    }

    #[tracing::instrument(name = "accounts.crew.retrain", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account.id, user.name = %account.display_name,
        input.member = member_id, input.specialization = target.specialization, input.course = ?course,
        output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn retrain(
        &mut self,
        account: &mut AccountSnapshot,
        member_id: i64,
        seated_vehicle: Option<&CrewVehicle>,
        target: &CrewVehicle,
        course: CrewRecruitment,
    ) -> Result<(), ProgressionError> {
        let span = tracing::Span::current();
        span.record("output.outcome", "rejected");
        let member = self.active_mut(member_id)?;
        if seated_vehicle.is_some_and(|vehicle| vehicle.crew_locked) {
            return Err(ProgressionError::InvalidRequest);
        }
        member.validate_specialization(target, member.role)?;
        let role_changed = member.role_change_target == Some(target.specialization);
        let full_perks = member.training.full_perks();
        let efficiency = match (full_perks, role_changed, course) {
            (_, true, CrewRecruitment::Free) => return Err(ProgressionError::InvalidRequest),
            (0, _, _) => MAX_EFFICIENCY_XP,
            (_, true, CrewRecruitment::Credits) => 40_000,
            _ => course.retraining_efficiency(),
        };
        if !role_changed
            && member.specialization == target.specialization
            && member.training.efficiency_xp >= efficiency
        {
            span.record("output.outcome", "unchanged");
            return Ok(());
        }
        let paid_perks = full_perks.min(2) as i64;
        let price = course.cost();
        VehicleCost {
            credits: price.credits * paid_perks / 2,
            gold: price.gold * paid_perks / 2,
        }
        .charge(account)?;
        member.specialization = target.specialization;
        member.training.efficiency_xp = efficiency;
        member.role_change_target = None;
        span.record("output.outcome", "retrained");
        Ok(())
    }

    pub fn accelerated_training_enabled(&self, vehicle: i64) -> bool {
        self.accelerated_training.contains(&vehicle)
    }

    #[tracing::instrument(name = "accounts.crew.set_accelerated_training", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.inventory_id = vehicle,
        input.accelerated_training = enabled, input.vehicle.elite = elite,
        output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn set_accelerated_training(
        &mut self,
        vehicle: i64,
        enabled: bool,
        elite: bool,
    ) -> Result<(), ProgressionError> {
        let span = tracing::Span::current();
        if enabled && !elite {
            span.record("output.outcome", "not_elite");
            return Err(ProgressionError::InvalidRequest);
        }
        let changed = if enabled {
            self.accelerated_training.insert(vehicle)
        } else {
            self.accelerated_training.remove(&vehicle)
        };
        span.record(
            "output.outcome",
            if changed { "changed" } else { "unchanged" },
        );
        Ok(())
    }

    pub(crate) fn return_crew_skin(
        &mut self,
        snapshot: &mut AccountSnapshot,
        member: i64,
        depot_item: impl FnOnce(u16) -> i32,
    ) -> Result<(), ProgressionError> {
        if let Some(skin) = self.active_mut(member)?.skin.take() {
            let stock = snapshot
                .progression
                .depot
                .entry(depot_item(skin))
                .or_default();
            *stock = stock
                .checked_add(1)
                .ok_or(ProgressionError::InvalidRequest)?;
        }
        Ok(())
    }

    #[tracing::instrument(name = "accounts.crew.insert", skip_all, fields(ddd.bounded_context.name = "accounts", input.roster.count = self.members.len()), err)]
    pub fn insert(&mut self, member: CrewMember) -> Result<i64, ProgressionError> {
        if self.members.len() >= MAX_CREW_MEMBERS {
            return Err(ProgressionError::InvalidRequest);
        }
        self.next_id = self
            .next_id
            .checked_add(1)
            .filter(|&id| id <= i64::from(i32::MAX))
            .ok_or(ProgressionError::InvalidRequest)?;
        self.members.insert(self.next_id, member);
        Ok(self.next_id)
    }

    pub fn next_passport_index(&self) -> usize {
        usize::try_from(self.next_id).unwrap_or_default()
    }

    pub fn seats(&self, vehicle: i64, slots: usize) -> Vec<Option<i64>> {
        let mut crew = vec![None; slots];
        for (&id, member) in &self.members {
            if let Some(seat) = member.seat
                && seat.vehicle == vehicle
                && let Some(slot) = crew.get_mut(seat.slot)
            {
                *slot = Some(id);
            }
        }
        crew
    }

    #[tracing::instrument(name = "accounts.crew.validate_berths", skip_all, fields(ddd.bounded_context.name = "accounts", input.berths = berths), err)]
    pub fn validate_berths(&self, berths: i64) -> Result<(), ProgressionError> {
        let in_barracks = self
            .members
            .values()
            .filter(|member| member.seat.is_none() && member.dismissed_at.is_none())
            .count();
        if i64::try_from(in_barracks).map_or(true, |count| count > berths) {
            return Err(ProgressionError::NoFreeBerth);
        }
        Ok(())
    }

    #[tracing::instrument(name = "accounts.crew.dismiss", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id, input.at = at), err)]
    pub fn dismiss(&mut self, id: i64, at: u64) -> Result<(), ProgressionError> {
        self.active(id)?;
        self.members.retain(|_, member| {
            member
                .dismissed_at
                .is_none_or(|dismissed| at.saturating_sub(dismissed) < CREW_RESTORE_DURATION)
        });
        let dismissed = self
            .members
            .iter()
            .filter_map(|(&id, member)| member.dismissed_at.map(|at| (at, id)));
        if dismissed.clone().count() >= CREW_RESTORE_LIMIT
            && let Some((_, oldest)) = dismissed.min()
        {
            self.members.remove(&oldest);
        }
        let member = self.active_mut(id)?;
        member.seat = None;
        member.dismissed_at = Some(at);
        Ok(())
    }

    #[tracing::instrument(name = "accounts.crew.restore", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id, input.at = at), err)]
    pub fn restore(
        &mut self,
        id: i64,
        at: u64,
        snapshot: &mut AccountSnapshot,
    ) -> Result<(), ProgressionError> {
        let member = self
            .members
            .get_mut(&id)
            .ok_or(ProgressionError::CrewMemberNotFound)?;
        let age = at.saturating_sub(
            member
                .dismissed_at
                .ok_or(ProgressionError::CrewMemberNotFound)?,
        );
        if age >= CREW_RESTORE_DURATION {
            return Err(ProgressionError::CrewMemberNotFound);
        }
        if age >= CREW_FREE_RESTORE_DURATION {
            VehicleCost {
                credits: CREW_RESTORE_CREDITS,
                gold: 0,
            }
            .charge(snapshot)?;
        }
        member.dismissed_at = None;
        Ok(())
    }

    pub fn remaining_member_capacity(&self) -> i64 {
        MAX_CREW_MEMBERS.saturating_sub(self.members.len()) as i64
    }

    pub fn active(&self, id: i64) -> Result<&CrewMember, ProgressionError> {
        self.members
            .get(&id)
            .filter(|member| member.dismissed_at.is_none())
            .ok_or(ProgressionError::CrewMemberNotFound)
    }

    pub fn active_mut(&mut self, id: i64) -> Result<&mut CrewMember, ProgressionError> {
        self.members
            .get_mut(&id)
            .filter(|member| member.dismissed_at.is_none())
            .ok_or(ProgressionError::CrewMemberNotFound)
    }

    #[tracing::instrument(name = "accounts.crew.return_previous", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.inventory_id = vehicle_id,
        output.recipients.count = tracing::field::Empty, output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn return_previous(
        &mut self,
        vehicle_id: i64,
        owned_vehicle: impl Fn(i64) -> Result<CrewVehicle, ProgressionError>,
    ) -> Result<bool, ProgressionError> {
        let span = tracing::Span::current();
        span.record("output.outcome", "rejected");
        let target = owned_vehicle(vehicle_id)?;
        let previous = self
            .previous_crews
            .get(&vehicle_id)
            .ok_or(ProgressionError::CrewReturnUnavailable)?;
        let mut returning = Vec::new();
        for (slot, (member, roles)) in previous.iter().zip(&target.roles).enumerate() {
            let Some(member) = *member else { continue };
            let Ok(candidate) = self.active(member) else {
                continue;
            };
            if roles.first() != Some(&candidate.role) {
                continue;
            }
            if let Some(seat) = candidate.seat
                && !owned_vehicle(seat.vehicle).is_ok_and(|vehicle| !vehicle.crew_locked)
            {
                continue;
            }
            if candidate.nation != target.nation {
                return Err(ProgressionError::InvalidRequest);
            }
            returning.push((slot, member));
        }
        if returning.is_empty() {
            return Err(ProgressionError::CrewReturnUnavailable);
        }
        let count = returning.len();
        let before = self.seats(vehicle_id, target.roles.len());
        for (slot, member) in returning {
            self.assign(&target, Some(slot), Some(member))?;
        }
        let changed = self.seats(vehicle_id, target.roles.len()) != before;
        span.record("output.recipients.count", count);
        span.record(
            "output.outcome",
            if changed { "returned" } else { "unchanged" },
        );
        Ok(changed)
    }

    #[tracing::instrument(name = "accounts.crew.assign", skip_all, fields(ddd.bounded_context.name = "accounts", input.slot = slot, input.member = member), err)]
    pub fn assign(
        &mut self,
        vehicle: &CrewVehicle,
        slot: Option<usize>,
        member: Option<i64>,
    ) -> Result<(), ProgressionError> {
        let id = vehicle
            .inventory_id
            .ok_or(ProgressionError::VehicleNotFound)?;
        if vehicle.crew_locked {
            return Err(ProgressionError::InvalidRequest);
        }
        let Some(slot) = slot else {
            if member.is_some() {
                return Err(ProgressionError::InvalidRequest);
            }
            for member in self.members.values_mut() {
                if member.seat.is_some_and(|seat| seat.vehicle == id) {
                    member.seat = None;
                }
            }
            return Ok(());
        };
        let role = vehicle
            .roles
            .get(slot)
            .and_then(|roles| roles.first())
            .ok_or(ProgressionError::InvalidRequest)?;
        if let Some(member) = member {
            let candidate = self.active(member)?;
            if candidate.nation != vehicle.nation || candidate.role != *role {
                return Err(ProgressionError::InvalidRequest);
            }
        }
        let seat = CrewSeat { vehicle: id, slot };
        for tankman in self.members.values_mut() {
            if tankman.seat == Some(seat) {
                tankman.seat = None;
            }
        }
        if let Some(member) = member {
            self.active_mut(member)?.seat = Some(seat);
            let previous = self
                .previous_crews
                .entry(id)
                .or_insert_with(|| vec![None; vehicle.roles.len()]);
            *previous
                .get_mut(slot)
                .ok_or(ProgressionError::InvalidRequest)? = Some(member);
        }
        Ok(())
    }
}

impl CrewRecruitment {
    pub(crate) fn cost(self) -> VehicleCost {
        match self {
            Self::Free => VehicleCost::default(),
            Self::Credits => VehicleCost {
                credits: 20_000,
                gold: 0,
            },
            Self::Gold => VehicleCost {
                credits: 0,
                gold: 200,
            },
        }
    }

    pub(crate) fn retraining_efficiency(self) -> u32 {
        match self {
            Self::Free => 30_000,
            Self::Credits => 60_000,
            Self::Gold => MAX_EFFICIENCY_XP,
        }
    }
}

impl AccountSnapshot {
    /// Applies an award using the crew in seat order and the training flag captured for the battle.
    #[tracing::instrument(name = "accounts.crew.award_battle_experience", skip_all, fields(ddd.bounded_context.name = "accounts", input.vehicle_type = vehicle_type, input.accelerated_training = accelerated_training, input.combat_xp = combat_xp, input.crew_xp = crew_xp, input.crew_xp_factor = crew_xp_factor), err)]
    pub(super) fn award_battle_experience(
        &mut self,
        vehicle_type: i32,
        battle_crew: &[Option<i64>],
        accelerated_training: bool,
        combat_xp: u32,
        crew_xp: u32,
        crew_xp_factor: f32,
    ) -> Result<Vec<(i64, u32)>, ProgressionError> {
        let roster = &mut self.crew;
        let mut seen = BTreeSet::new();
        for id in battle_crew.iter().flatten().copied() {
            if !seen.insert(id) || !roster.members.contains_key(&id) {
                return Err(ProgressionError::InvalidRequest);
            }
        }
        let bonus_recipient = if accelerated_training {
            battle_crew
                .iter()
                .flatten()
                .copied()
                .filter_map(|id| {
                    let training = &roster.members.get(&id)?.training;
                    (training.xp_capacity() > 0).then_some((
                        std::cmp::Reverse(MAX_EFFICIENCY_XP.saturating_sub(training.efficiency_xp)),
                        training.skill_xp(),
                        id,
                    ))
                })
                .min_by_key(|&(efficiency, skill, _)| (efficiency, skill))
                .map(|(_, _, id)| id)
        } else {
            None
        };
        if bonus_recipient.is_none() && combat_xp > 0 {
            let xp = self
                .progression
                .vehicle_xp
                .get(&vehicle_type)
                .copied()
                .unwrap_or_default()
                .checked_add(i64::from(combat_xp))
                .ok_or(ProgressionError::InvalidRequest)?;
            self.progression.vehicle_xp.insert(vehicle_type, xp);
        }
        let mut awards = Vec::new();
        for id in seen {
            if let Some(member) = roster.members.get_mut(&id) {
                let bonus = if bonus_recipient == Some(id) {
                    combat_xp
                } else {
                    0
                };
                let scaled = f64::from(crew_xp.saturating_add(bonus)) * f64::from(crew_xp_factor);
                let awarded = (scaled as u32).min(member.training.xp_capacity());
                member.training.add_xp(awarded);
                awards.push((id, awarded));
            }
        }
        Ok(awards)
    }

    #[tracing::instrument(name = "accounts.crew.buy_berths", skip_all, fields(ddd.bounded_context.name = "accounts", input.packs = packs), err)]
    pub fn buy_berths(&mut self, packs: u32) -> Result<(), ProgressionError> {
        let count = i64::from(packs) * BERTH_PACK_SIZE;
        let new_total = self
            .balances
            .berths
            .checked_add(count)
            .filter(|&total| count > 0 && total <= MAX_BERTHS)
            .ok_or(ProgressionError::InvalidRequest)?;
        let paid_packs = i64::from(packs) - i64::from(self.balances.berths < BERTH_PACK_SIZE);
        VehicleCost {
            gold: paid_packs * BERTH_PACK_GOLD,
            credits: 0,
        }
        .charge(self)?;
        self.balances.berths = new_total;
        Ok(())
    }

    #[tracing::instrument(name = "accounts.crew.spend_crew_free_xp", skip_all, fields(ddd.bounded_context.name = "accounts", input.requested = requested), err)]
    pub fn spend_crew_free_xp(&mut self, requested: u32) -> Result<u32, ProgressionError> {
        if requested == 0 || i64::from(requested) > self.balances.free_xp {
            return Err(ProgressionError::NotEnoughMoney);
        }
        let xp = requested
            .checked_mul(FREE_XP_RATE)
            .ok_or(ProgressionError::InvalidRequest)?;
        self.balances.free_xp -= i64::from(requested);
        Ok(xp)
    }
}

pub fn perk_role(perk: u8) -> Option<Option<u8>> {
    Some(match perk {
        6 | 8 | 9 => None,
        16 | 17 | 21..=26 => Some(1),
        7 | 54 | 57..=62 => Some(2),
        28..=31 | 33..=36 => Some(3),
        38..=45 => Some(4),
        46..=52 | 63 => Some(5),
        _ => return None,
    })
}

#[tracing::instrument(name = "accounts.crew.reset_perk_terms", skip_all, fields(ddd.bounded_context.name = "accounts", input.course = course), err)]
pub fn reset_perk_terms(course: u8) -> Result<(VehicleCost, u32), ProgressionError> {
    match course {
        0 => Ok((VehicleCost::default(), 80)),
        1 => Ok((CrewRecruitment::Credits.cost(), 90)),
        2 => Ok((CrewRecruitment::Gold.cost(), 100)),
        4 => Ok((
            VehicleCost {
                credits: 100_000,
                gold: 0,
            },
            100,
        )),
        _ => Err(ProgressionError::InvalidRequest),
    }
}

impl CrewTraining {
    fn level_cost(level: u8, perk_number: usize) -> u32 {
        static COSTS: LazyLock<Vec<u32>> = LazyLock::new(|| {
            std::iter::once(0)
                .chain((0..100).scan(0, |total, index| {
                    *total += (50.0 * 100_f64.powf(f64::from(index) / 100.0)).round() as u32;
                    Some(*total)
                }))
                .collect()
        });
        COSTS[usize::from(level.min(100))] << perk_number.min(MAX_MAJOR_PERKS)
    }

    fn max_skill_xp() -> u32 {
        Self::level_cost(100, 1) * 63
    }

    pub fn skill_xp(&self) -> u32 {
        self.allocated_xp().saturating_add(self.unspent_xp)
    }

    pub fn full_perks(&self) -> usize {
        let xp = self.skill_xp();
        (1..=MAX_MAJOR_PERKS)
            .take_while(|&count| xp >= Self::level_cost(100, 1) * ((1 << count) - 1))
            .count()
    }

    pub fn xp_capacity(&self) -> u32 {
        MAX_EFFICIENCY_XP.saturating_sub(self.efficiency_xp)
            + Self::max_skill_xp().saturating_sub(self.skill_xp())
    }

    fn level_up(&mut self) {
        let count = self.perks.len();
        if count == 0 {
            return;
        }
        for level in self.last_perk_level..100 {
            let cost = Self::level_cost(level + 1, count) - Self::level_cost(level, count);
            if cost > self.unspent_xp {
                break;
            }
            self.unspent_xp -= cost;
            self.last_perk_level = level + 1;
        }
    }

    pub fn add_xp(&mut self, xp: u32) {
        let xp = xp.min(self.xp_capacity());
        let efficiency = xp.min(MAX_EFFICIENCY_XP.saturating_sub(self.efficiency_xp));
        self.efficiency_xp += efficiency;
        self.unspent_xp += xp - efficiency;
        self.level_up();
    }

    #[tracing::instrument(name = "accounts.crew.learn", skip_all, fields(ddd.bounded_context.name = "accounts", input.role = role, input.bonus = bonus), err)]
    pub fn learn(
        &mut self,
        role: u8,
        secondary_roles: &[u8],
        bonus: bool,
        perks: &[u8],
    ) -> Result<(), ProgressionError> {
        if perks.is_empty() || perks.len() > MAX_MAJOR_PERKS {
            return Err(ProgressionError::InvalidRequest);
        }
        for &perk in perks {
            let skill_role = perk_role(perk).ok_or(ProgressionError::InvalidRequest)?;
            if bonus {
                let skill_role = skill_role
                    .filter(|&skill_role| secondary_roles.contains(&skill_role))
                    .ok_or(ProgressionError::InvalidRequest)?;
                let available = (self.full_perks() / 2 + 1).min(MAX_BONUS_PERKS_PER_ROLE);
                let selected = self
                    .bonus_perks
                    .iter()
                    .filter(|&&p| perk_role(p) == Some(Some(skill_role)))
                    .count();
                if selected >= available || self.bonus_perks.contains(&perk) {
                    return Err(ProgressionError::InvalidRequest);
                }
                self.bonus_perks.push(perk);
            } else {
                if skill_role.is_some_and(|skill_role| skill_role != role)
                    || self.perks.contains(&perk)
                    || self.perks.len() >= MAX_MAJOR_PERKS
                    || (!self.perks.is_empty() && self.last_perk_level != 100)
                    || self.efficiency_xp != MAX_EFFICIENCY_XP
                {
                    return Err(ProgressionError::InvalidRequest);
                }
                self.perks.push(perk);
                self.last_perk_level = 0;
                self.level_up();
            }
        }
        Ok(())
    }

    fn allocated_xp(&self) -> u32 {
        let count = self.perks.len();
        (1..count)
            .map(|index| Self::level_cost(100, index))
            .sum::<u32>()
            + Self::level_cost(self.last_perk_level, count)
    }

    pub(crate) fn can_use_perk_directive(&self, perk: u8, primary: u8, roles: &[u8]) -> bool {
        match perk_role(perk) {
            Some(Some(role)) if !roles.contains(&role) => false,
            Some(Some(role)) if role != primary => {
                self.bonus_perks.contains(&perk)
                    || self
                        .bonus_perks
                        .iter()
                        .filter(|&&other| perk_role(other) == Some(Some(role)))
                        .count()
                        < MAX_BONUS_PERKS_PER_ROLE
            }
            Some(_) => self.perks.contains(&perk) || self.perks.len() < MAX_MAJOR_PERKS,
            None => false,
        }
    }

    fn change_role(&mut self, role: u8) {
        let xp = self.skill_xp();
        let last_stays = self
            .perks
            .last()
            .and_then(|&perk| perk_role(perk))
            .is_some_and(|perk_role| perk_role.is_none_or(|perk_role| perk_role == role));
        self.perks.retain(|&perk| {
            perk_role(perk)
                .is_some_and(|perk_role| perk_role.is_none_or(|perk_role| perk_role == role))
        });
        self.bonus_perks.clear();
        if self.perks.is_empty() {
            self.last_perk_level = 0;
        } else if !last_stays {
            self.last_perk_level = 100;
        }
        self.unspent_xp = xp.saturating_sub(self.allocated_xp());
        self.level_up();
    }

    #[tracing::instrument(name = "accounts.crew.reset", skip_all, fields(ddd.bounded_context.name = "accounts", input.reuse_percent = reuse_percent), err)]
    pub fn reset(&mut self, reuse_percent: u32) -> Result<(), ProgressionError> {
        if self.perks.is_empty() && self.bonus_perks.is_empty() {
            return Err(ProgressionError::InvalidRequest);
        }
        let refund = self.allocated_xp() * reuse_percent.min(100) / 100;
        self.unspent_xp += refund;
        self.perks.clear();
        self.bonus_perks.clear();
        self.last_perk_level = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn crew_player() -> Actor<CrewRoster> {
        Actor::named("Player").who_can(battle_account().crew)
    }

    fn with_member(id: i64, change: impl FnOnce(&mut CrewMember)) -> impl FnOnce(&mut CrewRoster) {
        move |roster| change(roster.active_mut(id).unwrap())
    }

    fn active_member(id: i64) -> impl FnOnce(&CrewRoster) -> &CrewMember {
        move |roster| roster.active(id).unwrap()
    }

    fn seat_member(id: i64, vehicle: i64, slot: usize) -> impl FnOnce(&mut CrewRoster) {
        with_member(id, move |member| {
            member.seat = Some(CrewSeat { vehicle, slot })
        })
    }

    fn remember_crew(vehicle: i64, members: &[i64]) -> impl FnOnce(&mut CrewRoster) {
        move |roster| {
            let seats = members.iter().copied().map(Some).collect();
            roster.previous_crews.insert(vehicle, seats);
        }
    }

    fn recall_crew(
        vehicle: i64,
        lookup: impl Fn(i64) -> Result<CrewVehicle, ProgressionError>,
    ) -> impl FnOnce(&mut CrewRoster) -> Result<bool, ProgressionError> {
        move |roster| roster.return_previous(vehicle, lookup)
    }

    fn seated_crew(vehicle: i64, slots: usize) -> impl FnOnce(&CrewRoster) -> Vec<Option<i64>> {
        move |roster| roster.seats(vehicle, slots)
    }

    fn battle_crew(account: &AccountSnapshot) -> &CrewRoster {
        &account.crew
    }

    fn train_member(
        id: i64,
        train: impl FnOnce(&mut CrewTraining),
    ) -> impl FnOnce(&mut AccountSnapshot) {
        move |account| {
            let crew = &mut account.crew;
            train(&mut crew.members.get_mut(&id).unwrap().training);
        }
    }

    fn battle_rewards(
        vehicle: i32,
        seats: &[Option<i64>],
        accelerated: bool,
        combat_xp: u32,
        crew_xp: u32,
    ) -> impl FnOnce(&mut AccountSnapshot) -> Result<(), ProgressionError> {
        move |account| {
            account
                .award_battle_experience(vehicle, seats, accelerated, combat_xp, crew_xp, 1.0)
                .map(drop)
        }
    }

    #[test]
    fn directives_use_the_capacity_of_the_assigned_perk_role() {
        let mut commander = Actor::named("Commander").who_can(CrewTraining {
            perks: vec![6, 9, 16, 17, 21, 22],
            bonus_perks: vec![38, 39, 41],
            ..Default::default()
        });
        assert!(!commander.asks(|training| training.can_use_perk_directive(8, 1, &[1, 4])));
        assert!(!commander.asks(|training| training.can_use_perk_directive(40, 1, &[1, 4])));
        commander.attempts_to(|training| training.bonus_perks.pop());
        assert!(commander.asks(|training| training.can_use_perk_directive(40, 1, &[1, 4])));
        commander.attempts_to(|training| {
            training.perks[0] = 8;
            training.bonus_perks.push(40);
        });
        assert!(commander.asks(|training| training.can_use_perk_directive(8, 1, &[1, 4])));
        assert!(commander.asks(|training| training.can_use_perk_directive(40, 1, &[1, 4])));
        assert!(!commander.asks(|training| training.can_use_perk_directive(40, 1, &[1, 2])));
    }

    #[test]
    fn accelerated_training_requires_elite_status_only_when_enabling() {
        let mut player = Actor::named("Player").who_can(CrewRoster::default());
        assert!(
            player
                .attempts_to(|roster| roster.set_accelerated_training(7, true, false))
                .is_err()
        );
        assert!(!player.asks(|roster| roster.accelerated_training_enabled(7)));
        player
            .attempts_to(|roster| roster.set_accelerated_training(7, true, true))
            .unwrap();
        assert!(player.asks(|roster| roster.accelerated_training_enabled(7)));
        player
            .attempts_to(|roster| roster.set_accelerated_training(7, false, false))
            .unwrap();
        assert!(!player.asks(|roster| roster.accelerated_training_enabled(7)));
    }

    #[test]
    fn saved_rosters_require_training_settings_and_explicit_member_fields() {
        let crew = battle_account().crew;
        let saved = serde_json::to_value(&crew).unwrap();
        assert_eq!(
            serde_json::from_value::<CrewRoster>(saved.clone()).unwrap(),
            crew
        );
        let mut missing_settings = saved;
        missing_settings
            .as_object_mut()
            .unwrap()
            .remove("accelerated_training");
        assert!(serde_json::from_value::<CrewRoster>(missing_settings).is_err());
        let member = crew.members.values().next().unwrap();
        for field in [
            "seat",
            "dismissed_at",
            "role_change_target",
            "skin",
            "female",
        ] {
            let mut incomplete = serde_json::to_value(member).unwrap();
            incomplete.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<CrewMember>(incomplete).is_err(),
                "{field}"
            );
        }
    }

    fn battle_account() -> AccountSnapshot {
        let mut crew = CrewRoster::default();
        for _ in 0..3 {
            crew.insert(CrewMember {
                nation: 0,
                specialization: 111,
                role: 5,
                passport: CrewPassport {
                    first_name: 0,
                    last_name: 0,
                    portrait: 0,
                },
                seat: None,
                training: CrewTraining::default(),
                dismissed_at: None,
                role_change_target: None,
                skin: None,
                special_recruit: None,
                female: false,
            })
            .unwrap();
        }
        AccountSnapshot {
            id: 1,
            display_name: String::new(),
            revision: 1,
            balances: Default::default(),
            crew,
            vehicles: Vec::new(),
            depot_shells: Default::default(),
            progression: Default::default(),
            settings: Default::default(),
        }
    }

    fn return_vehicle(inventory_id: i64, roles: Vec<Vec<u8>>) -> CrewVehicle {
        CrewVehicle {
            inventory_id: Some(inventory_id),
            nation: 0,
            specialization: 111,
            roles,
            crew_locked: false,
            perks_locked: false,
            premium: false,
            no_transfer_penalty: false,
            class_tag: None,
        }
    }

    #[test]
    fn previous_crew_returns_available_members_and_leaves_locked_members_seated() {
        let mut player = crew_player();
        let target = return_vehicle(7, vec![vec![5]; 3]);
        player.attempts_to(remember_crew(7, &[1, 2, 3]));
        player.attempts_to(seat_member(1, 8, 0));
        player.attempts_to(seat_member(2, 9, 0));
        let vehicles = |id| {
            let mut vehicle = target.clone();
            vehicle.inventory_id = Some(id);
            vehicle.crew_locked = id == 9;
            Ok(vehicle)
        };
        assert!(player.attempts_to(recall_crew(7, vehicles)).unwrap());
        assert_eq!(player.asks(seated_crew(7, 3)), vec![Some(1), None, Some(3)]);
        assert_eq!(player.asks(seated_crew(8, 1)), vec![None]);
        assert_eq!(player.asks(seated_crew(9, 1)), vec![Some(2)]);
        let before = player.asks(Clone::clone);
        player.attempts_to(recall_crew(7, vehicles)).unwrap();
        assert_eq!(player.ability(), &before);
    }

    #[test]
    fn previous_crew_with_one_member_remembered_in_two_seats_reports_the_net_change() {
        let mut player = crew_player();
        let target = return_vehicle(7, vec![vec![5]; 2]);
        player
            .attempts_to(|crew| crew.assign(&target, Some(0), Some(1)))
            .unwrap();
        player
            .attempts_to(|crew| crew.assign(&target, Some(1), Some(1)))
            .unwrap();
        assert_eq!(
            player.asks(|crew| &crew.previous_crews[&7]),
            &vec![Some(1), Some(1)]
        );
        let before = player.asks(Clone::clone);
        assert!(
            !player
                .attempts_to(recall_crew(7, |_| Ok(target.clone())))
                .unwrap()
        );
        assert_eq!(player.ability(), &before);
    }

    #[test]
    fn previous_crew_rejects_missing_history_or_no_eligible_member() {
        let mut player = crew_player();
        let target = return_vehicle(7, vec![vec![5], vec![6, 5], vec![5], vec![5]]);
        let vehicles = |id| match id {
            7 => Ok(target.clone()),
            _ => Err(ProgressionError::VehicleNotFound),
        };
        assert_eq!(
            player.attempts_to(recall_crew(7, vehicles)),
            Err(ProgressionError::CrewReturnUnavailable)
        );
        player.attempts_to(with_member(1, |member| member.dismissed_at = Some(1)));
        player.attempts_to(seat_member(3, 8, 0));
        player.attempts_to(remember_crew(7, &[1, 2, 3, 99]));
        let before = player.asks(Clone::clone);
        assert_eq!(
            player.attempts_to(recall_crew(7, vehicles)),
            Err(ProgressionError::CrewReturnUnavailable)
        );
        assert_eq!(player.ability(), &before);
    }

    #[test]
    fn previous_crew_rejects_a_locked_destination_or_incompatible_nation_before_moving_anyone() {
        let mut player = crew_player();
        player.attempts_to(remember_crew(7, &[1, 2]));
        for (locked, second_nation) in [(true, 0), (false, 1)] {
            let mut target = return_vehicle(7, vec![vec![5]; 2]);
            target.crew_locked = locked;
            player.attempts_to(with_member(2, |member| member.nation = second_nation));
            let before = player.asks(Clone::clone);
            assert_eq!(
                player.attempts_to(recall_crew(7, |_| Ok(target.clone()))),
                Err(ProgressionError::InvalidRequest)
            );
            assert_eq!(player.ability(), &before);
        }
    }

    impl crate::domain::crew_books::CrewBookVehicles for CrewVehicle {
        fn owned(&self, _: &AccountSnapshot, id: i64) -> Result<CrewVehicle, ProgressionError> {
            if Some(id) != self.inventory_id {
                return Err(ProgressionError::VehicleNotFound);
            }
            Ok(self.clone())
        }

        fn specialization_class(
            &self,
            _: &CrewMember,
        ) -> Result<Option<&'static str>, ProgressionError> {
            Ok(Some("mediumTank"))
        }
    }

    #[test]
    fn change_role_preserves_skill_xp_and_a_repeat_preserves_the_new_seat() {
        let mut player = crew_player();
        let seated = return_vehicle(7, vec![vec![5]]);
        let target = CrewVehicle {
            specialization: 222,
            ..return_vehicle(8, vec![vec![3]])
        };
        player
            .attempts_to(|roster| roster.assign(&seated, Some(0), Some(1)))
            .unwrap();
        player.attempts_to(with_member(1, |member| {
            member.training.perks = vec![6, 46];
            member.training.bonus_perks = vec![39];
            member.training.last_perk_level = 25;
        }));
        let xp = player.asks(active_member(1)).training.skill_xp();

        player
            .attempts_to(|roster| roster.change_role(1, 3, &target, Some(&seated), &[3]))
            .unwrap();
        let member = player.asks(active_member(1));
        assert_eq!(member.seat, None);
        assert_eq!(member.role, 3);
        assert_eq!(member.specialization, 111);
        assert_eq!(member.role_change_target, Some(222));
        assert_eq!(member.training.perks, vec![6]);
        assert!(member.training.bonus_perks.is_empty());
        assert_eq!(member.training.skill_xp(), xp);
        assert!(member.training.unspent_xp > 0);

        player
            .attempts_to(|roster| roster.assign(&target, Some(0), Some(1)))
            .unwrap();
        let before = player.asks(Clone::clone);
        player
            .attempts_to(|roster| roster.change_role(1, 3, &target, Some(&target), &[]))
            .unwrap();
        assert_eq!(player.ability(), &before);
    }

    #[test]
    fn change_role_rejects_locked_seats_and_incompatible_recruit_or_vehicle_facts() {
        let mut player = crew_player();
        let seated = return_vehicle(7, vec![vec![5]]);
        player
            .attempts_to(|roster| roster.assign(&seated, Some(0), Some(1)))
            .unwrap();
        let locked = CrewVehicle {
            crew_locked: true,
            ..seated.clone()
        };
        let target = return_vehicle(8, vec![vec![3, 5]]);
        let locked_target = CrewVehicle {
            crew_locked: true,
            ..target.clone()
        };
        let foreign = CrewVehicle {
            nation: 1,
            ..target.clone()
        };
        let before = player.asks(Clone::clone);
        for (seat, vehicle, role, allowed) in [
            (&locked, &target, 3, &[][..]),
            (&seated, &target, 3, &[5][..]),
            (&seated, &locked_target, 3, &[][..]),
            (&seated, &foreign, 3, &[][..]),
            (&seated, &target, 5, &[][..]),
        ] {
            assert_eq!(
                player.attempts_to(|roster| roster.change_role(
                    1,
                    role,
                    vehicle,
                    Some(seat),
                    allowed
                )),
                Err(ProgressionError::InvalidRequest)
            );
            assert_eq!(player.ability(), &before);
        }
    }

    #[test]
    fn retraining_a_changed_role_charges_only_after_eligibility_and_funds_checks() {
        let mut account = battle_account();
        let mut player = Actor::named("Player").who_can(std::mem::take(&mut account.crew));
        player.attempts_to(with_member(1, |member| {
            member.role_change_target = Some(222);
            member.training.unspent_xp = CrewTraining::level_cost(100, 1);
        }));
        let before = player.asks(active_member(1)).clone();
        let target = CrewVehicle {
            inventory_id: None,
            nation: 0,
            specialization: 222,
            roles: vec![vec![5]],
            crew_locked: false,
            perks_locked: false,
            premium: false,
            no_transfer_penalty: false,
            class_tag: None,
        };
        let locked = CrewVehicle {
            crew_locked: true,
            ..target.clone()
        };
        account.balances.credits = 10_000;
        for (seat, course) in [
            (Some(&locked), CrewRecruitment::Credits),
            (None, CrewRecruitment::Free),
        ] {
            assert_eq!(
                player.attempts_to(|roster| roster.retrain(&mut account, 1, seat, &target, course)),
                Err(ProgressionError::InvalidRequest)
            );
            assert_eq!(player.asks(active_member(1)), &before);
            assert_eq!(account.balances.credits, 10_000);
        }
        account.balances.credits = 9_999;
        assert_eq!(
            player.attempts_to(|roster| roster.retrain(
                &mut account,
                1,
                None,
                &target,
                CrewRecruitment::Credits
            )),
            Err(ProgressionError::NotEnoughMoney)
        );
        assert_eq!(player.asks(active_member(1)), &before);
        assert_eq!(account.balances.credits, 9_999);

        account.balances.credits = 10_000;
        player
            .attempts_to(|roster| {
                roster.retrain(&mut account, 1, None, &target, CrewRecruitment::Credits)
            })
            .unwrap();
        let retrained = player.asks(active_member(1)).clone();
        assert_eq!(retrained.specialization, 222);
        assert_eq!(retrained.training.efficiency_xp, 40_000);
        assert_eq!(retrained.role_change_target, None);
        assert_eq!(account.balances.credits, 0);
        player
            .attempts_to(|roster| {
                roster.retrain(&mut account, 1, None, &target, CrewRecruitment::Free)
            })
            .unwrap();
        assert_eq!(player.asks(active_member(1)), &retrained);
        assert_eq!(account.balances.credits, 0);
    }

    #[test]
    fn crew_book_validates_all_seats_before_training_or_consuming_stock() {
        use crate::domain::crew_books::{CrewBookAudience, CrewBookTraining};
        let book = CrewBookTraining {
            item: 12,
            xp: 100,
            audience: CrewBookAudience::Vehicle { nation: Some(0) },
        };
        let mut vehicle = CrewVehicle {
            inventory_id: Some(1),
            nation: 0,
            specialization: 111,
            roles: vec![vec![5]; 3],
            crew_locked: false,
            perks_locked: false,
            premium: false,
            no_transfer_penalty: false,
            class_tag: Some("mediumTank"),
        };
        let mut account = battle_account();
        account.progression.depot.insert(book.item, 2);
        let mut crew = std::mem::take(&mut account.crew);
        for (slot, member) in crew.members.values_mut().enumerate() {
            member.seat = Some(CrewSeat { vehicle: 1, slot });
        }
        crew.active_mut(3).unwrap().specialization = 222;
        let mut player = Actor::named("Commander").who_can(crew);
        let before = player.asks(Clone::clone);
        assert_eq!(
            player.attempts_to(|crew| book.apply(&mut account, crew, 2, Some(1), None, &vehicle)),
            Err(ProgressionError::InvalidRequest)
        );
        assert_eq!(player.ability(), &before);
        assert_eq!(account.progression.depot[&book.item], 2);

        vehicle.premium = true;
        player
            .attempts_to(|crew| book.apply(&mut account, crew, 2, Some(1), None, &vehicle))
            .unwrap();
        assert!(
            player
                .asks(|crew| &crew.members)
                .values()
                .all(|member| member.training.skill_xp() == 200)
        );
        assert!(!account.progression.depot.contains_key(&book.item));
    }

    #[test]
    fn accelerated_combat_xp_follows_the_battle_crew_and_uses_seat_order_for_ties() {
        let mut player = Actor::named("Player").who_can(battle_account());
        let seats = [Some(2), None, Some(1)];
        player.attempts_to(|account| account.progression.vehicle_xp.insert(1, 900));
        player
            .attempts_to(battle_rewards(1, &seats, true, 100, 100))
            .unwrap();
        let crew = player.asks(battle_crew);
        assert_eq!(crew.members[&2].training.skill_xp(), 200);
        assert_eq!(crew.members[&1].training.skill_xp(), 100);
        assert_eq!(crew.members[&3].training.skill_xp(), 0);
        assert_eq!(
            player.asks(|account| account.progression.vehicle_xp[&1]),
            900
        );

        player.attempts_to(train_member(2, |training| {
            training.efficiency_xp = MAX_EFFICIENCY_XP - 50
        }));
        player
            .attempts_to(battle_rewards(1, &seats, true, 100, 100))
            .unwrap();
        let crew = player.asks(battle_crew);
        assert_eq!(crew.members[&2].training.efficiency_xp, MAX_EFFICIENCY_XP);
        assert_eq!(crew.members[&2].training.skill_xp(), 350);
        assert_eq!(crew.members[&1].training.skill_xp(), 200);

        player
            .attempts_to(battle_rewards(1, &seats, true, 100, 100))
            .unwrap();
        let crew = player.asks(battle_crew);
        assert_eq!(crew.members[&2].training.skill_xp(), 450);
        assert_eq!(crew.members[&1].training.skill_xp(), 400);
    }

    #[test]
    fn combat_xp_accrues_when_disabled_or_without_a_trainable_recipient() {
        let mut player = Actor::named("Player").who_can(battle_account());
        let seats = [Some(1)];
        player
            .attempts_to(battle_rewards(1, &seats, false, 70, 100))
            .unwrap();
        assert_eq!(
            player.asks(battle_crew).members[&1].training.skill_xp(),
            100
        );
        player.attempts_to(train_member(1, |training| {
            training.add_xp(u32::MAX);
        }));
        player
            .attempts_to(battle_rewards(1, &seats, true, 50, 100))
            .unwrap();
        assert_eq!(
            player.asks(|account| account.progression.vehicle_xp[&1]),
            120
        );
    }

    #[test]
    fn invalid_battle_crew_cannot_partially_award_xp() {
        let mut player = Actor::named("Player").who_can(battle_account());
        let before = player.asks(|account| account.crew.clone());
        for seats in [[Some(1), Some(1)], [Some(1), Some(99)]] {
            assert_eq!(
                player.attempts_to(battle_rewards(1, &seats, true, 100, 100)),
                Err(ProgressionError::InvalidRequest)
            );
        }
        assert_eq!(player.asks(|account| &account.crew), &before);
        assert!(player.asks(|account| account.progression.vehicle_xp.is_empty()));
    }
}
