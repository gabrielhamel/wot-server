# Resource Extraction

This offline context reads a World of Tanks installation and publishes the
versioned resource bundle consumed by Accounts, Player Sessions and Battles. It owns package
reading, source version provenance, input precedence and the resource selection for the implemented server.
It reads the game version from `version.xml` and package order from `paths.xml`.
Both files are required. It uses the [Game Resources](../../src/resources/README.md)
manifest writer and Packed XML reader.

| Layer | Responsibility |
| --- | --- |
| `presentation/` | Parse input and output paths and report the extraction result. |
| `application/` | Select definitions, derive component class metadata and write a new bundle. |
| `infrastructure/` | Index client packages and loose files, derive [battle result layouts](src/infrastructure/results/) from script declarations, copy selected bytes, and publish vehicle armor meshes, hull descriptors with exhaust hardpoints, scenery collision meshes, structure dependencies numbered SpeedTree placements and team-specific prebattle waypoints. |

| Term | Meaning |
| --- | --- |
| Resource key | Slash-separated path relative to the game's resource root. |
| Extension | Named resource root with an `extension.xml` descriptor. |
| Component client class | Presence of a compiled client script used to identify a networked component. |
| Battle result layout | Ordered report fields, native checksums and the client’s economy operand index. |
| Resource bundle | Selected definitions and the manifest describing their runtime metadata. |

See the [extraction guide](../../docs/resources.md) for commands and deployment.
