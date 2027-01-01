use anyhow::{Context, Result, ensure};
use wot_accounts::contract::BattlePayout;
use wot_platform::client_formats::pickle::Value;
use wot_resources::script::BattleResultLayout;

#[derive(Clone, Copy)]
enum Operation {
    Set = 0,
    Multiply = 3,
    Tag = 5,
    Factor = 6,
}

fn replay(layout: &BattleResultLayout, steps: &[(Operation, &str)]) -> Result<Value> {
    let mut bytes = u16::try_from(steps.len())?.to_le_bytes().to_vec();
    for &(operation, name) in steps {
        let index = layout
            .replay_fields
            .binary_search_by(|field| field.as_str().cmp(name))
            .ok()
            .with_context(|| format!("Missing ValueReplay operand {name}"))?;
        ensure!(index < 1024, "Battle result operand exceeds ten bits");
        let instruction = ((index as u32) << 22) | operation as u32;
        bytes.extend(instruction.to_le_bytes());
    }
    Ok(Value::Bytes(bytes))
}

pub(super) fn field(
    layout: &BattleResultLayout,
    payout: &BattlePayout,
    name: &str,
) -> Result<Value> {
    use Operation::*;
    let premium = if payout.premium { 150 } else { 100 };
    Ok(match name {
        "originalCredits" => payout.base_credits.into(),
        "subtotalCredits" => payout.subtotal_credits().into(),
        "credits" | "factualCredits" => payout.credits.into(),
        "originalXP" => payout.base_xp.into(),
        "subtotalXP" => payout.subtotal_xp().into(),
        "xp" | "factualXP" => payout.xp.into(),
        "originalTMenXP" => payout.original_crew_xp.into(),
        "subtotalTMenXP" => payout.subtotal_crew_xp().into(),
        "tmenXP" => payout.crew_xp.into(),
        "originalFreeXP" => payout.original_free_xp().into(),
        "subtotalFreeXP" => payout.subtotal_free_xp().into(),
        "freeXP" | "factualFreeXP" => payout.free_xp.into(),
        "premiumVehicleXPFactor100" => payout.premium_vehicle_xp_percent.into(),
        "premiumVehicleXP" => payout.premium_vehicle_xp.into(),
        "xpByTmen" => Value::List(
            payout
                .xp_by_tmen
                .iter()
                .map(|&(member, amount)| wot_platform::pickle!((member, amount)))
                .collect(),
        ),
        "isPremium" => payout.premium.into(),
        "premMask" if payout.premium => 2.into(),
        "premiumXPFactor100"
        | "premiumPlusXPFactor100"
        | "premiumCreditsFactor100"
        | "premiumPlusCreditsFactor100"
        | "premiumTmenXPFactor100"
        | "premiumPlusTmenXPFactor100" => 150.into(),
        "appliedPremiumXPFactor100"
        | "appliedPremiumCreditsFactor100"
        | "appliedPremiumTmenXPFactor100" => premium.into(),
        "dailyXPFactor10" if payout.first_victory => 20.into(),
        "dailyXPFactor10"
        | "additionalXPFactor10"
        | "igrXPFactor10"
        | "aogasFactor10"
        | "refSystemXPFactor10" => 10.into(),
        "repair" | "autoRepairCost" => payout.repair_cost.into(),
        "autoLoadCost" => wot_platform::pickle!(((payout.ammo_cost), 0)),
        "autoEquipCost" => {
            let credits = payout
                .consumables_cost
                .saturating_add(payout.directive_credits);
            wot_platform::pickle!((credits, 0, (payout.directive_bonds)))
        }
        "autoEquipBoostersCost" => {
            wot_platform::pickle!(((payout.directive_credits), 0, (payout.directive_bonds)))
        }
        "xpReplay" | "tmenXPReplay" => {
            let (base, factor, subtotal) = if name == "xpReplay" {
                ("originalXP", "appliedPremiumXPFactor100", "subtotalXP")
            } else {
                (
                    "originalTMenXP",
                    "appliedPremiumTmenXPFactor100",
                    "subtotalTMenXP",
                )
            };
            replay(
                layout,
                &[
                    (Set, base),
                    (Multiply, factor),
                    (Tag, subtotal),
                    (Multiply, "dailyXPFactor10"),
                    (Factor, "premiumVehicleXPFactor100"),
                ],
            )?
        }
        "freeXPReplay" => replay(
            layout,
            &[
                (Set, "originalFreeXP"),
                (Multiply, "appliedPremiumXPFactor100"),
                (Multiply, "dailyXPFactor10"),
            ],
        )?,
        "creditsReplay" => replay(
            layout,
            &[
                (Set, "originalCredits"),
                (Multiply, "appliedPremiumCreditsFactor100"),
            ],
        )?,
        "goldReplay" => replay(layout, &[(Set, "originalGold")])?,
        "crystalReplay" => replay(layout, &[(Set, "originalCrystal")])?,
        "eventCoinReplay" => replay(layout, &[(Set, "originalEventCoin")])?,
        "bpcoinReplay" => replay(layout, &[(Set, "originalBpcoin")])?,
        "equipCoinReplay" => replay(layout, &[(Set, "originalEquipCoin")])?,
        "battlePassPointsReplay" => replay(layout, &[(Set, "originalBattlePassPoints")])?,
        _ => Value::None,
    })
}
