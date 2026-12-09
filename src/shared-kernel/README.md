# Shared Kernel

The `wot-shared-kernel` library publishes the shared Rust domain types.

Shared Kernel owns the account identifier rule used by Player Administration,
Player Sessions and Social. Accounts owns the lifecycle of player accounts
and assigns their identifiers. Shared Kernel also defines the equipped vehicle
fittings, performance and seasonal outfits that Accounts projects and Player Sessions
passes to Battles at launch. The equipped spotting profile carries conditional
stationary equipment and crew contributions so Battles can recalculate view
range, radio range and concealment after movement, injuries and repairs.
The mobility profile includes hydraulic siege switch times and whether the
vehicle treats a hull pivot as stationary in the selected mode.
Battles and QuickyBaby share the game’s trajectory solver, ray intersections with vehicle collision geometry and angle-dependent plate thickness calculation. QuickyBaby uses those operations on stock client models and the poses its seat can see.

| Layer | Responsibility |
| --- | --- |
| `domain/` | Defines `AccountId` and validates it independently of transport or storage. Defines installed fittings, equipped performance, shell-distance curves and encoded outfits by arena season. |
| [`collision`](src/domain/collision.rs) | Intersects game rays with component bounds and individual armor triangles. |
| [`ballistics`](src/domain/ballistics.rs) | Computes projectile elevation in radians from horizontal distance, height, speed and gravity. |

| Term | Meaning |
| --- | --- |
| Account ID | Positive signed 64-bit identifier for one local player account. |
| Battle fittings | Installed modules, equipment, consumables and directive at arena launch. |
| Battle outfits | Encoded appearances for an equipped vehicle for winter, summer and desert arenas. |
| Vehicle performance | Base speed limits in metres per second, traverse rates in radians per second, gun arcs in radians, reload times in seconds, chassis-local wheel centres and dimensions in metres, turret-local collision bounds, mounted muzzle offset, the automatic gun’s overturned shot-interval factor, armor meshes, optional engine compartment anchors, ramming hull damage, suspension damage and armor protection factors, and module health for the equipped vehicle. |
| Gun dispersion | The mounted gun's fully aimed angle in radians, aiming time in seconds and factors for hull speed (m/s), hull and turret traverse (rad/s), firing and gun damage. Accounts also identifies which crew hitbox materials represent gunners so Battles can apply injuries to the correct seats. |

Only add a concept when several contexts agree on its meaning and invariants.
Review changes with all consumers. HTTP and XMPP parse their own wire forms,
and Social owns the rule that two participants must be different accounts.
Storage and protocol types stay at their respective boundaries.
