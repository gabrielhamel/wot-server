# Game resources

`wot-resources` reads the full extracted World of Tanks bundle used by the server
and QuickyBaby. `ResourceBundle::open` checks the bundle format and requires
a source game version. Callers then use
the reader for the resource family they need. The crate resolves paths and
extensions, decodes files, and exposes immutable game data.

Arena definitions expose the Standard Battle team limit and round duration.
Battles uses these resource values, the two teams’ spawn positions and installed
terrain and scenery to select maps for Random Battle matchmaking.

| Reader | What it provides |
| --- | --- |
| Manifest | Source game version, format validation and the manifest writer used by the offline extractor. |
| `maps` | Arena variants, bounds and spawns, terrain, water and static collision geometry including referenced meshes, trees and foliage. QuickyBaby uses height, path and shot queries. Battles uses the same geometry to build its simulation. |
| `catalog` | Vehicle and module definitions, collision bounds and armor faces, items, crew roles and perk parameters, customization, prices and translations. Accounts maps client definitions to its garage, eligibility and purchase rules. |
| `script` | Ordered alias, interface, entity and component definitions, manifest component-class presence, extension-aware entity-parent lookup and post-battle report layouts. Mercury uses these to build wire IDs and dispatch tables. |

The three reader families are Cargo features. Opening a bundle reads the manifest.
Callers load map geometry and vehicle templates on demand. QuickyBaby's map
view loads elevation, scenery and verified standing trees for the assigned
gameplay variant. Its vehicle probe checks the center and both tracks for
excessive grades, solid walls and intact breakable parts. Vehicle-pass faces
are traversable and retained vehicle walls continue to block after destruction.
Its projectile probe respects shell-pass faces, samples terrain at metre
intervals up to 65,536 metres per segment, and reports up to 32 ordered
distinct intact fragments by native object or placement and part. Solid cover,
missing elevation or exceeding the fragment budget blocks the segment.
Both probes accept a caller's per-battle destruction state.
Battles requires matching surface tiles and the foliage catalog for the
simulation. It loads water, numbered trees and countdown markers on maps
that have them. Packed XML and gettext
codecs are also available to offline tools that work on the original game data.

## Battle result layouts

The [script reader](src/script/results.rs) validates the generated rows for
the native personal and team reports, including the sorted field index used
for the economy breakdown. Player Sessions populates these rows from the
final score and the account’s settlement. See the [wire format](../../docs/battle-results-wire.md).

## Catalog lookup

The catalog resolves the starting dog tag's background and engraving from the
bundle. Battles sends those component IDs when a vehicle enters a player's view.

Vehicle lookup checks the base nation catalog first, then enabled extensions in
alphabetical order. An extension participates when its nation catalog exists
and its packed definition sets `IsEnabled` to true. Stock loadouts resolve
shared components in the catalog that supplied the vehicle. Item prices follow
the base definitions. The exterior shop also indexes customization IDs in
disabled extensions so that extension-only items can stay hidden.

A vehicle catalog's module index resolves national IDs, local and shared module
definitions, compatible turret guns, shells and research targets. Accounts
encodes those IDs as compact descriptors and applies its research and pricing
rules.

Resources resolves crew price groups, vehicle components, shell effect indices,
armor face data and translation catalogs. Its stock combat model reader joins extracted
collision faces to client material definitions and reads shell ballistics from
the mounted gun and national shell catalog. Its explosive profiles distinguish
the penetrating shell’s internal blast radius, armor spalls, artillery splash
and the radius for scenery damage. It reads the active damage channels and
shell-specific module protections. A local gun shot definition may
override the shared gun's maximum distance, speed and gravity for a particular
shell. The catalog matches gunner seats, including combined crew roles, to the
client's material identifiers and reads crew perk multipliers from the tankmen
definitions. Accounts and QuickyBaby also share the readers for gun yaw and pitch
limits, turret and muzzle offsets, and chassis carrying points. Accounts uses
the catalog to choose available offers, grant limits, garage defaults and
equipped battle profiles.

The map reader resolves prebattle waypoint positions and localized name keys for the arena variant and its participating teams.

## Glossary

- **Result row** is one ordered list of native fields and its client checksum.
- **Bundle** is the extractor's manifest and `res/` tree, distributed together.
- **Map variant** is an arena geometry paired with a gameplay mode. Its collision visibility and spawn definitions can differ from other variants on the same terrain.
- **Extension** is a named group of client definitions. Each reader follows its resource family's lookup and declaration order.

See the [bundle guide](../../docs/resources.md) for extraction and contents.
