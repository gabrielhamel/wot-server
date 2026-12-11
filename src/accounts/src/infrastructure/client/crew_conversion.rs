use super::{GarageCatalog, crew_skins, items::IntCompactDescr};
use crate::domain::{crew_books::CrewBookAudience, crew_conversion::CrewConversionCatalog};
use crate::{CrewMember, ProgressionError};

impl CrewConversionCatalog for GarageCatalog {
    fn has_standard_passport(&self, member: &CrewMember) -> bool {
        self.passports
            .get(usize::from(member.nation))
            .is_some_and(|passports| passports.is_standard_passport(&member.passport))
    }

    fn specialization_seats(&self, member: &CrewMember) -> Result<u32, ProgressionError> {
        u32::try_from(self.specialization_vehicle(member)?.roles.len())
            .map_err(|_| ProgressionError::InvalidRequest)
    }

    fn national_book(&self, nation: u8, xp: u32) -> Result<i32, ProgressionError> {
        self.crew_books
            .values()
            .find(|book| {
                book.training.audience
                    == (CrewBookAudience::Vehicle {
                        nation: Some(nation),
                    })
                    && book.training.xp == xp
            })
            .map(|book| book.training.item)
            .ok_or(ProgressionError::CatalogUnavailable)
    }

    fn skin_item(&self, skin: u16) -> i32 {
        crew_skins::descriptor(skin).to_int() as i32
    }
}

impl GarageCatalog {
    pub(super) fn specialization_vehicle(
        &self,
        member: &crate::CrewMember,
    ) -> Result<crate::CrewVehicle, ProgressionError> {
        let cd = IntCompactDescr {
            item_type: super::items::item_type::VEHICLE,
            nation: member.nation,
            id: member.specialization,
        };
        self.crew_vehicle(cd.to_int() as i32)
    }
}
