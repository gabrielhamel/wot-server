pub(crate) mod bond_vehicles;

use wot_accounts::contract::{StoreCategory, StorePrice};

pub(crate) fn crew_skin_gold_price(id: u16) -> Option<u32> {
    matches!(id, 2..=4 | 7 | 101..=116 | 120..=124).then_some(200)
}

pub(crate) fn directive_category(id: u16, price: StorePrice) -> Option<StoreCategory> {
    match (id, price) {
        (103..=108, StorePrice::Bonds(_)) => Some(StoreCategory::EquipmentDirectives),
        (109..=113 | 115..=116 | 205..=206, StorePrice::Credits(_)) => {
            Some(StoreCategory::CrewDirectives)
        }
        _ => None,
    }
}

pub(crate) struct Quote {
    pub item: i32,
    pub currency: &'static str,
    pub amount: i64,
}

pub(crate) enum QuoteRejection {
    Unavailable,
    Stale,
}

impl Quote {
    pub fn resolve<Offer>(
        &self,
        offers: impl Iterator<Item = (Quote, Offer)>,
    ) -> Result<Offer, QuoteRejection> {
        let mut matching_item = offers.filter(|(quote, _)| quote.item == self.item);
        let first = matching_item.next().ok_or(QuoteRejection::Unavailable)?;
        std::iter::once(first)
            .chain(matching_item)
            .find(|(quote, _)| quote.currency == self.currency)
            .filter(|(quote, _)| quote.amount == self.amount)
            .map(|(_, offer)| offer)
            .ok_or(QuoteRejection::Stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markets_only_the_selected_directives_in_their_catalog_currency() {
        for id in 103..=108 {
            assert_eq!(
                directive_category(id, StorePrice::Bonds(8)),
                Some(StoreCategory::EquipmentDirectives)
            );
            assert_eq!(directive_category(id, StorePrice::Credits(20_000)), None);
        }
        for id in [109, 110, 111, 112, 113, 115, 116, 205, 206] {
            assert_eq!(
                directive_category(id, StorePrice::Credits(20_000)),
                Some(StoreCategory::CrewDirectives)
            );
            assert_eq!(directive_category(id, StorePrice::Bonds(8)), None);
        }
        for id in [0, 102, 114, 117, 204, 207, u16::MAX] {
            assert_eq!(directive_category(id, StorePrice::Credits(20_000)), None);
            assert_eq!(directive_category(id, StorePrice::Bonds(8)), None);
        }
    }

    fn quote(item: i32, currency: &'static str, amount: i64) -> Quote {
        Quote {
            item,
            currency,
            amount,
        }
    }

    #[test]
    fn selects_the_offer_for_the_quoted_currency_and_item() {
        let offers = [
            (quote(1, "gold", 50), "other item"),
            (quote(2, "credits", 50), "other currency"),
            (quote(2, "gold", 50), "matching offer"),
        ];
        assert!(matches!(
            quote(2, "gold", 50).resolve(offers.into_iter()),
            Ok("matching offer")
        ));
    }

    #[test]
    fn distinguishes_an_unavailable_item_from_a_stale_quote() {
        let offers = || {
            [
                (quote(1, "gold", 100), "current price"),
                (quote(1, "gold", 50), "later price"),
            ]
            .into_iter()
        };
        assert!(matches!(
            quote(2, "gold", 50).resolve(offers()),
            Err(QuoteRejection::Unavailable)
        ));
        assert!(matches!(
            quote(1, "credits", 100).resolve(offers()),
            Err(QuoteRejection::Stale)
        ));
        assert!(matches!(
            quote(1, "gold", 50).resolve(offers()),
            Err(QuoteRejection::Stale)
        ));
    }
}
