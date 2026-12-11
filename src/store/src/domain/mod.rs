pub(crate) mod bond_vehicles;

pub const CATALOG_TERMS: wot_accounts::contract::StoreCatalogTerms =
    wot_accounts::contract::StoreCatalogTerms {
        bond_vehicles: bond_vehicles::BOND_VEHICLES,
        crew_skin_gold_price,
    };

fn crew_skin_gold_price(id: u16) -> Option<u32> {
    matches!(id, 2..=4 | 7 | 101..=116 | 120..=124).then_some(200)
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
