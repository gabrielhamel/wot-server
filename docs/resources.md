# Server resource extraction

Run the extractor on a machine with the current EU production client. Build
the extractor and server from the same source revision.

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
definitions. The manifest requires a nonempty `game_version` from the installed
client's `version.xml`. It also records which component client classes exist so
Player Sessions can reconstruct network replication component IDs. The extractor
checks the original package indexes for class presence. It reads the client’s
post-battle declarations to generate `res/scripts/battle_results.json`.
The bundle carries only metadata for these declarations. Extraction never
executes or copies Python bytecode. If an existing bundle lacks this file,
regenerate it before starting the server.

The extractor checks [required files](../tools/wot-extract/src/application/selection.rs)
before creating the output directory. The server validates startup catalogs
when it binds the protocol and loads the garage and battle definitions.
Arena preparation reads the selected map's geometry. A missing required file or
an invalid record format fails the operation that reads it.

### Protocol and maps

- **Player Sessions** uses Packed XML aliases, entity and component lists and
  definitions, interfaces and extension descriptors for the protocol ABI.
  Its [post-battle report encoder](battle-results-wire.md) uses the generated
  field order, checksums and economic replay operands. The resource reader
  validates the required fields when Player Sessions starts.
- **Battles** requires the arena list, default settings and playable layouts in
  `scripts/arena_defs/`. It reads the starting background and engraving for
  vehicle dog tags from `scripts/item_defs/dog_tags/dog_tags.xml`.
- **Terrain** requires `spaces/<map>/space.settings` and height tiles under
  `terrain/`. Each `.hmp` tile comes from `terrain2/heights`. Simulation also
  requires its matching `.mat` tile from `terrain2/dominanttextures` for hard,
  medium and soft ground.
- **Waypoint markers** come from `PrebattleMarker` objects in the compiled
  space's Packed XML `UDOS` section. The extractor writes
  `spaces/<map>/prebattle_markers.xml` when the map has authored locations.
  Battles reads names, positions and team assignments and matches the
  visibility mask to the active gameplay bit in `space.settings`.
  See [the decoded Ruinberg replay](battle-replays.md#native-battle-chat-commands-and-minimap-markers).
- **Water** comes from the compiled space's `BWWa` section. Maps with water
  records have a `spaces/<map>/water.bin` file (`WWB1`) containing horizontal
  bounds for drowning.

### Scenery

The extractor derives collision data from each compiled space and its Havok
meshes, including the proxy shapes under `objects/misc/bbox/`. It omits the
original assets and reports the path and reason for each missing or unsupported
collision model. The mesh decoder ignores disabled `DE AD DE AD` primitive
slots. Camera-only proxies contribute no vehicle or projectile geometry.

| Resource | Format | Contents |
| --- | --- | --- |
| `spaces/<map>/collision.bin` | `WCP2` | Mesh references, visibility masks, affine transforms and native chunk and object indices for numbered placements from `WGDE`. |
| `collision-models/*.mesh` | `WCM6` | Triangle and impact materials, vehicle and shell pass flags, native fragment kinds, initial health and transitive destruction dependencies. Railway flags retain vehicle walls and activate damaged projectile geometry when the intact fragment breaks. |
| `spaces/<map>/trees.bin` | `WCT2` | Each numbered tree's `WGDE` identity, scaled health, foot position, scale and fall height. Present when there are numbered trees to simulate. |
| `spaces/<map>/foliage.bin` | `WCF1` | SpeedTree placement transforms, model bounds, canopy classification and optional destructible identity. Simulation requires this file even when it has zero placements. |

The extractor joins `SpTr` placements to `scripts/destructibles.xml` and
requires a populated `vegetation/bushes.xml` when decoding tree definitions.
Catalogued bushes stay in the foliage data and have no tree contacts.
Bush and grass catalogs and model names distinguish cover, leafless vegetation
and low crowns. Tall crowns use a tunable fraction of model height and follow
the replicated fall angle. These are approximations for sight rays.

Battles uses `scripts/destructibles.xml` for the shoot-through HP limit and
penetration loss by effect material. It reads `system/data/material_kinds.xml`
to resolve the client effect index.

### Vehicles and garage

- **Shot effects** require both shot effect tables, the common vehicle
  definitions and `damage_stickers.xml`. Accounts resolves the hit effect
  and prefab indices sent in the same native message. The hit effect also
  selects persistent penetration marks.
- **Vehicle collision bounds** under `vehicles/.../collision_client/*.bounds`
  (`WVB1`) store the model-local minimum and maximum from each decoded Havok
  asset. The equipped chassis and mounted hull determine the horizontal contact
  footprint. With no usable bounds the simulation uses the track dimensions.
- **Projectile collision meshes** under `vehicles/.../collision_client/*.armor`
  (`WVA1`) cover the equipped chassis, hull, turret and gun. Each record stores
  a material ID and three local-space vertices. Accounts joins the material IDs
  with vehicle armor overrides and the common material definitions. Battles
  uses the same part bounds to encode the impact ray for the client. The
  undamaged hull's `normal/lod0/Hull*.visual_processed` descriptor provides
  named exhaust hardpoints to estimate the engine compartment when the mesh
  lacks engine triangles. Common vehicle and stun definitions supply shell
  damage and artillery modifiers. Textures, model geometry and audio stay in
  the game client.
- **Garage catalogs** include vehicle, module, shell and crew definitions,
  garage items, regular tech trees, customization price groups, style,
  camouflage, paint, decal, projected decal, effect, personal number, attachment
  and stat tracker lists. Accounts reads the personal-number restriction list,
  projected decal progression and forbidden-vehicle definitions. Crew skill
  parameters and multipliers come from `scripts/item_defs/tankmen/tankmen.xml`.
- **Labels** use client translation catalogs. `vehicle_customization.mo`
  supplies localized attachment and stat tracker names. The Store uses
  `artefacts.mo`, `crew_skins.mo` and `gb_vehicles.mo` for service items, skins
  and British vehicles. If an item has no translated label, the dashboard uses
  a readable definition name or a descriptive label.

### Source selection

The extractor copies selected definition files as complete files and preserves
their resource paths. It omits executables, packages, artwork, map assets and
audio. Both bundles and game files should stay outside Git.

Package files take precedence over loose files. The extractor excludes
`shaders.pkg` before indexing because the server does not use GPU shaders.
An unreadable index in any selected package still stops extraction.
The extractor requires `paths.xml` and reads installed packages in the order
listed there. This keeps packages left on disk by previous client builds out
of the server bundle. Mod overlays are outside the extraction scope.
Resource requirements come from the current
[garage catalog](../src/accounts/src/infrastructure/client) and
[script definition reader](../src/resources/src/script.rs).

Regenerate the bundle when updating the game build or changing the resource
contract. The format version identifies that contract. The extracted Account
definition supplies the protocol's required client version.
