# Accounts

The `wot-accounts` library publishes its operations through `wot_accounts::contract`.

The garage query contract publishes vehicle tiers and classes for Random Battle
matchmaking. Player Sessions uses the researchable vehicle catalog to select
bot tanks and requests a temporary stock loadout for each chosen model.

Accounts owns durable player identity, password hashes, player roles, dashboard sessions, balances, vehicle ownership,
integer preferences, tank/module research, vehicle purchases and sales, garage capacity, module installation, mounted equipment, consumables, directives, cosmetic ownership and outfits, loaded ammunition, shared depot stock and sales, crew and barracks, and account revisions. It publishes account views and garage projections to Player Sessions.

| Source | Responsibilities |
| --- | --- |
| `domain/` | Account snapshots, balances, owned vehicles and ammunition, progression, equipment, consumables, directives, depot sales, crew rosters, training, and registration validation. |
| `application/` | Repository ports, credential verification, paginated player listing, managed provisioning and self-service registration, snapshot queries and preferences. Plans ammunition, progression and grant changes, and commits garage changes against the expected revision. |
| [`offer_fulfillment/`](src/offer_fulfillment/) | Decides offer eligibility for listing and checkout, plans purchases, and adapts garage catalog facts to both operations. |
| `infrastructure/postgres.rs` | PostgreSQL adapter, coherent snapshot reads, atomic preference updates and revision-checked inventory transactions. |
| `infrastructure/directory.rs` | PostgreSQL adapter for the published player directory. |
| `infrastructure/players.rs` | PostgreSQL player directory pages and atomic creation with initial balances and starter garage provisioning. |
| `infrastructure/player_access.rs` | Role-aware account and session access, serialized role changes and session revocation. |
| `infrastructure/client/` | Anti-corruption layer mapping the [Game Resources catalog](../resources/) into garage rules and account/shop cache formats. These wire models are not account domain models. |

Player Administration checks the numeric ranges and slot limits of a saved
draft through `CustomBattleLoadout::values_in_range`. At launch Accounts
checks the same limits and validates the selections against the vehicle,
gun and crew before projecting the tank.

The battle loadout adapter uses Game Resources' stock armor meshes and shell
definitions when it projects the equipped vehicle's performance. Accounts
applies the player's equipment, crew and loadout modifiers. Its accuracy profile
combines the installed chassis movement and traverse coefficients with the
mounted gun's dispersion, aim time, turret traverse, recoil and damage factors.
Aim drives, sights and stabilizers use their equipped slot's resource values.
Smooth Ride and Snap Shot apply to hull movement and turret traverse
respectively, scaled by the trained perk's level and efficiency. When multiple
seats serve as gunner, Snap Shot uses their average training level. Accounts
also resolves each seasonal hull camouflage bonus, the equipped view-range and
concealment devices, and the per-seat vision perks used when crew are wounded.
For manual hydraulic siege vehicles it reads the fitted movement limits, mode
switch times and the client’s stationary-rotation flag.
[Equipped battle profile](src/infrastructure/client/battle_performance.rs) ·
[Stock combat catalog](../resources/src/catalog/combat_models.rs)

Runtime consumers import the context's [published contract](src/contract.rs).
Player Sessions can verify credentials to obtain the account ID before requesting
the opaque `AccountView` with its identity and revision accessors. The
[Garage contract](src/contract.rs) groups `GarageQueries` and
`GarageCommands`. Queries publish session projections, resource-backed Store
offers and dashboard inspections. Commands validate and commit garage changes
against the current revision. Store purchases and unkeyed player grants return a
`GarageCommit` outcome of committed, stale or rejected. A stale submission and
a concurrent revision change both produce the stale outcome. A settings write compares
submitted values with the stored preferences in one transaction. Repeating the same
values preserves the garage revision and any Store quote based on it.

For a grant with an operation ID, Accounts stores the target, grant and
committed revision in `accounts.grant_receipts` in the same transaction as the
garage change. A matching retry returns the original revision and a current
account view. Reusing the ID for another target or grant returns a conflict.
A committed currency grant publishes the selected currency and its new absolute
balance. Player Sessions translates that change into the native garage update.
A crew book, equipment or crew skin grant writes its depot stock and revision in
one conditional account-row update. Accounts publishes the item, absolute total
and accompanying garage statistics so Player Sessions can encode the native inventory update. The crew roster grants special recruits from a catalog profile and
ordered vehicle candidates. It enforces unique national recruit groups,
compatible specialization and barracks capacity. A Premium Account purchase updates
gold, the entitlement expiration and the revision in a single conditional
account-row update. A stale grant rolls back and the
gateway publishes a garage delta only for a committed revision. [Store](../store/README.md) verifies the
client's quote and passes the selected server offer for fulfillment. The
[purchase use case](src/offer_fulfillment/application.rs) checks the expected revision,
then asks its catalog for the facts used to decide eligibility. Once the offer
is eligible, the [catalog adapter](src/offer_fulfillment/infrastructure.rs) supplies
the rules for that purchase, such as a vehicle's stock loadout or a crew skin's
ownership limit. Garage applies those rules to the account snapshot. The
client adapter prepares the cache and delta before the conditional commit.
The [native progression planner](src/application/progression.rs) and
[admin grant planner](src/application/grants.rs) also use catalog facts and
domain rules to produce garage changes. Store listings and checkout apply the
same [offer eligibility rules](src/offer_fulfillment/domain.rs). Store supplies
its bond vehicle terms, crew skin prices and directive assortment to the [garage catalog builder](src/infrastructure/client/store_catalog.rs) at startup. The
[vehicle sale decision](src/domain/vehicle_sales.rs) settles vehicle proceeds,
demount fees, returned stock and crew disposition. The client adapter supplies
resource prices and loadouts, resolves descriptors and encodes the resulting
deltas and receipts. [Crew-book training](src/domain/crew_books.rs) checks
every targeted seat against the book audience, vehicle restrictions,
specialization and training capacity before applying XP and consuming stock.
[Crew conversion](src/domain/crew_conversion.rs) selects eligible barracks members,
returns their skins, and credits national books alongside their removal in the
same garage revision. The catalog resolves passport, seat-count and item facts.
The crew roster checks elite status when enabling accelerated training and
decides retraining eligibility, cost and skill efficiency from the seated and
target vehicle facts. On a change of primary qualification, the roster checks the
recruit's allowed roles and the vehicle facts before releasing the member's seat
and updating training. It also decides which members of a remembered crew can
return, using the target vehicle's seat roles and the crew locks on their
current vehicles. General progression proposals identify the acquired or
sold vehicle or the vehicle whose saved ammunition changed. PostgreSQL checks
retained ownership and applies the specified change under the account revision.
The [module rules](src/domain/modules.rs) distinguish a changed weapon from other
installations and an already-equipped module. A changed weapon returns its loaded
shells to the depot and starts with an empty layout for the new gun. Repeating an
installation preserves the garage revision when the loadout and outfits already
fit. The module research rules also supply the elite status shown in the garage.
The resource adapter supplies book definitions and vehicle facts.
Player Sessions delivers the committed
projection and receipt. Server composition creates these services through
the [PostgreSQL entry point](src/postgres.rs).

## Battle settlement

At admission, Player Sessions takes a [participation snapshot](src/application/garage/battle.rs)
for each owned Random Battle vehicle. It includes the account, vehicle, crew,
training mode, Premium Account expiry, directive and equipped repair rates.
When the battle ends, Player Sessions supplies the contributions and base
awards from Battles. Accounts decides the [payout](src/domain/battle.rs)
against the latest garage revision. Training reports carry zero awards and
expenses and preserve that revision.

* The account's Premium entitlement at arena creation adds 50% to credits
  and XP. Free XP starts at 5% of base Combat XP, rounded to the closest
  integer before the account bonus. The Courageous Resistance component
  rounds separately. [Replay 1544](../../docs/replay-samples/wotlytics-1544.wotreplay)
  records 690 ordinary XP and 413 achievement XP, giving 35 plus 21 Free XP
  before Premium. A vehicle's first eligible victory
  doubles the XP subtotals. The vehicle's `premiumVehicleXPFactor` adds a
  separate Combat XP bonus based on the subtotal before doubling. The roster
  applies [Crew XP and accelerated training](../../docs/crew.md#battle-xp-routing).
* The server uses the arena's UTC creation day for daily victories. The
  progression record keeps two days of winning vehicle types for rounds
  straddling midnight. Both full garage caches and progression diffs publish
  today's `multipliedXPVehs` set.
* [Vehicle service](src/domain/battle/service.rs) charges repairs against
  available credits, then resupplies ammunition and used kits from depot
  stock before buying replacements with credits. Unaffordable supplies
  leave the vehicle partially loaded. A used kit counts once per battle.
  Consumables and directives honor the vehicle's auto-resupply flags.
  Directive purchases use the catalog's credits or bonds price.
* Players can return to the garage before their battle ends. If they
  unload an item or sell the vehicle, service still consumes the supplies
  used in battle from the Depot. For missing stock it charges the normal
  replacement cost when affordable. This preserves the new loadout and
  never reinstalls an item on a sold vehicle.
* [Catalog projection](src/infrastructure/client/module_defs.rs) reads
  `repairCost` from the hull's vehicle definition and the mounted modules.
  The server rounds the total up to whole credits and caps module HP loss at
  the difference between full and regenerated HP. The reference client's
  [maximum repair calculation](../../docs/references/wot-src/sources/res/scripts/common/items/vehicles.py)
  and [device cap](../../docs/references/wot-src/sources/res/scripts/common/items/components/shared_components.py)
  support these components. Rounding and the treatment of repaired modules
  are inferred. For [replay 1344](../../docs/replay-samples/wotlytics-1344.wotreplay),
  908 HP at 9 credits plus two 50 HP track repairs at 7.5 would match
  8,922 credits. The total alone cannot identify the damaged modules.

The [transaction](src/infrastructure/postgres/battle_reports.rs) saves the
per-account report and garage changes under a unique account and arena pair.
A concurrent revision change rolls back the report and triggers a new plan.
Stale revisions and transient PostgreSQL failures share a limit of four
attempts. Connection errors, pool timeouts, serialization failures
and deadlocks use a short increasing delay before retrying. Other failures
stop immediately. If a commit succeeded but the connection failed before
confirmation, a retry returns the saved report and the latest garage snapshot
so Player Sessions can refresh a stale session without a second award.

The latest 50 reports retain their details and notifications.
Older rows retain the key for duplicate
detection. Each read and acknowledgement requires both the account and arena
IDs. The garage can retrieve up to 10 unread notifications at a time.
Acknowledgement leaves the details available.

## Persistence

Accounts owns the `accounts` PostgreSQL schema and its
[embedded migrations](src/infrastructure/migrations/). It owns identity and Garage
in this deployment and keeps initial garage provisioning atomic with account
creation. New accounts start with 200,000 credits, 500 gold and zero bonds.
A saved account requires a complete progression record and crew roster.
Every owned vehicle has a saved ammunition layout, including vehicles bought
without shells. Catalog adapters translate the resource bundle and current
client formats.

| Term | Meaning |
| --- | --- |
| Account | A durable identity selected by a unique, case-sensitive sign-in name (an email for self-registered players). |
| Player role | The account's Player or Administrator access level. |
| Dashboard session | A 60-day panel credential bound to the account's role at issuance and backed by a revocable PostgreSQL record. |
| Starter garage | Tier I regular tech tree tanks with stock modules, ammunition, and trained crew. |
| Owned vehicle | A stable inventory ID and catalog key attached to one account. |
| Catalog key | A resource identifier such as `usa:A01_T1_Cunningham`. |
| Snapshot | A coherent read of an account and its vehicle ownership. |
| Revision | Monotonically increasing version changed with persisted preferences, research or inventory. |
| Cosmetic ownership | Total copies of an exterior item, including applied copies. Stat trackers are bound to a vehicle type. |
| Outfit | Vehicle appearance for a season, including styles, camouflage, projected decals, inscriptions and effects. |
| Special recruit | Crew member granted to the barracks from a national premium passport group. |
| Locked style | A catalog-defined outfit supplied with its vehicle in garage and battle projections. |
| Shell layout | Ordered compatible shell/count pairs loaded on one vehicle. |
| Depot stock | Shared unmounted shells, modules, equipment, directives and consumables. Sales debit these counts and credit the account in the same revision. |
| Equipment components | Balance used for paid demounting of level 2 and 3 Experimental equipment. The client calls it `equipCoin`. |
| Ammunition proposal | Validated next snapshot and purchase receipt, committed against its source revision. |
| Garage projection | Compressed Python cache derived from a snapshot and client definitions. |
| Battle participation | Captured garage facts identifying the vehicle and crew eligible for a Random Battle payout. |
| Battle payout | Gross awards, per-member XP and actual service expenses for one participant. |
| Battle report | An account's encoded detail and notification payloads for a completed arena. |
| Battle vehicle | An owned or custom loadout projected for battle with the encoded descriptor, seasonal outfits, health, crew size, loaded ammunition, and performance from the equipped modules and supported mobility modifiers. Performance includes mounted wheel centres, widths and radii, shell ballistics, explosive and stun definitions, armor meshes, equipped turret bounds, engine compartment anchors, device health, and ramming modifiers from Spall Liner, Controlled Impact and battle-only loadout overrides. Controlled Impact supplies independent hull and suspension damage factors. |
| Admin battle readiness | An owned catalog vehicle must be eligible for battle and have an active crew member in every seat. |
| Custom battle loadout | An in-memory catalog tank for one player or bot in a single battle with stock modules by default, compatible module changes, optional equipment and consumables, per-seat perks and perk efficiency, an HP override, and configurable ammunition. |
| Owned battle loadout | The equipped garage vehicle with optional per-battle edits. The projection retains the saved outfits, directive, and unedited loadout and crew values. |
| Training vehicle descriptor | Compact descriptor for the Training Room roster. A player vehicle uses its owned loadout. The observer uses the stock descriptor from the resource bundle. |
| Research | An account-wide tank or module unlock bought with vehicle XP and free XP. |
| Vehicle purchase | An atomic debit and permanent ownership grant, with optional crew, ammunition and consumables. |
| Player grant | An operator-authorized addition of currency, cosmetics, crew books, Bounty and Experimental Equipment, or a permanent tank with stock modules, ammunition and basic crew, committed as an account revision. |
| Garage slot | One unit of total vehicle capacity. A slot purchase adds one unit and charges the shop price in the same revision. |
| Vehicle sale | An atomic ownership removal that settles the vehicle and fitting value, returns retained fittings to the Depot, and transfers or dismisses its crew. |
| Module loadout | The six module descriptors installed on an owned tank. |
| Store offer | A selected item, vehicle or Premium Account package with its server-owned price in credits, gold or bonds. |
| Premium Account | WoT entitlement active until an account’s persisted UTC expiration. A purchase extends any remaining time. |
| Equipment layout | The ordered optional devices mounted on an owned tank. |
| Consumable layout | Ordered regular consumables mounted on a vehicle, with an independent auto-resupply preference. |
| Directive slot | A mounted crew or equipment directive and its vehicle-specific auto-resupply preference. |
| Research step | A resource-ordered XP cost, target and prerequisite set. |
| Elite vehicle | A vehicle whose research requirements are met. Some vehicles earn this status through a vehicle skill tree. |
| Crew member | A persistent inventory ID with a passport, qualification, specialization and training. |
| Seat | A vehicle inventory ID and crew slot. Each member occupies at most one seat. |
| Berth | Capacity for one active crew member without a seat. |
| Specialization | The vehicle type a member is trained for. |
| Perk | A selected crew competency with progress based on crew XP. |

Stock modules are derived from the extracted vehicle definitions. The starter
garage includes the recruits assigned to each starting tank. The
[crew guide](../../docs/crew.md) describes roster persistence and native operations.
Module research, depot counts and changed loadouts are durable; see
[module progression](../../docs/modules.md) and [tank purchases and sales](../../docs/vehicles.md).
Loaded shells and depot stock persist across sessions. See [garage ammunition](../../docs/ammunition.md) for the use case,
wire evidence and limits. [Garage equipment](../../docs/equipment.md) records
equipment purchasing, mounting and removal. [Garage consumables](../../docs/consumables.md) covers regular consumable stock, slot changes and combined Auto Fill. [Garage directives](../../docs/directives.md)
describes purchases, mounting and auto-resupply settings. The [Garage camouflage](../../docs/camouflage.md) describes stock, seasonal outfits and
pricing. The [Garage Depot](../../docs/depot.md)
records sale pricing, stock validation and cache updates. User balances and
ownership come from PostgreSQL. The native garage projection supplies the empty
tables the client expects for unsupported account features. See [server behavior](../../docs/server.md).

The published `PlayerDirectory` resolves numeric account IDs and display names
for Social. Server composition shares one PostgreSQL pool. Each repository uses
its own schema and Social holds account IDs as scalar values.

[Player Administration](../player-administration/README.md) consumes `PlayerAccess` through the public
context entry point. It receives account IDs, logins, display names and roles. Account
creation hashes the password with Argon2id and commits the identity and starter
garage in one PostgreSQL transaction. Bootstrap authorizes first-admin creation
only in an empty database. The role transaction rechecks the actor, prevents
self-role changes, and revokes sessions on demotion.
Player Administration reads garage projections, custom battle loadout options and grant catalogs, including styles, crew skins and
special recruits. Player Sessions uses the same revision-checked progression transaction for
player grants, garage purchases and
[Store checkout](../../docs/store.md).

Accounts emits application, domain decision, catalog and repository spans.
Repository queries and transaction boundaries use the shared database tracing
adapter with complete parameterized SQL and error status. Catalog work retains
the caller's parent across blocking tasks. See the
[telemetry contract](../../docs/telemetry.md).
