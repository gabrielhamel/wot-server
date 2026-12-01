use super::{
    GarageCatalog,
    item_defs::NATIONS,
    item_prices::ItemPrices,
    items::{IntCompactDescr, item_type},
};
use crate::domain::crew_books::{CrewBookAudience, CrewBookTraining, CrewBookVehicles};
use crate::{AccountSnapshot, CrewMember, CrewVehicle, ProgressionError};
use anyhow::Result;
use std::collections::BTreeMap;
use wot_resources::ResourceBundle;
use wot_resources::catalog::TranslationCatalog;

pub(super) struct CrewBook {
    pub(super) name: String,
    pub(super) training: CrewBookTraining,
}

pub(super) fn load(
    fs: &ResourceBundle,
    prices: &mut ItemPrices,
) -> Result<BTreeMap<i32, CrewBook>> {
    let names = fs
        .translations(TranslationCatalog::CrewBooks)
        .unwrap_or_default();
    let nations = fs
        .translations(TranslationCatalog::Nations)
        .unwrap_or_default();
    let mut result = BTreeMap::new();
    for book in fs.crew_books()? {
        let cd = IntCompactDescr {
            item_type: item_type::CREW_BOOK,
            nation: 1,
            id: book.id,
        };
        let kind = book.kind.as_str();
        let xp = book.xp;
        let nation = book.nation;
        prices.add(cd, book.price);
        if book.not_in_shop {
            prices.not_in_shop.push(cd);
        }
        let name = book
            .name_key
            .as_deref()
            .and_then(|key| names.get(key))
            .cloned()
            .unwrap_or_else(|| match kind {
                "brochure" => "Training Booklet".to_owned(),
                "guide" => "Training Guide".to_owned(),
                "crewBook" => "Training Manual".to_owned(),
                "personalBook" => "Personal Training Manual".to_owned(),
                "universalBook" => "Universal Manual".to_owned(),
                "universalGuide" => "Universal Guide".to_owned(),
                "universalBrochure" => "Universal Booklet".to_owned(),
                _ => format!("Crew book · {xp} XP"),
            });
        let name = if let Some(key) = nation.and_then(|id| NATIONS.get(usize::from(id))) {
            let nation = nations.get(*key).map(String::as_str).unwrap_or(match *key {
                "ussr" => "U.S.S.R.",
                "usa" => "U.S.A.",
                "uk" => "U.K.",
                "czech" => "Czechoslovakia",
                "germany" => "Germany",
                "china" => "China",
                "france" => "France",
                "japan" => "Japan",
                "sweden" => "Sweden",
                "poland" => "Poland",
                "italy" => "Italy",
                _ => "Unknown nation",
            });
            if name.contains("%(nation)s") {
                name.replace("%(nation)s", nation)
            } else {
                format!("{name} ({nation})")
            }
        } else {
            name
        };
        result.insert(
            cd.to_int() as i32,
            CrewBook {
                name: name.replace('\u{a0}', " "),
                training: CrewBookTraining {
                    item: cd.to_int() as i32,
                    xp,
                    audience: if kind == "personalBook" {
                        CrewBookAudience::Personal
                    } else {
                        CrewBookAudience::Vehicle { nation }
                    },
                },
            },
        );
    }
    Ok(result)
}

impl GarageCatalog {
    pub(super) fn conversion_books(
        &self,
        nation: u8,
        mut xp: u32,
    ) -> Result<Vec<(i32, u32)>, ProgressionError> {
        if xp == 0 {
            return Ok(Vec::new());
        }
        [250_000, 100_000, 20_000]
            .into_iter()
            .map(|amount| {
                let (&book, _) = self
                    .crew_books
                    .iter()
                    .find(|(_, book)| {
                        book.training.audience
                            == (CrewBookAudience::Vehicle {
                                nation: Some(nation),
                            })
                            && book.training.xp == amount
                    })
                    .ok_or(ProgressionError::CatalogUnavailable)?;
                let count = xp / (amount + 1) + u32::from(amount == 20_000);
                xp %= amount + 1;
                Ok((book, count))
            })
            .collect()
    }
}

impl CrewBookVehicles for GarageCatalog {
    fn owned(&self, account: &AccountSnapshot, id: i64) -> Result<CrewVehicle, ProgressionError> {
        self.owned_crew_vehicle(account, id)
    }

    fn specialization_class(
        &self,
        member: &CrewMember,
    ) -> Result<Option<&'static str>, ProgressionError> {
        Ok(self.specialization_vehicle(member)?.class_tag)
    }
}
