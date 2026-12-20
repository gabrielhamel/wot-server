# Garage equipment

Equipment such as Improved Aiming and Gun Rammer can be bought in the shop or
bought and mounted from a tank's equipment panel. The client calls these items
*optional devices*. The server reads prices, shop availability, equipment slots,
and compatibility rules from the installed resource catalog. The T-34, for
example, can mount Class 2 Improved Aiming and Class 2 Gun Rammer.

The shop sells eligible Improved Equipment at the positive bond prices in the
client bundle. This server also offers `deluxe` devices marked `notInShop`
upstream when the bundle supplies a bond price and the Store allows the item.
Administrators can grant Improved Equipment directly to the depot. The installed catalog
marks Bounty and Experimental equipment as out of shop, so those items mount
from depot stock. An administrator can add Basic or Upgraded Bounty Equipment,
Experimental Equipment at any tier, or Components from [Resources & Garage](admin.md#grants). The garage's
Bounty and Experimental tabs show items already in the depot or mounted on
the vehicle.

Accounts validates vehicle ownership, slot capacity, descriptor identity, vehicle
tier and tags, and conflicts between devices. Applying a layout retains devices
already on the tank, uses depot stock for additions, and buys any shortfall.
Reordering installed devices is free. Equipment that requires paid demounting
must be removed through the single-slot command before it can be replaced.
Paid demounting returns the device to the depot and uses the same price when
the vehicle is sold and its equipment is retained.

| Equipment | Paid demount |
| --- | --- |
| Standard, Bounty, and Experimental level 1 | 10 gold |
| Improved | 200 bonds |
| Experimental level 2 | 50 components |
| Experimental level 3 | 100 components |

Freely removable devices return to the depot without a charge. Destroying
ordinary non-removable equipment discards it. Disassembling Experimental
Equipment removes the item and credits its full catalog `equipCoin` value.
The verified catalog pays 100 Components per tier 1 item, 400 per tier 2 item
and 1,600 per tier 3 item. Disassembly works for Depot stock and for a single
mounted item. The mounted path clears the vehicle slot without paying a
demount fee or adding the item to the Depot.

## Equipment upgrades

The native **Upgrade** action replaces one device with its catalog-defined
next level. The verified EU catalog charges 3,000,000 credits to upgrade Basic
Bounty Equipment, 400 Components for Experimental tier 1 → 2, and 2,000
Components for Experimental tier 2 → 3. A Depot upgrade changes the two stock
counts. A mounted upgrade replaces the item in the same slot. Both use the
same catalog price. Failed upgrades leave the equipment, balances and revision
intact.

The Account bootstrap sets `isTrophyDevicesEnabled` when the catalog contains
equipment upgrade rules. The shop advertises each source and target descriptor
pair and its credit or `equipCoin` price under `items.operationPrices.upgrade` and
`defaults.items.operationPrices.upgrade`. Existing clients refresh the shop
when its compressed cache checksum changes. The client checks the feature
flag and the item's upgrade eligibility when showing the action, then reads
the shop prices for the confirmation.

Purchases, upgrades, depot counts, mounted layouts, balances, and the revision
commit together using the existing PostgreSQL progression transaction. The equipment
layout map lives in `accounts.progression` and is keyed by owned vehicle
inventory ID. The `equipment` map starts empty and the account starts with zero
components. An identical layout request does not debit the account or advance
the revision.

## Client contract

| RPC | Account command | Arguments |
| --- | --- | --- |
| `doCmdInt4` | `CMD_BUY_ITEM` (302) | Shop revision, equipment descriptor, quantity, gold-for-credits flag (0 for supported equipment). |
| `doCmdIntArr` | `CMD_EQUIP_OPT_DEVS_SEQUENCE` (10060) | Shop revision, vehicle inventory ID, item count, ordered descriptors. Zero marks an empty slot. |
| `doCmdIntArr` | `CMD_EQUIP_OPTDEV` (102) | Shop revision, vehicle inventory ID, descriptor or zero for removal, slot index, all-setups flag, paid-removal flag, demount-kit flag (0). The Experimental Equipment slot action uses zero for both the descriptor and paid-removal flag. |
| `doCmdIntArr` | `CMD_UPGRADE_OPTDEV` (10050) | Shop revision, item descriptor, vehicle inventory ID, setup index, and slot index. A Depot upgrade supplies the source descriptor and zeros for the rest. A mounted upgrade supplies a zero descriptor, an owned vehicle inventory ID, setup 0 and the zero-based slot. |
| `doCmdIntArr` | `CMD_DSTR_MODERNIZED_OPTDEV` (10115) | Shop revision, vehicle inventory ID, mounted Experimental Equipment descriptor. The bulk dialog calls this once per selected vehicle item. |
| `doCmdInt4` / `doCmdIntArr` | `CMD_SELL_ITEM` (305) / `CMD_SELL_MULTIPLE_ITEMS` (310) | Normal [Depot sale arguments](depot.md#client-contract). Experimental Equipment lines credit Components. |

A successful mutation sends `Account.update` before the command response.
`inventory[9]` carries depot counts and uses `None` to delete a depleted
stack. `inventory[1].devicesLayout[(vehicleID, '_r')]` replaces the vehicle's
equipment setup list. The active setup is also encoded in
`inventory[1].compDescr[vehicleID]`. The descriptor mask counts slots from the
last available slot and writes each occupied slot's 16-bit device ID in that
order. The layout cache uses full compact descriptors in garage slot order.
`stats.crystal` and `stats.equipCoin` carry bond and component balances in
both full syncs and equipment updates.

## Client evidence

The client examined for this research reported `v.2.4.1.1 #993` in
`version.xml`. Packed XML
under `scripts/item_defs/vehicles` supplies `common/optional_devices.xml`,
`common/supply_slot_types.xml`, nation `list.xml` tier and tags, and each tank's
`supplySlots`. The installed optional-device rules use tier, nation and
vehicle tags. They contain no component-dependent filter clauses.

The installed `res/packages/scripts.pkg` Python bytecode and the corresponding
decompilation under `docs/references/wot-src/sources/res/scripts/` give these entry points.

| Source | Evidence |
| --- | --- |
| `common/AccountCommands.py` | Command numbers. |
| `client/account_helpers/Inventory.py` and `Shop.py` | Request framing and shop revision. |
| `client/gui/shared/gui_items/processors/vehicle.py` and `module.py` | Garage Apply, individual mounting and shop purchase callers. |
| `client/gui/impl/lobby/tank_setup/interactors/opt_device.py` | The garage demounts an occupied slot before fitting a replacement. |
| `client/gui/impl/lobby/tank_setup/array_providers/opt_device.py` | The Bounty and Experimental tabs show owned items. |
| `client/gui/shared/gui_items/artefacts.py` | Reads the active and default upgrade prices, selects the shop demount price, and reads the disassembly value from the unmodified item price. |
| `client/gui/Scaleform/daapi/view/lobby/tank_setup/context_menu/base_equipment.py` | The Upgrade menu action checks `isTrophyDevicesEnabled` and the item's upgrade eligibility. |
| `common/items/artefacts.py` and `scripts/item_defs/vehicles/common/optional_devices.xml` | Bounty and Experimental upgrade targets and costs come from each upgradable device's `script/upgradeInfo`. |
| `client/gui/shared/gui_items/items_actions/actions.py` and `processors/module.py` | The disassembly dialog sends Depot items via the sale processors and mounted items via the slot or descriptor-based removal processors. |
| `client/account_helpers/Shop.py:getSellPrice` | An `equipCoin` price bypasses the ordinary sale factor. |
| `client/gui/shared/gui_items/vehicle_equipment.py` | Equipment layout cache and setup format. |
| `common/items/vehicles.py` | Supply slot checks and vehicle descriptor slot-mask order. |
| `common/items/artefacts_helpers.py` | Include and exclude filters and installed-device tag conflicts. |

The encrypted Mercury garage integration exercises Standard equipment purchase,
mounting, reordering, demounting and depot reuse on the T-34. On the ISU-130 it
exercises Improved shop purchase and garage Apply, depot mounting for Bounty and
Experimental equipment, and demounting for gold, bonds and components. It checks
that failed purchases and demounts leave the balances and inventory intact.
It covers Depot and mounted disassembly, including nine tier 3 items yielding
14,400 Components, stock and descriptor validation, and rejection without
partial changes. Upgrade coverage checks the bootstrap flag, live and default
shop prices, Depot conversion, in-place upgrades, and invalid requests for
both Bounty and Experimental Equipment.
Reconnection verifies the persisted balance and loadout.
The test uses the configured resource bundle. The original verification used
resources from EU `v.2.4.1.1 #993` with executable SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`.

Garage support covers one setup. The admin Components grant adds the
`equipCoin` balance used by Experimental Equipment upgrades and demounting.
Reward distribution, demount kits, alternate setups, and server-side battle
effects still need implementation.
