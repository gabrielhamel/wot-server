# Server resource extraction

Run the extractor where World of Tanks is installed. Use the game build your
players will connect with and build the extractor from the same source revision
as the server.

```sh
cargo build --locked --release -p wot-extract
./target/release/wot-extract '/path/to/World_of_Tanks' --output /path/to/resources
```

The output directory must be new and its parent must already exist. After
successful extraction, copy the entire output directory to the server host.
Pass the output path to the server with `--resource-dir /path/to/resources`.

The [published container image](container.md) includes a bundle at
`/opt/wot-server/resources`. To use a different bundle, mount it read-only and
pass its container path to `--resource-dir`. The extractor runs offline with the installed client
as input. The server reads the bundle on startup and on demand for vehicle
templates, so keep its files available for the lifetime of the process.

The server and QuickyBaby use the same complete output. Both use the
[Game Resources crate](../src/resources/README.md) to discover and decode
its contents. QuickyBaby loads local terrain and scenery, mounted vehicle models, armor materials and stock shell definitions. The connector image installs the bundle beside its executable.

## Bundle contract

The version 1 bundle contains `manifest.json` and a `res/` tree of selected
definitions. The manifest records which component client classes exist so
Player Sessions can reconstruct the network replication component IDs. The extractor
reads the original package file indexes for class presence and copies zero
Python bytecode. When the installation has `version.xml`, the extractor
also records its trimmed `version` text in the optional `game_version`
manifest field. This travels with the bundle when it is moved to another
server. Older manifests without the field remain supported.

- **Player Sessions** uses Packed XML aliases, entity and component lists and definitions,
  interface definitions and extension descriptors for the protocol ABI. Training Room
  creation validates the selected arena against `scripts/arena_defs/`.
  **Start Battle** also needs the map's outdoor height tiles. The extractor
  keeps `space.settings` and `terrain2/heights` under the bundled `spaces/`
  tree. Re-extract a bundle without terrain before launching training battles.
  Bundles without arena definitions still serve the garage.
- **Battles** reads the starting background and engraving for vehicle dog tags
  from `scripts/item_defs/dog_tags/dog_tags.xml`. Re-extract the bundle when
  upgrading from a bundle that lacks this file.
- **Battles** reads countdown waypoint names, positions, team assignments and
  gameplay visibility from `spaces/<map>/prebattle_markers.xml`. The extractor
  selects `PrebattleMarker` objects from the compiled space's Packed XML
  `UDOS` section. The server matches their visibility mask to the active
  gameplay bit in `space.settings`. Maps without authored locations have no
  waypoint file. See [the decoded Ruinberg replay](battle-replays.md#native-battle-chat-commands-and-minimap-markers).
- **Battles** uses `spaces/<map>/water.bin` (`WWB1`) for drowning. The
  extractor reads the horizontal water bounds from the compiled space's
  `BWWa` section. Re-extract the bundle to enable drowning on maps with these
  records.

- **Battles** uses `terrain2/dominanttextures` for driving surfaces. The extractor
  stores these as `.mat` files beside the corresponding `.hmp` height tiles.
  Re-extract existing bundles to enable hard, medium and soft terrain. Heights-only
  bundles use medium ground everywhere.
- **Battles** reads the generated `spaces/<map>/collision.bin` placement
  files and shared `collision-models/*.mesh` triangle data for projectile
  impacts and lateral hull contacts with scenery. The extractor derives
  these from the compiled space and the Havok meshes it references, including
  the proxy shapes under `objects/misc/bbox/`. It omits the original
  assets and reports the path and reason for each missing or unsupported
  collision model. The mesh decoder ignores disabled `DE AD DE AD` primitive
  slots and keeps the remaining triangles. Camera-only proxies contribute
  no vehicle or projectile geometry. Each placement stores
  a mesh reference, visibility mask and affine transform. `WCP2` adds the
  native chunk and object index from the compiled space's `WGDE` section.
  `WCM3` meshes store triangle materials, native fragment kinds, initial
  health and the transitive dependency mask from `scripts/destructibles.xml`.
  The bundle includes this packed XML file for the shoot-through HP limit and
  penetration loss by effect material. Regenerate older extracted bundles
  with the current `wot-extract` to supply the file.
  Re-extract the installed EU client to enable native destruction updates
  and cascades. `WCM4` also stores independent vehicle and shell pass flags.
  This preserves vehicle contact for props such as lamps and for trackside
  walls and ramps that shells ignore. `WCM5` also marks the authored vehicle
  walls of carriages and locomotives that persist after a visual fragment
  breaks. `WCM6` adds the impact material kind resolved from each
  destructible's authored surface and the material catalog. It also labels
  the damaged bodies of supported railway stock so their triangles enter
  projectile queries once the intact fragment breaks. Older mesh versions
  remain readable.
  Re-extract the client bundle to recover contact bodies omitted by older
  extractors.
  The optional `spaces/<map>/trees.bin` (`WCT2`) stores each numbered tree's
  `WGDE` identity, scaled health, foot position, scale and fall height. The
  extractor joins `SpTr` placements to `scripts/destructibles.xml` and requires
  a populated `vegetation/bushes.xml` when decoding the tree definitions.
  Catalogued bushes are excluded from tree contacts and stay in the foliage
  data. The server skips older `WCT1` files because they could include bush
  IDs. Re-extract with the matching extractor to restore tree contact and
  native fall replication. Resource-backed tests that exercise tree contact
  also require a fresh extraction.
  The optional `spaces/<map>/foliage.bin` (`WCF1`) stores SpeedTree
  placement transforms, model bounds, canopy classification and optional
  destructible identity. Re-extract the resource bundle to populate it.
  The extractor keeps the bounds and classification only. Bush and grass
  catalogs and model names distinguish cover, leafless vegetation and low
  crowns. Tall crowns use a tunable fraction of model height and follow
  the replicated fall angle. These are approximations for sight rays.
  Bundles without this file provide terrain and solid cover only. Arena
  preparation logs a warning when foliage data is missing.
  Battles uses
  `system/data/material_kinds.xml` to resolve the client effect index.
  **Accounts** reads the legacy and prefab shot effect tables and the common
  vehicle defaults. It uses `damage_stickers.xml` together with the loaded
  shell's legacy hit effect to select persistent penetration marks.
  The server logs a startup warning when the mark catalog is missing.
  Re-extract the bundle and restart the server with its new `--resource-dir`
  to enable the corresponding obstacle effects and vehicle marks.
- **Accounts** reads optional `WVB1` vehicle collision bounds under
  `vehicles/.../collision_client/*.bounds`. Each record stores the model-local
  minimum and maximum from the Havok asset without copying the asset itself.
  The equipped chassis and mounted hull determine the horizontal contact
  footprint. Older bundles fall back to the track-derived footprint.
- **Accounts** reads `WVA1` vehicle projectile collision meshes under
  `vehicles/.../collision_client/*.armor` for the equipped chassis, hull,
  turret and gun. Each record stores a material ID and three local-space
  vertices. Accounts joins material IDs with the vehicle armor overrides and
  the common material definitions. Battles uses the same part bounds to encode
  the impact ray for the client. The extractor also preserves the undamaged
  hull's `normal/lod0/Hull*.visual_processed` descriptor. Accounts reads the
  transforms for the hull's named exhaust hardpoints to locate the estimated
  engine compartment when the collision mesh lacks engine triangles.
  Re-extract older bundles to enable the estimate. The bundle includes common
  vehicle and stun definitions for shell damage and artillery modifiers.
  Textures, model geometry and audio stay in the game client.
- **Accounts** uses vehicle, module and shell definitions, crew data, garage
  item definitions, customization price groups, style, camouflage, paint, decal, projected decal, effect, personal-number attachment and stat tracker definitions from the client, plus
  the personal-number restriction list and regular tech trees for starter garages and available vehicle
  name catalogs for admin labels. The optional `vehicle_customization.mo` supplies localized attachment and stat tracker names. Older bundles fall back to the attachment definition name, with “Unnamed attachment” for entries without a name.
  The Store also uses `artefacts.mo`, `crew_skins.mo` and
  `gb_vehicles.mo` for localized service items, skins and British vehicles.
  The common `scripts/item_defs/tankmen/tankmen.xml` supplies the Controlled
  Impact driver's damage multipliers. Bundles extracted before its inclusion
  use 1.20 for damage dealt and 0.75 for damage received at full training.

The extractor copies selected definition files as complete files and preserves
their resource paths. It omits executables, packages, artwork, map assets and
audio. Both bundles and game files should stay outside Git.

Package files take precedence over loose files. The extractor excludes
`shaders.pkg` before indexing because the server does not use GPU shaders.
An unreadable index in any selected package still stops extraction.
When `paths.xml` is present,
the extractor considers only installed packages listed there, in their
declared order. This keeps packages left on disk by previous client builds
out of the server bundle. When there is no `paths.xml`, the extractor considers
installed packages in filename order. Mod overlays are outside the extraction scope. Resource
requirements come from the current [garage catalog](../src/accounts/src/infrastructure/client)
and [script definition reader](../src/resources/src/script.rs).
Regenerate the bundle when changing the game build or updating to a server
that reads different resource paths. For [garage camouflage](camouflage.md),
regenerate existing bundles with the updated extractor. Each cosmetic category
requires its extracted definition list for purchases. The format version identifies the bundle
contract and the extracted Account definition supplies the protocol's required
client version.
