# Garage crew and barracks

The account owns individual crew members. Each member has a stable inventory ID,
nation, qualification, vehicle specialization, passport, skill-efficiency XP,
major and bonus perks, unspent XP and an optional vehicle seat and skin. An active
member without a seat occupies one barracks berth. An empty seat is represented by
`None` in the vehicle's crew list, preserving slot indices for multi-role crews.

## Garage operations

- Hire into the barracks or hire directly into an owned vehicle slot. The server
  validates the requested qualification against the vehicle definition. Vehicle
  purchases can also create and seat their crew in the purchase transaction.
- Transfer, replace or unload crew. A seat accepts the corresponding primary
  qualification and nation. A member can occupy one seat at a time. Returning a
  crew restores eligible members to their remembered slots. Dismissed members,
  members with the wrong role and members in locked crews are skipped. The
  command reports that the crew is unavailable if nobody qualifies. The vehicle's
  auto-return preference is persisted for the client's automatic return workflow.
- Buy barracks berths in packs of 16. The shop advertises 300 gold per paid pack.
  An account can hold up to 2,048 berths and 8,192 crew records including dismissed
  crew. The remaining record capacity is advertised for free recruitment.
- Dismiss and restore crew. Dismissed members release their seats and berths, and
  worn skins return to stock. Up to 100 dismissed members are recoverable for 32
  days. The first two days are free, then restoration costs 60,000 credits.
- Retrain for another vehicle of the same nation or change primary qualification.
  The crew roster checks the current seat lock, the recruit's allowed roles,
  and the target vehicle's nation, crew lock and primary roles. A change of
  qualification releases the seat, preserves compatible major perks, refunds
  XP from removed perks, clears bonus perks, and records the target vehicle
  for retraining.
  Repeating an eligible qualification preserves the current seat and training.
  Retraining uses the shop course, discounts based on full perks, and the
  advertised skill-efficiency values.
- Convert free XP to crew XP at the advertised 1-to-5 rate. Choose major perks and
  eligible secondary-role bonus perks. Major perk selection can end with a perk
  at 0% when XP runs out. Each earlier major perk must reach 100% before the next
  can be selected. Bonus perk slots unlock at zero, two and four full major
  perks. The client derives bonus perk levels from major perk progress, so
  with exactly two full major perks a member can select the 100% and 0%
  bonus perks in the same command. Reset perks with the advertised credit,
  gold or free courses and their corresponding XP refunds.
- Toggle Accelerate Crew Training per owned Elite vehicle. Elite status is
  projected from the installed vehicle's research steps and the account's
  unlocks, including stock unlocks. Vehicles that earn Elite status through a
  vehicle skill tree remain outside this rule until that progression exists.
  The toggle preserves any Combat XP already saved on the vehicle.
- Buy and sell crew books through the shop and depot. An administrator can
  [grant any catalog crew book](admin.md#grants). Applying a crew-wide book
  requires a full, trained crew and the book's nation where specified. Personal
  books target an individual. XP and prices are read from installed resources.
- Change an ordinary recruit's name and portrait using the nation's available
  passport groups. Owned crew skins can be equipped and removed. Catalog skins
  with an available price can be acquired through the generic buy-item command.
- Convert undertrained standard crew in the barracks to national crew books.
  The [crew conversion decision](../src/accounts/src/domain/crew_conversion.rs)
  accepts active, unseated members with a standard national passport and fewer
  than 210,060 skill XP. Each contributes their skill XP divided by their
  specialization vehicle's seat count, rounded down individually. For a positive
  national total the client preview divides the remainder by 250,001, 100,001
  and 20,001 in order and adds one booklet. Zero earns no books. The same
  garage change removes the converted members and returns their equipped skins.

New recruits are fully qualified. Recruitment price indices 0, 1 and 2
select free recruitment, 20,000 credits and 200 gold respectively. These
prices apply to both individual hires and vehicle purchases.
The [crew roster](../src/accounts/src/domain/crew.rs) decides retraining eligibility,
price and efficiency using the current seat and target vehicle facts supplied
by the resource catalog. It debits the account and updates specialization together.
The three courses have distinct effects when used for retraining.

## Persistence and wire contract

Accounts saves the starter crew and its ID counter in the `crew_roster` JSONB
column of `accounts.accounts` when creating the player. Each member has explicit
seat, dismissal, role change and skin fields. Unset values are stored as
`null`. A tank bought without crew has no members assigned to it.
Returning, dismissing or converting members leaves their historical inventory
IDs reserved.

The server proposes the next snapshot, builds the client diff, and checks the
source revision when committing the roster, balances, depot stock and any new
ownership row. An invalid request or a stale revision cannot spend currency,
apply XP or change a seat. The gateway queues up to 32 pending crew requests per
session while a crew write is running. Each request commits separately in arrival
order. Native group metadata can accompany those requests.

| Command | ID | Arguments after the command header |
| --- | --- | --- |
| Assign or unload | 105 | `[vehicleInvID, slot, tankmanInvID, groupID, groupSize]`. Member `-1` unloads, with slot `-1` for the whole crew. |
| Accelerate Crew Training | 107 | `vehicleInvID, 1, enabled, source` |
| Auto-return preference | 107 | `vehicleInvID, 512, enabled, source` |
| Learn perk or perks | 151, 156 | `tankmanInvID, utilization, perkID` or `[tankmanInvID, utilization, ...perkIDs]` |
| Reset perks | 152 | `shopRev, tankmanInvID, course` |
| Retrain | 153 | `[shopRev, tankmanInvID, course, vehicleCD, groupID, groupSize]` |
| Passport | 154 | `[shopRev, tankmanInvID, premium, sex, firstNameGroup, firstName, lastNameGroup, lastName, portraitGroup, portrait]` |
| Convert free XP | 155 | `[shopRev, tankmanInvID, freeXP, groupID, groupSize]` |
| Return crew | 157 | `vehicleInvID, 0, 0` |
| Change qualification | 158 | `[shopRev, tankmanInvID, role, vehicleCD, groupID, groupSize]` |
| Equip or remove skin | 160, 161 | `tankmanInvID, skinID, 0` or `tankmanInvID, 0, 0` |
| Use crew book | 162 | `[bookCD, count, vehicleInvID, tankmanInvID, groupID, groupSize]`. Unused target is `-1`. |
| Convert undertrained crew | 165 | `0` |
| Buy berth packs | 206 | `shopRev, packCount, 0` |
| Hire | 303 | `shopRev, vehicleCD, role, course` |
| Dismiss | 306 | `tankmanInvID, 0, 0` |
| Hire and seat | 309 | `shopRev, vehicleInvID, slot, course` |
| Restore | 10015 | `[tankmanInvID, groupID, groupSize]` |

Vehicle inventory includes `crew`, `lastCrew` and `settings`. Accelerated
training uses mask `0x01` in `settings`. The enabled vehicle inventory IDs are saved
in the crew roster under `accelerated_training`. The set starts empty.
Repeating the same setting succeeds without creating another revision. The
roster allows enabling this setting on elite vehicles and disabling it on any owned
vehicle. The client uses
`stats.eliteVehicles` to update availability after research.
Tankman inventory
maps IDs to compact descriptors and assigned vehicle IDs. The recycle bin
contains `tankmen.buffer` rows of `(compact descriptor, dismissal timestamp)`.
Crew skin inventory uses subtable 1 for available stock by skin ID and subtable
2 for worn skins by member ID. Incremental updates remove rows with `None`.
Successful hires include the new member's ID and descriptor in the response.

## Battle XP routing

For Random Battles, Player Sessions captures the members in seat order and the
accelerated training flag at launch. [Accounts](../src/accounts/src/domain/battle.rs)
awards Crew XP to the captured members who remain on the account, including
members who moved after returning early. The vehicle's `crewXpFactor` scales
each member's award including any accelerated training bonus. The server
truncates the scaled amount to whole XP, then applies the training cap.
The report's `xpByTmen` lists the amounts applied.

The base for Crew XP excludes Courageous Resistance. In
[replay 1806](replay-samples/wotlytics-1806.wotreplay) the 1,478 Combat XP
includes 523 achievement XP, so Crew XP starts at 955. Premium gives 2,217
Combat XP and 1,433 Crew XP. The accelerated trainee receives their sum,
3,650. [Replay 1344](replay-samples/wotlytics-1344.wotreplay) shows the
vehicle's 1.5 multiplier applied to both components. The 3,644 Crew XP and
3,644 Combat XP yield 5,466 for each regular member and 10,932 for the
accelerated trainee. [Replay 1780](replay-samples/wotlytics-1780.wotreplay)
shows 3,915 Crew XP becoming 5,872 per member, consistent with truncation.

With acceleration enabled, [the roster](../src/accounts/src/domain/crew.rs)
routes Combat XP to the eligible member with the largest efficiency deficit,
then the least skill XP, then the earliest seat. Combat XP accrues on the vehicle
when acceleration is off or every participating member has reached the training
cap. [Battle settlement](../src/accounts/README.md#battle-settlement) saves the
roster, progression and private report together. Training grants no XP.
Veteran XP conversion to Crew Books remains pending.

Quick Training looks up the post-progression reward book if any crew member
on the account has reached the skill XP cap. The server supplies `rewardBookId`
(Universal Guide, raw book ID 62) and `XppToConvert` (100,000). Without the
reward ID, the client defaults to ID 0 and fails to render the entire book
list. The client defaults the unearned `stats.XPpp` balance to zero.
The reward ID comes from `scripts/item_defs/crewBooks/crewBooks.xml` in the
installed EU client (executable SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`).
The reference client reads the reward ID in its
`gui/impl/lobby/crew/container_vews/quick_training/` components and
`helpers/server_settings.py`.

## Evidence and verification

- `docs/references/wot-src/sources/res/scripts/common/AccountCommands.py` and
  `client/account_helpers/{Inventory,Shop,Stats,client_recycle_bin}.py` record
  command IDs, argument layouts and callback shapes.
- `client/gui/shared/gui_items/{Vehicle,processors/vehicle}.py` records the
  Elite cache lookup and training flag. `common/items/tankmen.py`
  (`getLessMasteredIDX`) gives the crew ranking used by the hangar highlight.
  The [official Crew Training guide](https://worldoftanks.eu/en/content/guide/game-mechanics-and-achievements/crew-training/)
  describes the Combat XP transfer.
- `common/items/{tankmen,vehicles,crew_junk_convert_helper}.py` and
  `common/items/components/skills_constants.py` record descriptors, secondary
  roles, perk eligibility, XP curves and conversion previews.
  `client/gui/shared/gui_items/Tankman.py` (`bonusSlotsLevels`) records the
  inclusive bonus slot milestones, and `tankmen.py` derives the levels from
  major perk progress.
- `scripts/item_defs/{vehicles,tankmen,crewBooks,crewSkins}` from the installed EU
  resources supply catalog data. The directory name with `2.4.1.5498` is an
  alias to the installed EU game, as described in [client validation](client-validation.md).
- The [PostgreSQL garage integration](testing.md#postgresql-garage-integration)
  exercises encrypted commands, inventory and recycle-bin diffs, bounded grouped
  requests, wallet updates, and full sync after reconnect. Native GUI rendering
  of these flows remains unverified.

## Special recruits

Admin grants resolve a special crew group in the installed nation's
`premiumGroups` catalog and add the recruit directly to the barracks.
The grant uses the published passport IDs and encodes the premium and sex
flags in the crew descriptor so the client resolves the correct identity.
The recruit starts at full crew efficiency and receives a compatible
specialization in their nation. The first catalog role is selected when
the group lists several. Groups without a role list default to commander.
The grant uses the first passport entry from each catalog field for groups
that supply a pool of names or portraits, including the generic male and female
premium groups.

The same nation and group can be granted once per account. Normal barracks
capacity applies. The server uses the catalog's role eligibility and
passport replacement restrictions for crew skins. Female-only skins can be
equipped by a female recruit whose group allows skin use. Direct passport
editing remains available through the standard-crew command. The [admin guide](admin.md) describes
the picker and the [Store guide](store.md#event-cosmetics-and-recruits) gives
examples from the EU client.

Crew dossiers, reward-token recruitment with preset or
zero perks, mentoring licenses and recertification forms remain pending.
