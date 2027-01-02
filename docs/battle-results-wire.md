# Native post-battle reports

The [Player Sessions encoder](../src/player-sessions/src/infrastructure/gateway/battle_results/codec.rs)
builds one report per combatant. Everyone sees the same final team scores.
The private section adds that player’s interactions, earnings, crew awards
and expenses. Observers have no combat vehicle result.

## Delivery and retrieval

[Avatar.receiveBattleResults](references/wot-src/sources/res/scripts/client/Avatar.py)
reads [stream 100](references/wot-src/sources/res/scripts/common/streamIDs.py),
saves it in the local cache, publishes the decoded result to client listeners
and calls `confirmBattleResultsReceiving`. The [battle session](references/wot-src/sources/res/scripts/client/gui/battle_control/battle_session.py)
records the last arena and requests exit when it receives this event.
The arena’s 64-bit unique ID stays the same through entry, report delivery
and garage lookup. Its low 32 bits hold the creation time in Unix seconds,
which the client uses to group cache files by day.

When the [service channel](references/wot-src/sources/res/scripts/client/messenger/proto/bw/ServiceChannelManager.py)
enters the lobby, [ClientChat.requestLastSysMessages](references/wot-src/sources/res/scripts/client_common/ClientChat.py)
sends `Account.chatCommandFromClient`. The [wire arguments](references/wot-src/sources/res/scripts/entity_defs/interfaces/Chat.def)
are a signed 64-bit request ID, [command 22](references/wot-src/sources/res/scripts/common/chat_shared.py),
channel zero, two zero integers and two empty strings. The gateway rejects
other arguments for this command before reading the account’s history.

Each new result arrives in `Account.onChatAction` with the original request ID,
personal system action 22 and message type 2. A live push uses request ID −1.
An empty history or a repeat request with no new messages sends no callback.
The [formatter](references/wot-src/sources/res/scripts/client/messenger/formatters/service_channel.py)
uses `isWinner` (−1 loss, 0 draw, 1 win), the arena and vehicle descriptors,
award records and gross earnings. It keeps `arenaUniqueID` behind the link
to the report.

On a cache miss, [BattleResultsCache](references/wot-src/sources/res/scripts/client_common/shared_utils/account_helpers/BattleResultsCache.py)
calls [Account command 1500](references/wot-src/sources/res/scripts/common/AccountCommands.py)
with the arena ID. The server looks up that account’s stored report and
returns `RES_STREAM` followed by the same bytes under the request ID.
Command 1501 acknowledges a download and leaves the stored report available.
A local cache hit skips both commands. Avatar confirmation is separate so it
cannot suppress the initial garage message. The server offers the ten most
recent unacknowledged messages once per login, including cached results on
a later login. Neither path recalculates rewards.

## Results screen

On return to the garage, [BattleResultsService](references/wot-src/sources/res/scripts/client/gui/battle_results/service.py)
reads the last arena ID and bonus type when the lobby subview loads. It
requests the result, builds the presentation data and retains the
controller by arena ID for subsequent opens.
The [client registry](references/wot-src/sources/res/scripts/client/gui/battle_results/composer.py)
selects [RandomBattleResultStatsCtrl](references/wot-src/sources/res/scripts/client/gui/battle_results/random_stats_ctrl.py)
for both Random Battles and Training. The controller stores the expanded
report and [reusable information](references/wot-src/sources/res/scripts/client/gui/battle_results/reusable/__init__.py),
then asks the lobby to open the [Gameface results window](references/wot-src/sources/res/scripts/client/gui/impl/lobby/battle_results/random_battle_results_view.py)
for that arena ID and bonus type.

* The [battle header](references/wot-src/sources/res/scripts/client/gui/impl/lobby/battle_results/submodel_presenters/battle_info.py)
  compares the personal avatar’s team with the common winning team.
  A winning team of zero means a draw in these modes.
* The [team table](references/wot-src/sources/res/scripts/client/gui/impl/lobby/battle_results/random_packers.py)
  joins vehicle results to players and avatars by account ID, then places
  the viewer’s team on the allied side. [VehicleDetailedInfo](references/wot-src/sources/res/scripts/client/gui/battle_results/reusable/shared.py)
  uses `xp - achievementXP` for the public team column and `originalXP`
  for the personal vehicle summary. In the Ruinberg example below the
  public row carries 1,478 XP and 523 achievement XP, so the column shows
  955. The [economic totals](references/wot-src/sources/res/scripts/client/gui/battle_results/pbs_helpers/economics.py)
  use the personal reward calculations.
* The [personal efficiency panel](references/wot-src/sources/res/scripts/client/gui/impl/lobby/battle_results/submodel_presenters/battle_efficiency.py)
  shows one entry per opponent with qualifying interactions. It resolves
  each target’s vehicle entity ID to the player’s account ID and name.

The [player model](references/wot-src/sources/res/scripts/client/gui/impl/gen/view_models/views/lobby/battle_results/player_model.py)
and [interaction model](references/wot-src/sources/res/scripts/client/gui/impl/gen/view_models/views/lobby/battle_results/detailed_personal_efficiency_model.py)
use numeric account IDs. [Temporary seats](../src/player-sessions/src/infrastructure/gateway/temporary.rs)
use public IDs below 2⁵³ so adjacent IDs remain distinct as JavaScript numbers.

The server sends one occurrence per earned medal in the pop-up and log
records. The Murovanka recording below pairs Fire for Effect (521) with
16,665 and High Caliber (228) with 1,379 in `dossierPopUps`. Those larger
values appear to be cumulative. Lifetime dossier counters are outside the
current report.

## Compact form

The outer resource is a zlib-compressed protocol 2 pickle. Its tuple holds
the arena ID followed by three byte strings. Each string contains its own
zlib-compressed pickle.

| Payload | Key and contents |
| --- | --- |
| Personal avatar | One account row with player identity, team, participation and earnings. |
| Personal vehicles | Vehicle type compact descriptor → private vehicle row. |
| Shared result | A tuple of the common row, players by account ID, vehicles by entity ID then type compact descriptor, and avatars by account ID. |

Each [DictPackers](references/wot-src/sources/res/scripts/common/DictPackers.py)
row begins with a signed CRC32 of the ordered field descriptors. The client
uses it to select a schema. A slot containing `None` selects the field’s
declared default. The shared vehicle row contains the original XP and credits
before account bonuses. The private vehicle row contains original, subtotal
and final values. Repair and ammunition have their own expense fields.
`autoEquipCost` includes both consumables and directives. The directive
part also appears in `autoEquipBoostersCost`. In the [Nordskar recording](replay-samples/wotlytics-1995.wotreplay)
the two triples of credits, gold and bonds are `(23000, 0, 8)` and
`(0, 0, 8)`. The client deducts the first triple once.

The [Ruinberg recording](replay-samples/wotlytics-1806.wotreplay) separates
1,478 original combat XP into 955 base and 523 Courageous Resistance XP.
The crew starts with 955 XP and receives 1,433 with premium. The
[Mountain Pass recording](replay-samples/wotlytics-1544.wotreplay) shows
the Free XP calculation rounds the two components independently, giving
35 from 690 base XP and 21 from 413 bonus XP.

The [extractor](../tools/wot-extract/src/infrastructure/results/) reads the
declarations in the installed game’s common and extension packages without
running them. It derives the field order and checksum from the field name,
Python 2 transport type, default, packer type and aggregation name.
[Mode assembly](references/wot-src/sources/res/scripts/common/battle_results/__init__.py)
includes public fields in their corresponding private rows. Random also
adds its satisfaction rating and Battle Pass fields. Training uses the
default schema. The extractor recognizes the client expressions for empty
badges, flag actions, an empty set and the initial rating. Changes to their
imported constants or to mode registration need a fresh client comparison.

The [economic breakdown](references/wot-src/sources/res/scripts/client/gui/battle_results/reusable/economics_records.py)
uses [ValueReplay](references/wot-src/sources/res/scripts/common/ValueReplay.py)
to evaluate the same award with and without premium. The packet holds a
little-endian 16-bit step count followed by 32-bit instructions. The upper
10 bits select the field by index in the sorted union across modes, including
server-only field names. The low four bits select the operation. The middle
bits are zero for these single-field operations. A tagged subtotal keeps the
premium vehicle bonus independent of the first-victory multiplier.

[VehicleInteractionDetails](references/wot-src/sources/res/scripts/common/battle_results_shared.py)
begins with all pairs of 32-bit vehicle entity ID and respawn index, then
one 55-byte little-endian record per pair. Its 24 values include damage in
both directions, critical hit flags, first detection, assists, stun, armor
blocks and ramming. Narrow counters saturate at the wire limit. The sampled
per-target `directEnemyHits` and `piercingEnemyHits` slots stay zero even
when the corresponding vehicle totals are positive.

## Validation evidence

The installed EU client’s `version.xml` reported `v.2.4.2.2 #1018`.
Its `win64/WorldOfTanks.exe` SHA-256 was
`b7a9768513180087ef7b72efa6eb1202d98bde164359b66f776f0d8e9fc18fd5`.
The root launcher identified by `cargo game-client status --json` had
SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

The installed `scripts.pkg` bytecode for `ServiceChannelManager.switch` and
`ClientChat.requestLastSysMessages` confirms the lobby trigger and the call
with only a command argument. The extracted `interfaces/Chat.def` matches
the seven fields above. The [Random Battle E2E](../tests/support/battle_results_flow.rs)
checks the empty lobby, a malformed channel, a private result after battle
and a repeat history request before acknowledgement. These checks do not identify the command numbers of
historical calls whose traces recorded only the method name.

The [Murovanka recording](replay-samples/wotlytics-1819.wotreplay)
([download](https://wotlytics.com/api/v1/replays/1819/download/), `v.2.4.2.1 #1011`, SHA-256
`14013f5338e6c88414b7048feb54805df5b5064d2e55e1f434506a88ea05b5c9`)
has a second length-prefixed JSON block containing the expanded report,
arena vehicles and final statistics. The owner dealt 7,029 HP and received
411 HP of radio assistance. Target 2109641 accounts for 863 HP dealt,
364 received, three hits and two penetrations. The owner’s shared row
reports 1,003 XP and 59,046 credits, matching the private original amounts.
[BattleReplay.py](references/wot-src/sources/res/scripts/client/BattleReplay.py)
clears economic replay bytes and some other fields before writing this
block. The recording establishes the expanded result and observed values.
The compact format and command directions come from the client scripts.

An offline Python 2 check ran the installed package’s result builders,
`BattleResultsCache.convertToFullForm`, interaction decoder and economic
replay code with engine dependencies stubbed. All eight distinct row
checksums and positions matched the extractor. The sorted union of fields
in the checked modules contained 500 names. The client decoded both Rust
reports from the [focused fixture](../src/player-sessions/src/infrastructure/gateway/battle_results/codec/tests.rs).
It recovered the Murovanka interaction above. The synthetic premium
first victory replayed 1,943 base XP to 2,915 after premium, then 5,830
after the daily bonus and 6,122 after the vehicle bonus. It also produced
292 Free XP and 88,569 credits. Training reproduced zero earnings.
The installed service-channel formatter selected victory, draw and defeat
with empty and populated award lists under stubbed UI services.

An offline screen check ran the installed controller, reusable information
builders, battle header, team and personal efficiency presenters, statistics
packers and generated Python view models. Rust encoded 192 reports for
every seat in 2- and 30-player rosters across both modes, with either team
winning or a draw. A separate premium fixture exercised the reward totals.
Four stored E2E reports from two 15v15 Random Battles also passed. These
reports predated the change to temporary public IDs. Each
pair had byte-identical shared sections, opposite victory and defeat
headers, 15 allies, 15 opponents and exactly one personal row. Checks
covered account and vehicle identity, kills, damage, hits, penetrations,
armor blocks, distance, interaction rows and XP, Free XP and credit totals.

The offline checks used stand-ins for engine services, item lookup, award
definitions, localization, window dispatch and native view-model storage.
They did not run the graphical client or check rendering, UI interaction,
or the production server’s exact economic operations.

Run the resource-backed regression with a freshly extracted bundle.

```sh
WOT_RESOURCE_DIR=/path/to/resources cargo test -p wot-player-sessions --lib battle_results::codec -- --include-ignored
```
