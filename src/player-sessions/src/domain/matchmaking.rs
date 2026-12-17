use std::collections::BTreeMap;
use wot_accounts::contract::MatchmakingVehicle;

#[derive(Clone, Copy)]
pub(crate) struct TierWindow {
    tier_sum: u32,
    player_count: u32,
}

impl TierWindow {
    pub(crate) fn from_players(tiers: impl Iterator<Item = u8>) -> Self {
        tiers.fold(
            Self {
                tier_sum: 0,
                player_count: 0,
            },
            |mut window, tier| {
                window.tier_sum += u32::from(tier);
                window.player_count += 1;
                window
            },
        )
    }

    fn distance_outside(self, tier: u8) -> u32 {
        (u32::from(tier) * self.player_count)
            .abs_diff(self.tier_sum)
            .saturating_sub(2 * self.player_count)
    }
}

pub(crate) struct Teams {
    first: Team,
    second: Team,
}

pub(crate) struct Team {
    id: u8,
    size: usize,
    tier_sum: u32,
    classes: BTreeMap<&'static str, usize>,
}

impl Default for Teams {
    fn default() -> Self {
        let team = |id| Team {
            id,
            size: 0,
            tier_sum: 0,
            classes: BTreeMap::new(),
        };
        Self {
            first: team(1),
            second: team(2),
        }
    }
}

impl Teams {
    pub(crate) fn next(&mut self, class: Option<&str>, rng: &mut fastrand::Rng) -> &mut Team {
        let rank = |team: &Team| {
            (
                team.size,
                team.tier_sum,
                class.map_or(0, |tag| team.class_count(tag)),
            )
        };
        match rank(&self.first).cmp(&rank(&self.second)) {
            std::cmp::Ordering::Less => &mut self.first,
            std::cmp::Ordering::Equal if rng.bool() => &mut self.first,
            _ => &mut self.second,
        }
    }
}

impl Team {
    fn class_count(&self, class: &str) -> usize {
        self.classes.get(class).copied().unwrap_or_default()
    }

    pub(crate) fn add(&mut self, tank: MatchmakingVehicle) -> u8 {
        self.size += 1;
        self.tier_sum += u32::from(tank.tier);
        *self.classes.entry(tank.class_tag).or_default() += 1;
        self.id
    }

    pub(crate) fn choose_bot(
        &self,
        candidates: &mut [MatchmakingVehicle],
        tiers: TierWindow,
        rng: &mut fastrand::Rng,
    ) -> Option<MatchmakingVehicle> {
        rng.shuffle(candidates);
        candidates.iter().copied().min_by_key(|tank| {
            (
                tiers.distance_outside(tank.tier),
                self.class_count(tank.class_tag),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_battles::contract::RANDOM_TEAM_SIZE;
    use wot_screenplay::Actor;

    fn tank(tier: u8, class_tag: &'static str) -> MatchmakingVehicle {
        MatchmakingVehicle {
            id: i32::from(tier),
            tier,
            class_tag,
        }
    }

    #[test]
    fn splits_humans_evenly_and_balances_five_classes_on_each_full_team() {
        let classes = ["lightTank", "mediumTank", "heavyTank", "AT-SPG", "SPG"];
        let mut rng = fastrand::Rng::with_seed(11);
        for human_count in [1, 2, 7, 29, 30] {
            let mut matchmaker = Actor::named("Matchmaker").who_can(Teams::default());
            let human_tank = tank(5, "lightTank");
            for _ in 0..human_count {
                matchmaker
                    .attempts_to(|teams| teams.next(Some(human_tank.class_tag), &mut rng))
                    .add(human_tank);
            }
            assert!(matchmaker.asks(|teams| teams.first.size.abs_diff(teams.second.size)) <= 1);
            let mut candidates = classes.map(|class| tank(5, class));
            let tiers = TierWindow::from_players(std::iter::repeat_n(human_tank.tier, human_count));
            for _ in human_count..2 * RANDOM_TEAM_SIZE {
                let team = matchmaker.attempts_to(|teams| teams.next(None, &mut rng));
                let choice = team.choose_bot(&mut candidates, tiers, &mut rng).unwrap();
                team.add(choice);
            }
            for team in matchmaker.asks(|teams| [&teams.first, &teams.second]) {
                assert_eq!(team.size, RANDOM_TEAM_SIZE);
                if human_count <= 2 {
                    assert!(classes.iter().all(|class| team.class_count(class) == 3));
                }
            }
        }
    }

    #[test]
    fn tier_band_uses_exact_mean_and_prefers_the_nearest_available_tier_if_empty() {
        let tiers = TierWindow::from_players([4, 7].into_iter());
        let mut rng = fastrand::Rng::with_seed(17);
        let mut candidates = [3, 4, 5, 6, 7, 8].map(|tier| tank(tier, "lightTank"));
        let matchmaker = Actor::named("Matchmaker").who_can(Teams::default().first);
        let mut chosen = std::collections::BTreeSet::new();
        for _ in 0..80 {
            let tank = matchmaker
                .asks(|team| team.choose_bot(&mut candidates, tiers, &mut rng))
                .unwrap();
            chosen.insert(tank.tier);
        }
        assert_eq!(chosen, [4, 5, 6, 7].into_iter().collect());
        let mut distant = [tank(1, "SPG"), tank(8, "mediumTank")];
        let tank = matchmaker
            .asks(|team| team.choose_bot(&mut distant, tiers, &mut rng))
            .unwrap();
        assert_eq!(tank.tier, 8);
        assert!(
            matchmaker
                .asks(|team| team.choose_bot(&mut [], tiers, &mut rng))
                .is_none()
        );
    }
}
