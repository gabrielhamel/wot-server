# Vehicle ramming

During a battle, a closing impact can cost either live vehicle HP. Enemy
vehicles always use the ramming damage rules. Allied vehicles also use
them when **Friendly fire** is enabled. With the default setting, allies
can push each other and produce the collision effect.

A destroyed vehicle keeps its mass, momentum, suspension, hull and turret
colliders. A live tank that rams an enemy wreck can take damage from the
impact. A defeated vehicle retains its final hull HP through further impacts. An unpowered tank or wreck can push
further vehicles through Rapier contacts. A vehicle pushed against a tree or
breakable wall can damage the fragment with its incoming speed or with the
impulse it receives during that same physics step.
Native Training Rooms and Admin Battles share the defaults below.

## Damage at contact

The archived wiki describes a collision energy proportional to the combined
mass times the square of the relative speed. Each vehicle receives the share
corresponding to the other vehicle's fraction of the total mass. Wargaming's
Update 9.4 article identifies the nominal armor thickness at the contact point,
side skirts, spaced armor, Spall Liner and Controlled Impact as inputs. It
also describes taking the contact area, direction of motion and centers of
mass into account when locating that point. [Archived Battle Mechanics guide](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Ramming_Damage)
and [Update 9.4 ramming article](https://worldoftanks.eu/en/news/general-news/update94-changes-ramming/).

The server samples each vehicle's point velocity before Rapier solves the
contact. The component closing along the contact normal determines impact
speed. This counts rotation into another vehicle and discounts sideways
sliding. The strongest closing contact manifold in the first substep of
contact supplies the point and normal. A pair must separate before another
kinetic impact can deal damage.

For vehicle A receiving a hit from B, the server uses the following model.
Mass is the effective vehicle mass in kilograms, speed is in m/s, and plate
thickness is in millimetres.

```text
impact energy (kJ) = 0.5 × (mass A + mass B) × closing speed² / 1000
energy share for A = impact energy × mass B / (mass A + mass B)
absorbed HP = nominal armor A × armor absorption × liner factor A
HP loss for A = round(max(0, energy share for A × damage per kJ − absorbed HP)
                      × damage dealt factor B × damage received factor A)
```

The same calculation applies to B with the two vehicles reversed. Both
results are computed before applying either loss. Each live vehicle can take
damage from multiple contacts in a substep. Both teams can be eliminated
in a draw. For example, with default parameters, two
30-tonne vehicles with a relative closing speed of 10 m/s each receive a
1,500 kJ share. A 100 mm plate absorbs 110 of its 150 potential HP, leaving 40 HP of
damage. A 30 mm plate on the other vehicle absorbs 33 HP, leaving 117.

The armor lookup traces inward from the impacted hull or turret face and
adds the first structural plate and one exterior screen along that line.
It retries through the component center on the same axis if the Rapier
proxy touches outside the detailed mesh. Mounted collision children retain their individual offsets when selecting the impact face for armor, criticals and effects. Missing geometry gives zero plate
absorption. The contact selection, plate combination, energy-to-HP scale and
armor absorption are server approximations. The historical sources leave
their production coefficients unspecified.

| Admin → Battles → Battle parameters → Ramming | Default | Supported range |
| --- | ---: | --- |
| Ramming damage (HP per kJ) | 0.1 | 0 to the largest finite `f32`. Zero disables HP loss. |
| Ramming damage absorbed by armor (HP per mm) | 1.1 | 0 to the largest finite `f32`. Zero disables plate absorption. |
| Ramming module damage multiplier | 1.0 | 0 to the largest finite `f32`. Zero disables module strikes. |
| Ramming crew injury threshold (% of maximum HP) | 20 | 0 to the largest finite `f32`. The threshold applies to HP damage from a single impact. |
| Ramming crew injury traverse multiplier | 0.85 | 0 to the largest finite `f32`. Zero stops powered traverse after the first ramming injury. |

### Sustained vehicle pressure

A hull or turret that carries the weight of another vehicle can cause HP loss
for as long as they remain stacked. EU Glacier and Siegfried Line replays show
matching losses on the two live enemies at approximately 100 ms intervals.
When one participant dies, the surviving vehicle can keep losing HP to a
world collision credited to itself. See the [Siegfried Line and Glacier records](battle-replays.md#stacked-vehicles-and-wreck-pressure-on-siegfried-line-and-glacier).

A driver with functioning tracks and engine can drive clear of a supporting
vehicle. When the tracks lose ground support, Battles uses the lower vehicle's
motion as the reference for the upper tank's drive demand. At belt or wheel
contacts the Rapier friction solver transfers traction between the bodies.
Normal support impulses continue to determine pressure damage.

After the initial impact, the server sums the vertical component of the Rapier
contact impulses between each pair's colliders. Each contact normal must point
toward the upper vehicle and meet the minimum vertical component below. Each
completed interval deals the same rounded HP loss to both vehicles, capped by
each vehicle's remaining health. The interval restarts on loss of support.
Pressure between live opponents can also damage a module. The strongest
load-bearing contact in the triggering step determines which module is hit. The Siegfried
Line recording includes a track critical during the repeated exchange. The
suspension damage factor applies to the contact-side track.
Friendly fire governs pressure between two live allies. The server treats a
wreck of either team as a world collision for the surviving tank. The pressure scale and
contact angle are server tuning. The recordings establish HP changes and timing
but do not expose the production force calculation.

| Admin → Battles → Battle parameters → Ramming | Default | Supported range |
| --- | ---: | --- |
| Vehicle pressure damage interval (60 Hz physics steps) | 6 (100 ms) | 1 to 4,294,967,295 steps |
| Vehicle pressure damage (HP per kN·s) | 0.5 | 0 to the largest finite `f32`. Zero disables pressure damage. |
| Minimum vertical contact normal for vehicle pressure | 0.5 | 0 to 1, expressed as the absolute vertical component of the unit normal. |

### Damage log timing

Health changes and critical-hit events reach their eligible viewers on the
impact tick. For the damage log, each recipient accumulates HP lost or dealt
separately for each vehicle it contacted. One second after the last damaging
contact in that direction, the Avatar receives the summed HP and number of hits
in its native event 7 (dealt) or 10 (received). Events due together share one
`onBattleEvents` call. Vehicle pressure uses the same log as a moving ram.
World collisions use their own health feedback.

Only impacts the seat was eligible to observe enter its log. An observer
switching vehicles or a controller leaving its seat discards pending groups.
If regeneration permits a continuous exchange to exceed a native 16-bit count
or damage amount, the server sends the full group before adding the next hit.
[HUD delivery](../src/battles/src/infrastructure/ramming/feedback.rs) · [Native stacked-vehicle recordings](battle-replays.md#stacked-vehicles-and-wreck-pressure-on-siegfried-line-and-glacier)

## Modules and crew

When a vehicle impact deals HP damage and the victim survives, it can also
damage one equipped module. A turret contact strikes the gun. A rear hull
contact strikes the engine. Other hull contacts strike the track on the
contact side. Multiply the mitigated HP damage by the module damage
multiplier to get module damage. For the struck track, Controlled Impact applies its separate suspension damage factor to the post-armor damage share. The existing broken-track and engine HUD
and passive repair paths handle the resulting state.

An impact that meets the injury threshold injures the nearest uninjured
crew member with modeled geometry. Each side can sustain one injury per
impact. A ramming injury slows that vehicle’s powered turret and gun
traverse for the rest of the round. Further injuries retain the lowest traverse multiplier applied by a ramming or
landing incident. These contact zones and injury rules are original server tuning.

The driver's `OwnVehicle.vehicleDamageInfoList` identifies module damage from
ramming with index 5 and destruction with index 6. The published crew injury
uses the generic injury index 2 because the client has no crew-ramming code.
In the [Siegfried Line recording](https://wotlytics.com/api/v1/replays/1674/download/)
the O-I receives `01 42 06 16 04 74 20 00 00 ff` at 378.225 s, inside the
type-`0x37` update at inflated offset 6341294. Extra 66 identifies its left
track, index 6 identifies destruction by ramming and entity 544474134 is
the opposing tank. A spectator following that vehicle receives the same
collision attribution. For a parked tank, Battles sends this change when
the impact occurs and retains its state for subsequent spectator updates.

### Per-vehicle loadout overrides

In **Admin → Battles**, use the vehicle’s loadout to set **Ramming damage
dealt multiplier** and **Ramming damage received multiplier** independently
for each player or bot. Blank uses 1. The supported range is 0 through
the largest finite `f32`. These multiply the equipped driver’s outgoing and
incoming factors after plate absorption. Zero received prevents HP loss,
module strikes and crew injuries from kinetic ramming for that vehicle. The settings
apply only to the launched battle.

Mass, speed and modifiers are combined in double precision. The result is
bounded to the damage representation and the vehicle's remaining HP.

## Loadout and client evidence

The EU installation used to verify this change reported `v.2.4.2.1 #1011`. Its
`WorldOfTanks.exe` SHA-256 from `cargo game-client status --json` is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
In `res/packages/scripts.pkg` the following definitions provide the loadout
inputs.

- `scripts/item_defs/vehicles/common/optional_devices.xml` supplies the
  fitted Spall Liner's `miscAttrs/antifragmentationLiningFactor`. An example
  definition supplies armor-protection factors of 1.5 and 1.6 for its base
  and boosted variants.
- `scripts/item_defs/tankmen/tankmen.xml`, under
  `skills/driver_rammingMaster/UISettings/kpi`, supplies the full-training
  Controlled Impact factors. They are 1.20 for outgoing damage and 0.75
  for incoming vehicle damage. It also lists a distinct 0.50 suspension
  damage factor. The model applies all three proportionately to
  driver training. The contacted suspension uses the third factor in place of
  the incoming hull factor. Wargaming's current perk description gives the same
  bonuses without the historical wiki's movement condition. [EU crew perk guide](https://worldoftanks.eu/en/news/general-news/crew-perks-expansion-2026/)

The [Mines playback records](battle-replays.md#ramming-in-the-mines-replay)
show reciprocal HP loss with attack reason 2, the destruction value −2, and
a separate allied collision effect. The matching packaged `Vehicle.def`
declares `showRammingEffect`. The [client handler](references/wot-src/sources/res/scripts/client/Vehicle.py)
uses its energy or, for Improved Ramming vehicles, its speed difference to
choose the light or heavy effect. The server passes the modeled energy in
kJ, the closing speed in m/s and the world contact point. The production
energy scale and detailed contact solver remain unverified. Vehicle-specific
bonuses are set by the admin loadout.
