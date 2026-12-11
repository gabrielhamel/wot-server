# Store

Store serves the same catalog and checkout workflow to the in-game browser and
the player dashboard. It resolves the item and currency against the server's
published offers and checks the quoted price. At startup Store supplies its bond vehicle assortment,
display names and prices, a 200-gold price for its curated crew skins, and the IDs
of the crew and equipment directives it lists. Accounts reads directive prices from game resources.
Other eligible skins use their resource prices. Accounts resolves localized names,
EU eligibility, native garage prices and ownership limits, then fulfills the selected
offer in an atomic garage transaction against the submitted revision.

Player Sessions publishes garage token verification and coordinates checkout
with other garage writes. Player Administration authenticates dashboard
sessions and supplies its HTTP transport to the shared Store view. Dashboard
catalog reads go directly to Accounts for the persisted garage snapshot.
Store owns no persistent state.

| Layer | Responsibilities |
| --- | --- |
| `domain/` | Own bond vehicle offers, curated crew skin prices and the directive assortment. Match a quote by item, currency and amount. Distinguish an unavailable item from a stale quote. |
| `application/` | Own checkout inputs and outcomes, adapt Accounts offers and Player Sessions access to the Store workflow, and project the updated catalog from the committed account. |
| `presentation/store/` | Extract HTTP inputs, map checkout outcomes to HTTP status and messages, and render the shared storefront components. |
| `infrastructure/` | Browser HTTP transport and native purchase notifications. |

[The Rust contract](src/lib.rs) publishes the Store service and routers. The
[web entry point](src/web.ts) publishes the standalone and embedded views and
the transport interface. See the [Store guide](../../docs/store.md) for offers,
configuration and the HTTP contract.

| Term | Meaning |
| --- | --- |
| Offer | An item or Premium Account package advertised at a server-owned price. |
| Quote | The expected item, price and account revision submitted at checkout. |
| Checkout | Resolve a quote, fulfill the selected offer, and return the updated catalog. |
| Catalog | The current offers with stock and availability for one player. |
