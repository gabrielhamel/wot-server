use super::{CrewMember, CrewPassport, CrewRoster, CrewTraining, CrewVehicle, GrantError};

#[derive(Clone, Copy)]
pub(crate) struct SpecialRecruitProfile {
    pub nation: u8,
    pub group: u16,
    pub preferred_role: u8,
    pub passport: CrewPassport,
    pub female: bool,
}

impl CrewRoster {
    #[tracing::instrument(name = "accounts.crew.grant_special_recruit", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.nation = recruit.nation, input.group = recruit.group,
        input.berths = berths, output.member = tracing::field::Empty, output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn grant_special_recruit(
        mut self,
        recruit: SpecialRecruitProfile,
        mut candidates: impl Iterator<Item = CrewVehicle>,
        berths: i64,
    ) -> Result<(Self, i64), GrantError> {
        let span = tracing::Span::current();
        if self.members.values().any(|member| {
            member.nation == recruit.nation && member.special_recruit == Some(recruit.group)
        }) {
            span.record("output.outcome", "already_owned");
            return Err(GrantError::SpecialRecruitOwned);
        }
        let Some(vehicle) = candidates.find(|vehicle| {
            vehicle.nation == recruit.nation
                && !vehicle.crew_locked
                && vehicle
                    .roles
                    .iter()
                    .any(|roles| roles.first() == Some(&recruit.preferred_role))
        }) else {
            span.record("output.outcome", "no_compatible_vehicle");
            return Err(GrantError::SpecialRecruitVehicle);
        };
        let member = self
            .insert(CrewMember {
                nation: recruit.nation,
                specialization: vehicle.specialization,
                role: recruit.preferred_role,
                passport: recruit.passport,
                seat: None,
                training: CrewTraining::default(),
                dismissed_at: None,
                role_change_target: None,
                skin: None,
                special_recruit: Some(recruit.group),
                female: recruit.female,
            })
            .inspect_err(|_| {
                span.record("output.outcome", "roster_limit");
            })?;
        self.validate_berths(berths).inspect_err(|_| {
            span.record("output.outcome", "no_free_berth");
        })?;
        span.record("output.member", member);
        span.record("output.outcome", "granted");
        Ok((self, member))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ProgressionError;
    use wot_screenplay::Actor;

    #[test]
    fn special_recruit_uses_the_first_compatible_specialization_and_its_own_passport() {
        let mut admin = Actor::named("Admin").who_can(special_recruit());
        let compatible = recruit_vehicle();
        let candidates = [
            CrewVehicle {
                nation: 1,
                ..compatible.clone()
            },
            CrewVehicle {
                crew_locked: true,
                ..compatible.clone()
            },
            CrewVehicle {
                roles: vec![vec![2, 1]],
                ..compatible.clone()
            },
            CrewVehicle {
                specialization: 42,
                ..compatible.clone()
            },
            compatible,
        ];
        let (crew, id) = admin
            .attempts_to(|&mut recruit| {
                CrewRoster::default().grant_special_recruit(recruit, candidates.into_iter(), 1)
            })
            .unwrap();
        let member = &crew.members[&id];
        assert_eq!(member.specialization, 42);
        assert_eq!(member.passport, admin.asks(|recruit| recruit.passport));
        assert_eq!(member.special_recruit, Some(99));
        assert_eq!(member.role, 1);
        assert!(member.female);
        assert!(member.seat.is_none());
        assert_eq!(member.training, CrewTraining::default());

        assert!(matches!(
            admin.attempts_to(|&mut recruit| crew.grant_special_recruit(
                recruit,
                std::iter::empty(),
                0
            )),
            Err(GrantError::SpecialRecruitOwned),
        ));
    }

    #[test]
    fn special_recruit_requires_a_compatible_specialization_and_a_free_berth() {
        let mut admin = Actor::named("Admin").who_can(special_recruit());
        assert!(matches!(
            admin.attempts_to(|&mut recruit| CrewRoster::default().grant_special_recruit(
                recruit,
                std::iter::empty(),
                1
            )),
            Err(GrantError::SpecialRecruitVehicle),
        ));
        assert!(matches!(
            admin.attempts_to(|&mut recruit| CrewRoster::default().grant_special_recruit(
                recruit,
                std::iter::once(recruit_vehicle()),
                0
            )),
            Err(GrantError::Vehicle(ProgressionError::NoFreeBerth)),
        ));
    }

    fn special_recruit() -> SpecialRecruitProfile {
        SpecialRecruitProfile {
            nation: 0,
            group: 99,
            preferred_role: 1,
            passport: CrewPassport {
                first_name: 17,
                last_name: 18,
                portrait: 19,
            },
            female: true,
        }
    }

    fn recruit_vehicle() -> CrewVehicle {
        CrewVehicle {
            inventory_id: None,
            nation: 0,
            specialization: 100,
            roles: vec![vec![1]],
            crew_locked: false,
            perks_locked: false,
            premium: false,
            no_transfer_penalty: false,
            class_tag: None,
        }
    }
}
