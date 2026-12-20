use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU8;
use wot_accounts::contract::CustomBattleLoadout;
use wot_player_sessions::contract::{BotBehavior, TrainingBattleSetup};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BattleSetup {
    pub arena_type: i32,
    pub duration_seconds: i32,
    pub players: Vec<Player>,
    pub bots: Vec<Bot>,
    pub parameters: BTreeMap<String, f64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Player {
    pub account_id: i64,
    pub name: String,
    pub team: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tactical_unit: Option<NonZeroU8>,
    #[serde(default)]
    pub unselected: bool,
    pub inventory_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loadout: Option<CustomBattleLoadout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_overrides: Option<CustomBattleLoadout>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bot {
    pub team: u8,
    pub behavior: BotBehavior,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connector_name: Option<String>,
    pub loadout: CustomBattleLoadout,
}

fn valid_label(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

impl Player {
    fn valid(&self) -> bool {
        self.account_id > 0
            && matches!(self.team, 1 | 2)
            && valid_label(&self.name, 256)
            && self
                .loadout
                .iter()
                .chain(&self.owned_overrides)
                .all(CustomBattleLoadout::values_in_range)
            && match (self.inventory_id, &self.loadout, &self.owned_overrides) {
                (Some(id), None, _) => id > 0 && !self.unselected,
                (None, Some(_), None) => !self.unselected,
                (None, None, None) => true,
                _ => false,
            }
    }
}

impl Bot {
    fn valid(&self) -> bool {
        matches!(self.team, 1 | 2)
            && self.loadout.values_in_range()
            && match (self.behavior, &self.connector_name) {
                (BotBehavior::Stationary, None) => true,
                (BotBehavior::Connector, Some(name)) => {
                    valid_label(name, 64) && name.trim() == name
                }
                _ => false,
            }
    }
}

impl BattleSetup {
    pub fn prepare_save(&mut self, name: &str, map_name: &str) -> Result<(), &'static str> {
        if !valid_label(name, 128) {
            return Err("Enter a setup name of 1 to 128 bytes without control characters.");
        }
        if self.arena_type <= 0 || !valid_label(map_name, 512) {
            return Err("Select a map.");
        }
        TrainingBattleSetup::validate_draft(
            self.duration_seconds,
            self.players.len().saturating_add(self.bots.len()),
            &self.parameters,
        )
        .map_err(|_| "Review the battle duration, entrant limit and battle parameters.")?;
        let mut accounts = HashSet::new();
        if !self
            .players
            .iter()
            .all(|player| player.valid() && accounts.insert(player.account_id))
            || !self.bots.iter().all(Bot::valid)
        {
            return Err("Review the player and bot selections.");
        }
        TrainingBattleSetup::fill_parameter_defaults(&mut self.parameters);
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Collection {
    Saved,
    History,
}

impl Collection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::History => "history",
        }
    }
}

pub(crate) const PAGE_SIZE: i64 = 30;

#[derive(Serialize, Deserialize)]
pub(crate) struct Summary {
    pub id: String,
    pub name: Option<String>,
    pub map_name: String,
    pub player_count: usize,
    pub bot_count: usize,
    pub created_at: i64,
}

#[derive(Serialize)]
pub(crate) struct Page {
    pub data: Vec<Summary>,
    pub total: i64,
}
