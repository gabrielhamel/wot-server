use super::projection_failed;
use crate::application::admin_battles::{
    TrainingBattleBot, TrainingBattleError, TrainingBattlePlayer, TrainingBattleSeat,
};
use crate::infrastructure::gateway::battles::{BotSeat, observer_battle_loadout, vehicle_loadout};
use std::sync::Arc;
use wot_accounts::contract::{PreparedAccount, garage::GarageQueries};
use wot_battles::contract::{BattleParticipant, ParticipantId};

pub(super) struct SelectedPlayer {
    pub participant: ParticipantId,
    pub account: Arc<PreparedAccount>,
    pub player: TrainingBattlePlayer,
}

pub(super) fn project(
    catalog: &GarageQueries,
    selections: Vec<SelectedPlayer>,
    bots: Vec<(BotSeat, TrainingBattleBot)>,
) -> Result<Vec<BattleParticipant>, TrainingBattleError> {
    let mut participants = Vec::with_capacity(selections.len() + bots.len());
    for selection in selections {
        participants.push(selection.project(catalog)?);
    }
    for (seat, bot) in bots {
        let vehicle = catalog
            .custom_battle_vehicle(&bot.loadout, None)
            .map_err(projection_failed)?
            .ok_or(TrainingBattleError::InvalidBot)?;
        participants.push(seat.into_participant(bot.team, vehicle));
    }
    Ok(participants)
}

impl SelectedPlayer {
    fn project(self, catalog: &GarageQueries) -> Result<BattleParticipant, TrainingBattleError> {
        let account = &self.account.snapshot;
        let (vehicle, observer) = match self.player.seat {
            TrainingBattleSeat::Observer => (
                observer_battle_loadout(catalog).ok_or(TrainingBattleError::PlayerUnavailable)?,
                true,
            ),
            TrainingBattleSeat::Custom(loadout) => {
                let vehicle = catalog
                    .custom_battle_vehicle(&loadout, Some(account.id()))
                    .map_err(projection_failed)?
                    .ok_or(TrainingBattleError::InvalidPlayerLoadout)?;
                (vehicle_loadout(vehicle), false)
            }
            TrainingBattleSeat::Owned {
                inventory_id,
                overrides,
            } => {
                let vehicle = catalog
                    .admin_battle_vehicle(account, inventory_id, overrides.as_ref())
                    .map_err(projection_failed)?
                    .map_err(TrainingBattleError::VehicleUnavailable)?;
                (vehicle_loadout(vehicle), false)
            }
        };
        Ok(BattleParticipant {
            id: self.participant,
            account_id: account.id(),
            name: account.display_name().to_owned(),
            team: self.player.team,
            tactical_unit: self.player.tactical_unit,
            is_host: false,
            observer,
            customization_display_type: account.customization_display_type(),
            vehicle,
        })
    }
}
