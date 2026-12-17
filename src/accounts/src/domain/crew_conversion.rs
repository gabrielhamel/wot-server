use super::{CrewMember, CrewRoster, ProgressionError};
use std::collections::BTreeMap;

const UNDERTRAINED_LIMIT: u32 = 210_060;
const NATIONAL_BOOK_XP: [u32; 3] = [250_000, 100_000, 20_000];

pub(crate) trait CrewConversionCatalog {
    fn has_standard_passport(&self, member: &CrewMember) -> bool;
    fn specialization_seats(&self, member: &CrewMember) -> Result<u32, ProgressionError>;
    fn national_book(&self, nation: u8, xp: u32) -> Result<i32, ProgressionError>;
    fn skin_item(&self, skin: u16) -> i32;
}

impl CrewRoster {
    #[tracing::instrument(name = "accounts.crew.convert_undertrained", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.roster.count = self.members.len(),
        output.outcome = tracing::field::Empty, output.converted.count = tracing::field::Empty,
    ), err)]
    pub(crate) fn convert_undertrained(
        &mut self,
        depot: &mut BTreeMap<i32, u32>,
        catalog: &impl CrewConversionCatalog,
    ) -> Result<(), ProgressionError> {
        let span = tracing::Span::current();
        span.record("output.outcome", "rejected");
        let mut converted = Vec::new();
        let mut national_xp = BTreeMap::new();
        let mut stock_changes = BTreeMap::new();
        let mut credit = |item: i32, count: u32| -> Result<(), ProgressionError> {
            let stock = stock_changes
                .entry(item)
                .or_insert_with(|| depot.get(&item).copied().unwrap_or_default());
            *stock = stock
                .checked_add(count)
                .ok_or(ProgressionError::InvalidRequest)?;
            Ok(())
        };

        for (&id, member) in &self.members {
            let xp = member.training.skill_xp();
            if member.seat.is_some()
                || member.dismissed_at.is_some()
                || xp >= UNDERTRAINED_LIMIT
                || !catalog.has_standard_passport(member)
            {
                continue;
            }
            converted.push(id);
            if let Some(skin) = member.skin {
                credit(catalog.skin_item(skin), 1)?;
            }
            if xp > 0 {
                let share = xp
                    .checked_div(catalog.specialization_seats(member)?)
                    .ok_or(ProgressionError::InvalidRequest)?;
                let total = national_xp.entry(member.nation).or_insert(0_u32);
                *total = total
                    .checked_add(share)
                    .ok_or(ProgressionError::InvalidRequest)?;
            }
        }

        for (nation, mut xp) in national_xp {
            if xp == 0 {
                continue;
            }
            for book_xp in NATIONAL_BOOK_XP {
                let book = catalog.national_book(nation, book_xp)?;
                let count = xp / (book_xp + 1) + u32::from(book_xp == 20_000);
                xp %= book_xp + 1;
                if count > 0 {
                    credit(book, count)?;
                }
            }
        }
        let count = converted.len();
        for id in converted {
            self.members.remove(&id);
        }
        depot.extend(stock_changes);
        span.record("output.converted.count", count);
        span.record(
            "output.outcome",
            if count == 0 { "unchanged" } else { "converted" },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CrewPassport, CrewSeat, CrewTraining};
    use wot_screenplay::Actor;

    struct Catalog;

    impl CrewConversionCatalog for Catalog {
        fn has_standard_passport(&self, member: &CrewMember) -> bool {
            member.passport.portrait == 1
        }

        fn specialization_seats(&self, member: &CrewMember) -> Result<u32, ProgressionError> {
            Ok(u32::from(member.specialization))
        }

        fn national_book(&self, nation: u8, xp: u32) -> Result<i32, ProgressionError> {
            if nation > 1 {
                return Err(ProgressionError::CatalogUnavailable);
            }
            Ok(i32::from(nation) * 1_000_000 + i32::try_from(xp).unwrap())
        }

        fn skin_item(&self, skin: u16) -> i32 {
            i32::from(skin)
        }
    }

    fn member(xp: u32) -> CrewMember {
        CrewMember {
            nation: 0,
            specialization: 1,
            role: 0,
            passport: CrewPassport {
                first_name: 0,
                last_name: 0,
                portrait: 1,
            },
            seat: None,
            training: CrewTraining {
                unspent_xp: xp,
                ..Default::default()
            },
            dismissed_at: None,
            role_change_target: None,
            skin: None,
            special_recruit: None,
            female: false,
        }
    }

    fn convert_crew(
        depot: &mut BTreeMap<i32, u32>,
    ) -> impl FnOnce(&mut CrewRoster) -> Result<(), ProgressionError> {
        move |crew| crew.convert_undertrained(depot, &Catalog)
    }

    #[test]
    fn converts_only_standard_active_barracks_members_below_the_limit_and_returns_skins() {
        let mut player = Actor::named("Player").who_can(CrewRoster::default());
        for candidate in [
            CrewMember {
                skin: Some(7),
                ..member(210_059)
            },
            member(210_060),
            CrewMember {
                seat: Some(CrewSeat {
                    vehicle: 1,
                    slot: 0,
                }),
                ..member(0)
            },
            CrewMember {
                dismissed_at: Some(1),
                ..member(0)
            },
            CrewMember {
                passport: CrewPassport {
                    portrait: 2,
                    ..member(0).passport
                },
                ..member(0)
            },
            member(0),
        ] {
            player.attempts_to(|crew| crew.insert(candidate)).unwrap();
        }
        let mut depot = BTreeMap::from([(7, 2)]);
        player.attempts_to(convert_crew(&mut depot)).unwrap();
        assert_eq!(
            player
                .asks(|crew| &crew.members)
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [2, 3, 4, 5]
        );
        assert_eq!(depot, BTreeMap::from([(7, 3), (100_000, 2), (20_000, 1)]));
        player.attempts_to(convert_crew(&mut depot)).unwrap();
        assert_eq!(depot[&7], 3);
    }

    #[test]
    fn national_reward_matches_client_book_boundaries() {
        for (total, counts) in [
            (0, [0, 0, 0]),
            (1, [0, 0, 1]),
            (20_000, [0, 0, 1]),
            (20_001, [0, 0, 2]),
            (100_000, [0, 0, 5]),
            (100_001, [0, 1, 1]),
            (250_000, [0, 2, 3]),
            (250_001, [1, 0, 1]),
        ] {
            let mut player = Actor::named("Player").who_can(CrewRoster::default());
            player
                .attempts_to(|crew| crew.insert(member(total / 2)))
                .unwrap();
            player
                .attempts_to(|crew| crew.insert(member(total - total / 2)))
                .unwrap();
            let mut depot = BTreeMap::new();
            player.attempts_to(convert_crew(&mut depot)).unwrap();
            assert!(player.asks(|crew| &crew.members).is_empty());
            let expected = [250_000, 100_000, 20_000]
                .into_iter()
                .zip(counts)
                .filter(|&(_, count)| count > 0)
                .collect();
            assert_eq!(depot, expected, "XP {total}");
        }
    }

    #[test]
    fn xp_shares_round_down_per_member_and_rewards_stay_with_each_nation() {
        let mut player = Actor::named("Player").who_can(CrewRoster::default());
        for nation in [0, 0, 1] {
            player
                .attempts_to(|crew| {
                    crew.insert(CrewMember {
                        nation,
                        specialization: 2,
                        ..member(20_001)
                    })
                })
                .unwrap();
        }
        let mut depot = BTreeMap::new();
        player.attempts_to(convert_crew(&mut depot)).unwrap();
        assert_eq!(depot, BTreeMap::from([(20_000, 1), (1_020_000, 1)]));
    }

    #[test]
    fn missing_books_and_full_stock_preserve_the_roster_and_depot() {
        for (nation, existing, error) in [
            (2, 1, ProgressionError::CatalogUnavailable),
            (0, u32::MAX, ProgressionError::InvalidRequest),
        ] {
            let mut player = Actor::named("Player").who_can(CrewRoster::default());
            player
                .attempts_to(|crew| {
                    crew.insert(CrewMember {
                        nation,
                        skin: Some(7),
                        ..member(1)
                    })
                })
                .unwrap();
            let before = player.asks(Clone::clone);
            let mut depot = BTreeMap::from([(20_000, existing)]);
            assert_eq!(player.attempts_to(convert_crew(&mut depot)), Err(error));
            assert_eq!(player.ability(), &before);
            assert_eq!(depot, BTreeMap::from([(20_000, existing)]));
        }
    }
}
