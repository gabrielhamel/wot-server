# Store

The Store is available from the in-game garage and the player web dashboard.
It combines client prices with selected offers from the
[EU Store catalog](store-eu-catalog.md).
The game HUD and the dashboard’s **My garage** tab display account balances.
The Store displays each offer’s price, stock, and purchase eligibility.

The [Store context](../src/store/README.md) publishes both HTTP adapters and
owns the bond vehicle assortment, its prices, quote matching and checkout outcomes. Its HTTP adapters
translate those outcomes into status codes and messages. Resources and account
ownership determine the available offers through Accounts' Garage contract.
The dashboard authorizes its own session, and its catalog reads go directly
to Accounts. Player Sessions verifies in-game Store tokens and coordinates
checkout for both channels with live garage writes. Accounts plans the purchase
against catalog facts and commits it atomically against the submitted revision.

Both Store views use horizontal tabs to group offers. The embedded game page
shows the catalog and checkout, and its controls stay on the shop page. On the
web, the Store sits inside the dashboard’s **Store** tab.

| Group | Offers |
| --- | --- |
| WoT Premium Account | 1, 3, 7, 14, 30, 90, 180 and 360 days for gold |
| Vehicles | Regular gold vehicles and Collectors’ vehicles |
| Exterior | 2D styles, 3D styles and crew skins |
| Service | Standard equipment, consumables and crew directives |
| Items for Bonds | Vehicles, improved equipment, equipment directives and styles |

See [Missing Store features](store-missing-features.md) for unsupported offers,
account products, and features outside the current scope.

## Catalog provenance

The resource bundle contains each nation’s `list.xml`, the Tech Tree nodes,
and regular service definitions. The Store selects Collectors’ vehicles by
the `collectorVehicle` tag, the resource credit price, and garage eligibility.
The observed fixture supplies 91 Collectors’ offers after the price filter
excludes the zero-credit Medium I. The highest researched Tech Tree tier in
each nation gates that nation’s Collectors’ offers. The server projects the
same maximum into the native garage cache. Buying or
receiving a premium, reward or Collectors’ vehicle does not advance that maximum.

The Premium vehicles tab uses gold prices from the client’s vehicle definitions.
Store vehicle offers in gold or credits require a price above 100 in the offer’s
currency. An independently priced bond offer can still appear, as with the
113 Beijing Opera.
For vehicles tagged `private` or `testTank`, every Store offer requires a
defined price above 100 gold or 100 credits in the vehicle definition. This
also applies to vehicles with a mapped bond offer. Eligible variants priced
at 100 or less, or with a missing price, can still be granted through the admin
dashboard.
The `notInShop` flag governs native Tech Tree purchases.
The [Store bond assortment](../src/store/src/domain/bond_vehicles.rs) sets the
display name and price in bonds. At startup, Accounts resolves the supplied
vehicle keys against sellable vehicles in the resource bundle. A vehicle may have a gold offer and a
bond offer. Checkout identifies the offer by item and currency, and buying
either offer updates both cards to show that the vehicle is in the garage.

The server also uses client prices for standard and improved equipment,
consumables and directives. Store chooses which crew directives to list for credits
and which equipment directives to list for bonds. The native garage uses the Accounts
directive catalog. The Improved Equipment section includes eligible
`deluxe` items with positive bond prices even when their bundle entry is hidden
by `notInShop`. Checkout adds one copy to the depot and debits bonds in the
same account revision.
Store supplies its 200-gold offers for selected crew skins when Accounts builds
the catalog. The native garage keeps the resource price. The Store adds other EU
skins with a positive catalog price in credits, gold or bonds. It honors
item and price-group `notInShop` flags and region restrictions. Styles use
the mapped Bond Shop offers. The extractor brings over `artefacts.mo`,
`crew_skins.mo` and the British `gb_vehicles.mo` for localized display names.
When a translation is missing, the Store uses a descriptive name from the
item definition or the offer mapping.

Vehicle purchases require a free garage slot and add the stock vehicle.
Crew and ammunition can be acquired through the garage. Style purchases add
stock to the customization inventory. A style carries the client-defined
vehicle filter and can be applied to the common outfit of a compatible vehicle.
The server retains the client style descriptor and the client renders the
style from its local resources.

### Event cosmetics and recruits

The admin panel can grant selectable 2D and 3D styles and EU crew skins through the
same transaction used for other garage grants. An item's native shop
visibility does not affect grant eligibility. The account keeps total
ownership and the server checks catalog limits before adding copies.
Selectable styles retain their vehicle filters. The grant picker appends
compatible tank names to 3D styles and to 2D styles with explicit tank lists.
Other 2D styles show nation and tier restrictions where available. Styles
with the same remaining label get a variant number. A style integrated into a
vehicle through `lockedOnVehicle` is delivered with the vehicle.

These examples were verified in `scripts.pkg` from the installed EU client on
2026-11-23 (`v.2.4.1.1 #993`, executable SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`).

- Proserpina (`506`) is a [Tour of Duty clan reward](https://worldoftanks.eu/en/wot-1-24-1/).
  The client defines the style for the Carro da Combattimento 45 t, with a
  one-copy limit and a `notInShop` price group. It is available as an admin grant.
- Birthday Skill4ltu (`197`) is an equippable crew skin distributed through
  [Twitch Drops](https://worldoftanks.eu/en/news/general-news/wot-16-anniversary-august-2026/).
  Its `rareSkin` price group sets a price of 50,000 credits. This price is used
  by the Store and the native purchase handler.
- [Girls und Panzer characters](https://worldoftanks.eu/en/news/general-news/girls-und-panzer-october-2026/)
  such as Miho Nishizumi are special recruits. Admin grants use the
  [barracks workflow](crew.md#special-recruits).

The sampled bundle contains 989 selectable 2D styles and 268 selectable 3D
styles. Its other entries include 124 hidden 2D styles, three built-in 2D
styles and 40 built-in 3D styles. All 308 3D styles use a native price group marked `notInShop`. The separate web
Bond Shop mapping can still offer styles from those groups.

| Field or tag | Meaning |
| --- | --- |
| `notInShop` | Native shop exclusion on the item or its price group. |
| `hiddenInUI` | Hides the style in the native UI. |
| `lockedOnVehicle` | Style integrated into a vehicle. |
| `c11n2D`, `c11n3D` | Identifies a 2D or 3D style. |
| `progression_required` | Marks a style with customization gated by progression. |
| `styleProgression` | Defines levels for the style. |
| `progression_rewind_enabled` | Marks progression that offers a return to an earlier level. |
| `styleSerialNumber` | Identifies a style that can display a serial number. |
| `addNationalEmblem` | Requests the vehicle's national emblem. |
| `NY_style`, `Kursk_battle`, `winter_hunt` | Holiday or event categories. |
| `sabatonArenaMusic`, `offspringArenaMusic` | Music tags associated with Sabaton and The Offspring. |
| `vehicleFilter`, `maxNumber` | Vehicle compatibility and total copies allowed. |

Style grants add owned stock. Progression updates and serial-number
assignment are still pending.

## WoT Premium Account

Checkout debits gold and persists the expiration timestamp in the same
revision as the purchase. Each package adds days to the later of the active
expiration time and the current server time. Each day is 86,400 seconds.
The checkout decision needs only the account, package and time. PostgreSQL
updates the gold balance, expiration and revision together if the expected
revision still matches.
The native garage purchase command (`CMD_PREMIUM`, command 204 with arena
ID 0) and the browser checkout use the same package table and purchase rule.
The account cache and live account update both use the top-level `premium`
dictionary, with `PREMIUM_TYPE.PLUS` (2) as the active mask and expiry key.
The gateway sends an inactive update on expiry while the garage is connected.
The browser derives the active display from the returned timestamp.

[Random Battle settlement](../src/accounts/README.md#battle-settlement)
uses the entitlement at arena creation to apply the credit and XP bonuses.
The selectable additional XP bonus, premium missions and credit reserve
remain unimplemented.

## Player dashboard

Sign in with your player account at `/dashboard/` and select **Store**. You can
shop while the game is closed. Select **My garage** to see current balances
and owned tanks. If your game garage is connected, the gateway publishes the
purchase to it. Otherwise, the next garage sync reads the committed purchase.

The dashboard tab is available when both the admin dashboard and Store are enabled.
It uses the dashboard session cookie to authorize
`GET /api/admin/me/shop/catalog` and `POST /api/admin/me/shop/orders` for the
signed-in account. Orders require the `X-Wot-Admin: 1` write header and use
the same quote, revision, eligibility and checkout rules as the in-game Store.

## Local preview

For frontend development, run `npm run dev` from the repository root and
open `/shop/` on the URL Vite prints. The [mock API](admin.md#frontend-development)
supplies a demo session and supports purchases against an in-memory balance.
For the dashboard Store, open `/dashboard/`, sign out of the demo administrator,
and sign in as `commander@example.test` with `demo-player`.

## Configuration

The server embeds the Store UI at build time. For local game clients it
advertises the HTTP listener on loopback when available. For LAN game clients
it uses the listener's private IPv4 address, choosing the interface that
routes back to the client when listening on all interfaces. It uses the
actual HTTP port selected by `--web-bind`. The client opens `/shop/` and sends
requests to `/api/shop/`.

Use `--store-origin` to override the advertised address for every client.
For example, a server behind a proxy or Docker port mapping may need an
explicit origin that players can reach. Internet clients need a reachable HTTPS
origin. Route `/shop`, `/shop/*`, `/assets/*` and `/api/shop/*` through the
TLS reverse proxy. The client receives the origin when it connects.

Pass `--disable-store` to disable the Store, or `--disable-admin` to run the
Store independently of the dashboard.

## Client and checkout protocol

In the pinned decompiled client, `ShopView` loads the URL resolved by
`shop_helpers.getShopURL` from `lobbyContext.getServerSettings().shop.hostUrl`.
`WebView` opens it using `BrowserController.load`, which expands URL macros
and can append browser parameters. These sources live under
`sources/res/scripts/client/` in [the client reference](references/README.md),
in `gui/Scaleform/daapi/view/lobby/store/browser/`,
`gui/Scaleform/daapi/view/lobby/shared/web_view.py`, and
`gui/game_control/BrowserController.py`. The server supplies `shop.hostUrl` in
`Account.initialServerSettings`. The catalog in this page is distinct from
the Account shop-price cache requested by command 300. Both derive service item
prices from the same resource definitions and share the Premium Account
package table. The client research fixture
reported EU `v.2.4.1.1 #993`, launcher executable SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`
and `win64/WorldOfTanks.exe` SHA-256
`58325ded3e2db7134638971e33de1eab09737f8b66401554d9723a2bf246bb11`.
Its vehicle definitions in `scripts.pkg` priced all 22 `testTank` entries
at 100 gold each, including Object 703–II (100). None of the credit-priced
entries tagged `private` or `testTank` carried the `collectorVehicle` tag.

The compiled client also reads `Account.initialServerSettings.igbWhitelist`
before the browser opens. When Store is enabled, the server sets `isEnabled`
to true and sends the configured hostname or IP as a single exact entry in
the Python `set` named `defaultWhitelist`. The client has no remote allowlist
URL to fetch for this server. In the installed executable above, the settings
reader at RVA `0x232fe70` reads these keys and checks `PySet_Type` before
iterating the entries. Without the host entry, the game log showed HTTP 418
for the embedded Store while the same URL returned HTTP 200 from the server
in an ordinary HTTP client.

The authenticated garage receives a random token as a URL fragment for the
Store page. URL fragments stay in the client. The page sends the token in the
`Authorization` header for same-origin requests. Gateway lookups require a
synchronized live garage session. The token has no separate time limit. It
belongs to the game session. During battle, the gateway rejects Store requests
with that token. After the player returns and synchronizes the garage cache,
the gateway accepts the same token again and sends the same Store URL in the
new Account entity. This lets the embedded browser reuse an already-open Store
page. Disconnecting or replacing the game session invalidates the token. The
web dashboard uses its own 60-day session cookie.
Redact authorization headers when logging proxy traffic. The game may log
its Store URL locally, including the fragment. Disconnect before sharing game
logs to invalidate the token.

- `GET /api/shop/catalog` returns offers with their categories, prices,
  eligibility and Depot quantities, the active Premium Account expiration,
  and the account revision.
- `POST /api/shop/orders` accepts an offer item ID, a `price` object
  with `currency` and `amount`, and the displayed account `revision` as
  a decimal string. The gateway holds the account’s write slot and reloads
  its persisted snapshot. Store verifies the quote against the published offer.
  Accounts checks the submitted revision, then evaluates the same Garage
  eligibility rule used for the listing. An owned vehicle takes precedence
  over research, capacity or insufficient funds and returns HTTP 422.
  PostgreSQL commits the debit, entitlement or inventory change and next
  revision in one transaction.
- HTTP 409 means the quote or account revision changed. This includes replaying
  a committed order and losing a revision race while committing. Reload the
  catalog and review the current price, ownership and revision before ordering.
  A busy HTTP 503 means the gateway could not reserve capacity for the write.
  Retry after contention clears. An unavailable HTTP 503 means the gateway
  could not return a result. If its result is uncertain, check the catalog
  before retrying.
- A successful checkout returns the updated catalog. If the synced garage's
  base revision differs or the gateway cannot queue the committed diff, the
  gateway disconnects that session. Reconnect to load the purchase and balances.

## Purchase feedback

The selected purchase button shows a spinner for at least 350 ms while
checkout completes. After a successful checkout, the page sends a
`notification` command to the embedded browser’s `jsHostQuery` bridge.
The native client uses its purchase notification type for credits, gold
or bonds. Ordinary browsers update the offer state, and checkout failures
display an error on the page.

The fixture’s CEF subprocess and browser process expose `jsHostQuery`.
In the client reference, the Store registers `NotificationWebApi` in
`gui/Scaleform/daapi/view/lobby/store/browser/web_handlers.py`.
`web/web_client_api/ui/notification.py` routes the command through
`SystemMessages.pushMessage` to the native service channel.

## Verification

The PostgreSQL integration test
`store_purchase_updates_the_garage_and_rejects_replay` checks bootstrap,
authorization, stale and concurrent orders, insufficient funds, the
Collectors’ tier gate, credit and bond purchases including Birthday Skill4ltu,
style compatibility,
Premium Account activation, extension and live expiry, native purchase,
reconnect persistence, and exported W3C parent and SQL/garage delivery
ancestry. The `exports_admin_http_access_lifecycle` test checks a dashboard
purchase while the game is disconnected, session and write-header enforcement,
account isolation, replay rejection, persisted balances and trace ancestry. It
also checks admin authorization, persistence and success and rejection traces
for the style, skin and recruit grants. The live garage grant test checks the inventory diff
for Proserpina, Birthday Skill4ltu and Miho Nishizumi, plus fitting Proserpina and the 2D Veteran style on the Carro and
rejecting Proserpina on an incompatible tank.
The garage and training battle integration test checks that the original
Store token opens the catalog before battle, receives HTTP 401 in the arena,
and opens the catalog again after the garage synchronizes. It verifies the
exported HTTP parent context and authorization outcome for each request.
The browser suite exercises both Store entry points with MSW.

For real-client verification, open the Store from the garage, buy a Depot
item and confirm the stock and HUD balance. Buy Premium Account time and
check the garage account status before and after reconnecting. Buy a style
for a vehicle in the garage and apply it in Exterior. Open the Store before
a training battle, return to the garage and open the Store again.
