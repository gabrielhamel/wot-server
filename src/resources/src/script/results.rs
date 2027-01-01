use crate::ResourceBundle;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
};

const PATH: &str = "scripts/battle_results.json";

/// DictPackers layouts shared by Random Battles and Training.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BattleResultLayout {
    pub common: ResultRow,
    pub player: ResultRow,
    pub vehicle: ResultRow,
    pub personal_vehicle: ResultRow,
    pub training: AvatarRows,
    pub random: AvatarRows,
    /// ValueReplay addresses fields by index in the union of all modes.
    pub replay_fields: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AvatarRows {
    pub avatar: ResultRow,
    pub personal: ResultRow,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ResultRow {
    pub checksum: i32,
    pub fields: Vec<String>,
}

impl ResourceBundle {
    pub fn battle_result_layout(&self) -> io::Result<BattleResultLayout> {
        let file = self.read(PATH)?;
        if file.metadata()?.len() > 256 * 1024 {
            return Err(io::Error::other("Oversized battle results definition"));
        }
        let layout: BattleResultLayout = serde_json::from_reader(BufReader::new(file))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        layout.validate()?;
        Ok(layout)
    }
}

impl BattleResultLayout {
    pub fn write(&self, resources: &Path) -> io::Result<u64> {
        self.validate()?;
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(resources.join(PATH))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, self)?;
        writer.flush()?;
        Ok(writer.get_ref().metadata()?.len())
    }

    fn validate(&self) -> io::Result<()> {
        self.common.check(&[
            "arenaTypeID",
            "arenaCreateTime",
            "winnerTeam",
            "finishReason",
            "bonusType",
            "guiType",
            "duration",
        ])?;
        self.player
            .check(&["name", "realName", "team", "prebattleID"])?;
        for row in [&self.vehicle, &self.personal_vehicle] {
            row.check(&[
                "accountDBID",
                "typeCompDescr",
                "damageDealt",
                "xp",
                "credits",
                "kills",
                "team",
            ])?;
        }
        self.personal_vehicle.check(&[
            "details",
            "originalCredits",
            "creditsReplay",
            "originalXP",
            "subtotalXP",
            "xpReplay",
            "originalFreeXP",
            "freeXPReplay",
            "originalTMenXP",
            "subtotalTMenXP",
            "tmenXPReplay",
            "appliedPremiumCreditsFactor100",
            "appliedPremiumXPFactor100",
            "appliedPremiumTmenXPFactor100",
            "premiumVehicleXPFactor100",
            "dailyXPFactor10",
            "originalGold",
            "goldReplay",
            "originalCrystal",
            "crystalReplay",
            "originalEventCoin",
            "originalBpcoin",
            "originalEquipCoin",
            "autoRepairCost",
            "autoLoadCost",
            "autoEquipCost",
            "autoEquipBoostersCost",
        ])?;
        for rows in [&self.training, &self.random] {
            rows.avatar.check(&["totalDamaged"])?;
            rows.personal.check(&[
                "accountDBID",
                "team",
                "xp",
                "credits",
                "freeXP",
                "watchedBattleToTheEnd",
                "isPrematureLeave",
                "originalBattlePassPoints",
            ])?;
        }
        if self.replay_fields.len() > 1024
            || self
                .replay_fields
                .windows(2)
                .any(|p| !matches!(p, [a, b] if a < b))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid ValueReplay field index",
            ));
        }
        for row in [
            &self.common,
            &self.player,
            &self.vehicle,
            &self.personal_vehicle,
            &self.random.personal,
            &self.random.avatar,
            &self.training.personal,
            &self.training.avatar,
        ] {
            for field in &row.fields {
                if self.replay_fields.binary_search(field).is_err() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Missing ValueReplay operand {field}"),
                    ));
                }
            }
        }
        Ok(())
    }
}

impl ResultRow {
    fn check(&self, required: &[&str]) -> io::Result<()> {
        let names = self
            .fields
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        if self.fields.len() != names.len()
            || names.len() > 1024
            || !required.iter().all(|key| names.contains(key))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid battle result row for {required:?}"),
            ));
        }
        Ok(())
    }
}
