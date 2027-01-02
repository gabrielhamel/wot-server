# Battle mechanics

This guide maps the World of Tanks PC mechanics described in the Wargaming
global wiki article *Battle Mechanics*, revision 350583, last edited
2024-10-13 and captured on 2025-03-03. The article combines game rules,
player measurements and rules from earlier releases. The historical models
below preserve the useful relationships and identify what still needs
verification on the latest EU production client.

Coverage describes Training and, where specified, Random Battles.
**Partial** means the server implements part of the mechanic or uses an
approximation. **Open** means the arena lacks the gameplay rule. A garage
feature, resource field or client effect can exist independently of the
server rule that drives it. See the [Battles context](../src/battles/README.md)
for runtime ownership and [Battle replay research](battle-replays.md) for
observed client behavior and wire evidence.

## Battle flow and progression

An [admin launch](admin.md#launch-a-training-battle) uses the Training arena
with an assigned roster. Player Sessions admits each [bot](bot-control.md)
through a temporary login at launch. Every participant has a Mercury
connection and a nonempty `avatarSessionID` in the native roster. A stationary
client enters the arena and reports readiness. Its tank can take damage, be
pushed by other vehicles and count toward team elimination.

The [round model](../src/battles/src/domain/round.rs) decides results from the
trigger and the teams with surviving combat vehicles. After a projectile impact and its splash, the team with the surviving
vehicles wins, including when self-damage or friendly fire eliminates the firing
team. An impact or a ramming substep that eliminates both teams produces an
elimination draw. A departure that leaves both teams without a surviving tank
produces a technical result. Departures can decide the round during loading or
countdown as well as during combat. Once the results period begins, the winner
and finish reason are final.

| Mechanic | Game mechanic | Server coverage |
| --- | --- | --- |
| Base capture | Occupying an objective can accrue capture progress and decide a round. The objective and victory conditions depend on the mode. | **Partial.** Training supports team elimination, departure-based outcomes and a time-limit draw. Capture zones, progress, resets and capture wins are open. See [round state](../src/battles/src/domain/round.rs) and [outcome delivery](../src/battles/src/infrastructure/mod.rs). |
| Battle communication | Players can send contextual requests and ping vehicles or map locations. See [Wargaming's communication guide][eu-communication]. | The Avatar messenger delivers team, tactical-unit and optional global text, contextual commands, minimap pings and marker replies. See [in-arena communication](#in-arena-communication). |
| Matchmaking | Random Battles assemble teams using tier, vehicle role, class limits, and queue and map policies. Wargaming has revised those policies since the snapshot. See the [2.0 matchmaker notes][eu-matchmaker] and [update history][eu-history]. | Player Sessions matches the native queue into 15-a-side teams and fills open seats with bots. See [Random Battles](#random-battles). |
| Tank stats | Equipped modules define base characteristics. Crew, equipment, consumables and directives can modify applicable stats. The archive's crew formulas and examples need separate verification against the current crew system. See the [EU crew rework][eu-crew]. | **Partial.** The launch profile includes base mobility, gun and ammunition data derived from the equipped modules. Supported passive modifiers apply during projection, including `miscAttrs/healthFactor` from equipment and matching slots. Full battle modifier calculation and application remain open. See [profile extraction](../src/accounts/src/infrastructure/client/battle_performance.rs), [crew](crew.md), [equipment](equipment.md), [consumables](consumables.md) and [directives](directives.md). |
| Experience and credits | Eligible battle modes award credits and progression based on the result and contributions such as damage and assistance. Combat XP, Free XP and Crew XP have distinct destinations and rules. | **Partial.** Both modes issue individual reports. Random Battles settle XP, gross credits and vehicle expenses in the garage. Training has no economic effect. See [Battle economy](#battle-economy). |

### Random Battles

Select a vehicle in the garage and press **Battle!** in Random Battle mode. The
first waiting player starts a 30-second matchmaking window. At the deadline the
server takes up to 30 waiting players in arrival order. Players can leave while
waiting. A player beyond the first 30 keeps their original deadline for the
next match. One human is enough to start a battle.

Each team gets 15 vehicles. The matchmaker divides the humans between the two
teams and fills the open seats from the vehicle catalog. It aims to keep the
bots within two tiers of the humans’ average tier and to spread the five
vehicle classes between the teams. Each bot gets a randomly selected
controller with a free seat. Its display name contains the registered
controller name and a number, such as `QuickyBaby 1`. When no controller can
accept a seat, the server fills it with a stationary bot.

The matchmaker picks a standard map with terrain from the installed bundle.
Random Battles use Arcade spotting, team chat, a separate 30-second prebattle
countdown and the battle duration defined by the selected map. Global chat is disabled. See the
[native queue protocol](#random-battle-queue-protocol) and the
[arena launch contract](../src/battles/src/contract.rs).

The server starts the countdown when every remaining client has sent
`Avatar.setClientReady` or the loading deadline expires. The game client sends
this method after starting its vehicle visuals. Automated clients send it
through the same Avatar method.
Each visible Vehicle, including the driver's tank, carries the starting dog
tag from the client catalog. The client reads its background and engraving
while attaching vehicle visuals and camera matrices. A missing component can
interrupt that work and leave the round waiting for its loading deadline.
See the [Random Battle entry recording](battle-replays.md#random-battle-entry-on-9-december-2026).

### Active vehicle season

When the [battle session](references/wot-src/sources/res/scripts/client/gui/battle_control/battle_session.py#L104)
sets the player's vehicle, it chooses the map's camouflage season. If the
[cached season](references/wot-src/sources/res/scripts/client/gui/active_vehicle.py#L22)
changes, the client sends `Avatar.doCmdInt2(requestID, 121, vehicleTypeCD, season)`.
The vehicle argument identifies the type by its compact descriptor. The
[season codes](references/wot-src/sources/res/scripts/common/items/components/c11n_constants.py#L230)
are winter `1`, summer `2` and desert `4`.

Battles already selected the [outfit and concealment](camouflage.md) at launch.
The [Avatar request handler](../src/battles/src/infrastructure/avatar_requests.rs)
checks the entered seat's vehicle type and season and replies only to the
requesting Avatar. Matching requests, including repeats, receive
`onCmdResponse(requestID, 0, "")`. A mismatch returns `RES_WRONG_ARGS` (`-2`).
The command leaves the arena loadout and garage unchanged. Request ID `202`
suppresses the callback. Other command IDs in this [shared method](references/wot-src/sources/res/scripts/entity_defs/interfaces/ClientCommandsPort.def#L21)
remain unimplemented and return `RES_FAILURE` (`-1`) when a reply is requested.

The EU `v.2.4.2.2 #1018` client (`WorldOfTanks.exe` SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`)
confirms the command and result codes in `scripts/common/AccountCommands.pyc`
and the season values in `scripts/common/items/components/c11n_constants.pyc`.
The same `scripts.pkg` contains the season lookup in `setPlayerVehicle`
and the command references in `ActiveVehicleSeasonType.__updateServer`.
The original error trace recorded the method and argument count only.
Command `121` is inferred from this battle-entry path.

### Effective vehicle stats

The archive distinguishes displayed stats from effective stats in battle.
The historical calculation picks the crew role responsible for the stat and
averages effective skill when several crew members fill that role. The commander
adds a bonus to the other crew members. For a role at effective skill percentage
`s`, the wiki's examples use the multiplier `(0.5 + 0.00375 × s) / 0.875`.
Multiply a stat that improves by increasing, such as view range. Divide a stat
that improves by decreasing, such as reload duration. Treat the multiplier and
the commander's historical 10% contribution as research leads.

Direct modifiers such as optics or a rammer change a specific stat. The archived
equation places the equipment contribution after crew scaling. Ventilation,
food and crew perks can act through crew efficiency. Geometry and mass are
separate from role skills. The Loader affects the magazine reload in the
archived model, while the mechanism sets the interval between shots in the
magazine. Crew averaging, modifier order, equipment activation conditions and
the client UI's rounding all matter when comparing effective stats.

### Battle economy

The article's historical reward table separates participation, combat,
objectives and settlement. Training is excluded from those reward rules.

| Event family | Inputs described by the article |
| --- | --- |
| Participation and spotting | Credits for entering an eligible battle, scaled by tier. First detections generate rewards, with a larger award for spotting an SPG. |
| Direct and assisted damage | Damage from hits, splash, fire, ramming or ammunition rack explosions contributes. The archive distinguishes self-spotted, unspotted and ally-spotted targets. A portion of the reward for assisted damage is shared among eligible spotters. Combat XP also depends on the target's tier and type. |
| Criticals and kills | The archive awards XP for disabling a module or incapacitating crew, with special treatment for repeated damage after repair. It lists an XP bonus for the killing shot and for close-range damage. A vehicle disabled by full crew loss is treated specially when crediting its remaining HP. |
| Objectives and team result | Successful capture, capture defense, survival, team damage dealt, victory and special awards can affect settlement. The archive lists separate XP and credit treatments and historical rules for organized modes. |
| Modifiers and penalties | Vehicle and premium-account modifiers, first-victory bonuses, early departure and historical team-damage penalties affect the payout. Vehicle repairs and restocking are separate expenses. |

Combat XP accrues to the vehicle and is used for its progression. Free XP is
an additional cross-vehicle balance that can also be used for crew training.
The article gives a historical base award of 5% of earned XP and describes
gold conversion from eligible Elite vehicle XP. Crew XP goes to the
participating crew, subject to training and award modifiers. Current reward
rates, exceptions and mode-specific settlement need independent evidence.

### Server scoring and settlement

Battles freezes the [score for each vehicle](../src/battles/src/domain/score.rs)
at the round decision. The public rows include the team, hits, damage, kills,
assistance and base earnings. Each driver also gets their own interactions,
service bill and XP breakdown in a [native report](battle-results-wire.md).
The first enemy kill sets `isFirstBlood`. Each direct hit adds nominal shell
damage to `potentialDamageReceived`, independently of actual HP lost or
armor blocks. Both are interpretations of the recorded fields.
A player who leaves after destruction can retrieve the report from the garage
when the round ends. Leaving with a live vehicle before the decision, including
a disconnect, forfeits earnings. A technical result or a battle that ends
before combat has no payout or service charges.

The [reward calculation](../src/battles/src/domain/rewards.rs) uses estimates.
The [EU economy guide](https://worldoftanks.eu/en/content/guide/newcomers-guide/game_economy/)
and the historical table describe contributing actions. The
[replay results](battle-replays.md#post-battle-player-scores-and-rewards) give totals, with limited evidence for
how much each individual action is worth. For scale, an exploratory least
squares fit used the 26 complete 30-vehicle Random Battle results in the
sample directory and Wotlytics 1997. Across 810 vehicle rows, dividing
winning XP by 1.5 and fitting outcome, team damage, damage, sniper damage,
assistance, kills, detections, survival, penetrations and shots gave about
0.076 XP per HP dealt, 0.029 XP per assisted HP, 42 XP per kill and 10 XP per
detection. The sample mixes vehicles, rewards and client revisions. These
correlations cannot identify the production formula.

At the [default settings](../src/battles/src/domain/parameters.rs) the server
calculates base earnings as follows.

| Contribution | Combat XP | Credits |
| --- | --- | --- |
| Participation | 100 plus 0.004 per HP dealt by the team | 600 per vehicle tier |
| Enemy damage | 0.075 per HP | 7.5 per HP |
| Damage modifiers | 10% extra per higher target tier and 0.005 extra per HP at close range | None |
| Spotting, tracking and stun assistance | 0.032 per assisted HP | 3.5 per assisted HP |
| First detection | 10, doubled for an SPG | 400, doubled for an SPG |
| Enemy destroyed, critical hit, survival | 40, 2 and 20 respectively | None |
| Victory | Add 80, then multiply by 1.5 | Add 500 per vehicle tier |

Ally-spotted damage retains half the direct damage rate for the shooter.
Radio assistance is divided among eligible spotters. Tracking and stun
are credited independently. The [implemented medals](../src/battles/src/domain/rewards/achievements.rs)
use the client's record identifiers. Qualifying heroic and epic awards on a
loss or draw earn the winning rates under Courageous Resistance. The report
separates that increment. Conditions and tie breaks approximate the client
descriptions. Objective rewards, missions, event bonuses, mastery thresholds
and career dossier updates remain open.

[Accounts](../src/accounts/README.md#battle-settlement) applies the account,
vehicle and first-victory bonuses, awards Free XP and [Crew XP](crew.md#battle-xp-routing),
and charges for repairs and supplies. A repeated report request returns the
stored copy and cannot apply the payout again.

## In-arena communication

A player can send text to their team, to their assigned tactical unit, or
to both teams when **Allow chat with the enemy team** is enabled. Native
Training Rooms enable the global channel. The server checks the selected
audience for each send. The native palette gives team message bodies green,
squad bodies orange and global bodies white. Sender names use their own
relationship colors. [Client color definitions](references/wot-src/sources/res/gui/messenger.xml)

The radial menu, keyboard shortcuts, vehicle markers and minimap use the
Avatar's BW_CHAT2 base method. The client localizes predefined messages and
renders sounds, markers and replies. The server supplies the sender identity,
assigns ground marker IDs, checks targets against the player's observations
and routes directed commands to the relevant seats. Pings stay on the
sender's team even in an arena with global text enabled. The native Training
bonus settings omit tactical spam protection. The client can buffer bursts,
and the server bounds work per sender. During the countdown
each side sees its map- and mode-specific waypoints. Players can commit to
a waypoint and the server clears it when the countdown ends.
[Replay observations](battle-replays.md#native-battle-chat-commands-and-minimap-markers) ·
[Wargaming's battle communication guide][eu-communication]

## Visibility and replication

| Mechanic | Game mechanic | Server coverage |
| --- | --- | --- |
| Draw distance and tracers | Local rendering, the server's vehicle draw radius, minimap knowledge and tracer visibility are separate. [Wargaming Player Support][eu-spotting] gives a 565 m vehicle draw circle. The archive lists 564 m and describes historical camera-dependent rules for tracers from hidden vehicles. | **Implemented in Training.** Vehicle entities and live poses follow per-player visibility and the draw radius. Tracer delivery uses that visibility and remembers recipients for tracer stops. The detached artillery camera moves the vehicle draw circle and tracer viewpoint. Direct detection still originates at the hull and turret. See [vehicle replication](../src/battles/src/infrastructure/controls.rs) and [shot delivery](../src/battles/src/infrastructure/projectiles.rs). |
| View and spotting range | View range is an input to detection. A vehicle can spot an enemy itself up to 445 m, with proximity detection within 50 m even through cover. Extra view range helps detect concealed targets within the cap. See [Wargaming Player Support][eu-spotting]. | **Implemented in Training.** Pairwise detection uses effective view range, three-dimensional distance and scheduled checks. |
| Visibility checks and camouflage | Beyond proximity range, detection depends on line of sight and concealment. The archive describes view ports and target checkpoints, changes to concealment from movement, firing and vegetation, and how long a vehicle stays spotted. Its check intervals are explicitly flagged as outdated after 9.16. See [Wargaming's visibility system changes][eu-cadence]. | **Implemented in Training.** Each ray tests terrain, solid scenery and estimated foliage volumes. Fitted camouflage coefficients and hull movement determine the vehicle contribution. See [garage camouflage](camouflage.md) and [scene impacts](battle-replays.md#scene-impacts-and-gun-audio). |
| Radio range | A pair of allied vehicles can exchange their own observations within the sum of their signal ranges. Reports can supply minimap position and health beyond draw range. [Wargaming’s Tank Coach](https://worldoftanks.eu/en/content/guide/tank-coach-video-guides/tank-coach-spotting/) and [Player Support][eu-spotting]. | **Implemented in Training.** Both radios must work. Each source shares its own sightings directly with its radio peers. A third vehicle can hear the same report when it has its own link to the source. |

### Detection, concealment and delivery

The observer alternates between its roof and rotating gun-mount ports. Six
target points are fixed to the hull, including the neutral gun mount. The
rotating mantlet supplies a seventh point when the turret turns. The supplied
client's `items/vehicles.py` constructs the six fixed points from collision
bounds and separately defines the moving port. Wargaming demonstrates both
mantlet points at 2:24–2:58. [PC vehicle spotting video](https://www.youtube.com/watch?v=P7WBstbZJt8&t=144s)

Proximity detection uses three-dimensional distance and bypasses sight rays.
Beyond that distance, one clear checkpoint within
`view − (view − proximity) × concealment` is sufficient. The maximum
spotting distance limits the result. Long sightlines test loaded terrain tiles and
foliage placements, which bounds work even when Admin increases the range.
For example, 500 m view and 20%
concealment yield a 410 m threshold, compared with 366 m for 445 m view.
The default direct spotting limit is 445 m in both cases. [Wargaming Player Support][eu-spotting]

Hull translation and ordinary hull turns select moving concealment. Turret
traverse preserves stationary concealment. Training's stationary reference
allows 0.02 m of uncommanded displacement and 0.1° of yaw before detecting
movement. Both tolerances are adjustable under Battle parameters. A powered
advance or commanded hull turn can register below these thresholds. A slow
coast accumulates against the rest position. A vehicle whose current resource
marks rotation as stationary can pivot with small suspension displacements.
[Strv replay measurements](battle-replays.md#strv-103b-siege-transitions)

The gun's `invisibilityFactorAtShot` applies
after each successful shot, which triggers a check on the next arena update.
In the inspected EU build `2.4.2.0 #1007`, the three SU-152 guns retain
14.3%, 19% and 20%. A burning tank loses its vehicle-specific
`invisibility/firePenalty` until the fire ends. Cover continues to apply.
The firing penalty defaults to five seconds. The older PC written guide
describes several seconds, and the later video describes a brief reduction.
The exact EU server duration remains unmeasured.
[Wargaming PC written guide](https://worldoftanks.com/en/content/player-guide/written-guide/survival-guide-crew-skills/),
[PC vehicle concealment video][eu-concealment-video],
[PC foliage concealment video](https://www.youtube.com/watch?v=pZVWmHQVuVI&t=325s)

Foliage within 15 m of the observer is transparent. Along each sight ray,
vegetation farther from the observer adds up to 80% cover. When the target
fires, only its strongest nearby plant contributes, scaled by the fitted
gun's firing multiplier. More distant plants retain their full value.
Commander's Vision System scales the resulting foliage cover and the moving
enemy's vehicle concealment independently. Total concealment is capped at
100%. A broken railway carriage continues to block sight where its damaged
metal body remains. The invisible hull collision helper is excluded from sight
rays. Crown shapes and vegetation density classifications are estimated from
client assets. [Resource extraction](resources.md),
[Commander’s Vision System](https://wargaming.net/support/en/products/wot/article/33291/)

A published August 2026 PC test placed a stationary ELC behind three 25%
trees, all within 15 m. The scout had 431 m view and a boosted Commander's
Vision System. The ELC's 31.12% concealment dropped to 7.78% after firing.
The strongest tree then contributes `0.25 × 0.25 × 0.80 = 0.05`.
The resulting 382.31 m threshold reproduces detection at 382 m and concealment
at 384 m. The archived wiki's constant 30% would yield 378.50 m in the same
case. The regression runs the foliage query and direct detection together.
[Recorded PC experiment](https://gall.dcinside.com/board/view/?id=worldoftanks&no=4332522&page=1),
[regression](../src/battles/src/infrastructure/obstacles/foliage.rs)

Each observer retains its own sighting for ten seconds after losing detection.
An observer’s spotting-duration bonus and the target’s visibility-duration
modifier adjust that report independently. Designated Target extends a report
only if the observer aimed at the target on its last successful check. The
Training default uses a 10° maximum angle from the gun, adjustable from 0 to
180° in Battle parameters. Wargaming describes the gun sector at 8:41 in
[Explaining Mechanics: Concealment](https://www.youtube.com/watch?v=rgEE7L7jXvI).
The exact current server treatment of elevation is unmeasured.

While the observer lives, a direct
radio link gives its allies access to the report. When the observer dies,
allies who received its last transmission retain the contact for the remaining
duration. A later listener cannot receive the dead vehicle’s report. The
[archived PC mechanics guide](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Spotting_Duration)
documents retention after a spotter’s destruction. The choice to preserve its
last recipients is inferred from that rule and direct radio sharing.

Friendly vehicles can also be seen visually when a radio is out of range or
destroyed. Losing both visual and radio contact freezes the last reported
allied marker. Each seat receives native Vehicle creation, minimap position
and health updates according to these visibility rules.

Sixth Sense alerts the target three seconds into a continuous spotted period
by default. A trained alert-delay modifier changes the deadline. The server
checks the commander when the alert falls due and rearms when the target goes
dark. A new spotter can acquire the same target without resetting its alert.
A delivered alert activates the trained Threat Search view-range bonus. The
five-second window defaults to 50 ticks and is adjustable in Battle parameters.
[Wargaming’s Tank Coach](https://worldoftanks.eu/en/content/guide/tank-coach-video-guides/tank-coach-spotting/)

Under **Admin → Battles → Battle parameters → Spotting**, the default
distance bands end at 50, 150, 270 and 445 m and must increase. Checks
run every 1, 3, 5 and 7 arena ticks respectively, with 100 ms per tick.
These are configurable approximations to Wargaming's post-9.16 behavior,
which doubled short-range check frequency and added simplified distant
checks. Battles runs complete checkpoint tests at each interval. Production
intervals and the distant shortcut are unpublished. The default observer
port alternation, retention, Sixth Sense delay and firing penalty are 20,
100, 30 and 50 ticks. Draw radius defaults to 565 m. Nearby foliage distance
defaults to 15 m, with 0.5 leafy cover, 0.25 leafless cover, 0.8 maximum
foliage cover and 0.4 crown base. Nearby cover retained after firing accepts
−1 to 1. Negative values select the gun resource (default −1), while 0–1
specifies a fixed fraction. All parameter definitions publish their bounds.
[Visibility system update][eu-cadence],
[battle parameter definitions](../src/battles/src/domain/parameters.rs)

The player who first spots an enemy receives the first-spot ribbon once per
battle. A new personal detection also feeds the Improved Radio Set sound.
If multiple observers first detect the same vehicle on one simulation tick,
the server uses the lowest spotting vehicle entity ID to break the tie.
When a shooter relies on a radio contact, the server divides the actual enemy
HP lost among the spotters who supplied it. Remainder HP goes to spotters in
entity-ID order. Self-spotted damage gives no radio assist. The live HUD
shows the assist to eligible spotters with a visible vehicle or a live minimap contact.
A scout viewing their own wreck keeps personal enemy reports until expiry and
can receive assistance earned on that report. A dead player following a
teammate suppresses those personal ribbons. The EU replay
measures the owner's events. Simultaneous tie-breaking, award rounding and
the production server's precise feedback delay remain unmeasured.
[Nordskar and Glacier replay evidence](battle-replays.md#first-spotting-radio-assistance-and-artillery-draw-distance)

### Vehicle-specific spotting mechanics

The March 2025 archive covers ordinary detection and stationary equipment.
Training also uses the vehicle’s mode-specific `isRotationStill` flag.
The entry points below were checked against the installed EU `2.4.2.1 #1011`
`scripts.pkg`, including its compiled input handler and entity and component definitions.

| Vehicle | Retail behavior | Training coverage |
| --- | --- | --- |
| Strv S1 and Strv 103B | Hull traverse in Siege Mode preserves an active Camouflage Net and Binocular Telescope. [Wargaming's Strv S1 guide](https://worldoftanks.eu/en/news/specials/strv-s1-october/) | The client sends `Avatar.vehicle_changeSetting(SIEGE_MODE_ENABLED, enabled)` with setting `3`. Manual hydraulic tank destroyers with a stationary-rotation siege profile use their fitted switch times. Entering and leaving brake the tracks. Once in siege, a pivot preserves the camouflage net, binoculars and stationary concealment. Translation resets the equipment timers. The owner sees the switch countdown and visible Vehicle entities carry the current mode. [EU replay](battle-replays.md#strv-103b-siege-transitions) [Battle controls](../src/battles/src/infrastructure/controls.rs), [spotting update](../src/battles/src/infrastructure/spotting.rs) |
| WZ-219 | The IRST scans a narrowing sector. Detected opponents and the operator first see each other's warning icons. Full mutual spotting can follow. [Wargaming's WZ-219 guide](https://worldoftanks.eu/en/news/general-news/2-4-new-tier-11-tanks/) | EU owner replays show the incoming warning turning on and off, an anonymous in-sector indication, and a separate enemy-ID callback on detection. Training does not yet handle the component’s owner-only activate and deactivate calls. Their upstream encoding still needs a bidirectional capture. [Replay records and client definitions](battle-replays.md#wz-219-infrared-search-and-track) |
| leKpz Borkenkäfer | Activating the Laser Target Designator marks the next shot. A hit on a spotted enemy extends its spotted time and increases incoming shell damage. A blind hit displays a position marker. [Wargaming's leKpz Borkenkäfer guide](https://worldoftanks.eu/en/news/general-news/update-2-0-tier-11-tank-destroyers-light-tanks/) | The client's `TargetDesignatorController.tryActivate` owner cell method has no Training handler. Its special shot and blind-hit marker require owner dynamic-component input. The [Karelia replay](battle-replays.md#borkenkäfer-laser-target-designator) records ability activation, cooldown and a 12.5 s mark. [Registered battle controls](../src/battles/src/infrastructure/mercury/cell.rs) |

## Native battle feedback and postmortem view

Arcade hides shot results, critical feedback and damage logs from the shooter
when the target has no visible Vehicle entity. A tracer still ends at a tank
impact. The victim keeps damage, critical and blocked-damage feedback.
The arena publishes roster death metadata to all players so the kill feed and
minimap can update even when the destroyed vehicle is out of draw range.
Arcade creates a wreck at its current position with destroyed health whenever
it enters the viewer’s draw radius, including wrecks the viewer never spotted
while alive. The wreck leaves the view outside that radius and reappears when
it comes back within range. It does not report contacts or trigger Sixth Sense.

On entering an arena the [client’s postmortem component](references/wot-src/sources/res/scripts/client/avatar_components/avatar_postmortem_component.py)
sends `Avatar.setSendKillCamSimulationData(BOOL)` once its settings have
synced. It requests simulation data for the simple and analysis views. The
[Avatar definition](references/wot-src/sources/res/scripts/entity_defs/Avatar.def)
declares `shouldSendKillcamSimulationData` as an owner-only property. Battles
starts each Avatar with this preference off and accepts changes before
`setClientReady`. Only the sender receives the changed property. Duplicate
values and bytes outside `0` and `1` leave the preference unchanged.

The [Training and Random arena settings](../src/battles/src/infrastructure/wire.rs)
omit `postmortemSettings`, so the [client default](references/wot-src/sources/res/scripts/common/constants.py)
keeps `killcam` off. These modes do not send a killing shot reconstruction
through [KillCamDataComponent](references/wot-src/sources/res/scripts/client/KillCamDataComponent.py).
The EU `v.2.4.2.2 #1018` client (`WorldOfTanks.exe` SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`)
has the setter in its compiled postmortem component. The [cell binding](../src/battles/src/infrastructure/mercury/cell.rs)
and [property encoder](../src/battles/src/infrastructure/wire/controls.rs)
use the one-byte fields validated against its bundled definitions.

A destroyed player can cycle through living teammates or return to their wreck.
On a switch the server creates the visible tanks, moves the Avatar to the
selected tank, and attaches it there. The native postmortem camera follows the
moving hull and lets the spectator rotate the view. Entity visibility, tracer
visibility and minimap contacts follow the selected vehicle. The target's
`OwnVehicle` component supplies its HUD state, including health, ammunition
and reload updates. Sixth Sense is delivered through the followed vehicle. A
dedicated observer also receives its incoming hit directions and battle damage
feedback. The client reserves shot-result voice cues for the firing player.

A dedicated observer starts on a living ally, preferring a ready tank in roster
order. It can subsequently follow either team. If a followed vehicle dies or is
removed, the server selects a surviving ally or returns the viewer to their own
vehicle. A dedicated observer can press Space to use a driver's camera
when the client supplies its mode, aim point and zoom. QuickyBaby detaches
the artillery camera and moves it to the chosen aim point. With an observer
in the roster it also sends a [`Vehicle.setRemoteCamera` sample](../bots/wot-client/src/infrastructure/controls.rs)
alongside strategic aim and when its normal aim point changes. On returning
to normal view it can derive a point along the gun from its own pose.
In strategic or artillery view,
the observer's camera can move in world space while the selected tank
continues to supply visibility and HUD state. Returning to follow view
reattaches the Avatar to the hull. When a driver disconnects, first-person
observers return to follow view and can continue watching the living tank.
The arena keeps that tank’s health, module damage and repairs current on the
spectator’s HUD for as long as it remains selected. See the [replay evidence](battle-replays.md#postmortem-target-switches-on-munich-glacier-and-pilsen).

Readiness persists for the rest of the battle once a combatant has connected
and reported ready. Destruction sets the roster's killed state independently.
The native scoreboard dims a destroyed tank and uses a red cross for its
status. A departing player's vehicle brakes and stays in the simulation. When
the last connected combatant on a team leaves, its living tanks are destroyed
and the client shows its localized lost-in-battle message. A temporary
session counts as a connected combatant under the same rules as a garage
session. If only bots remain, play continues until the ordinary elimination
or time-limit condition. Departures that leave no surviving team produce a
technical draw. A decided round retains its result and timer.

### Vehicle countdowns at destruction

When a vehicle reaches zero HP, its module repairs, gun and magazine reloads,
consumable cooldowns, HP regeneration, stun, fire, drowning and overturn
recovery stop. A lethal fire tick takes precedence over a module repair due
on the same simulation tick. If several vehicles burn out together, the server publishes
each roster death before the round result. If both teams lose their last vehicle, the
result is a draw. The wreck retains its broken modules, remaining
shells and consumable quantities. Other vehicles continue their own countdowns.

The server sends the driver and anyone following the vehicle an explicit
zero-duration row for each active track, engine or fuel-tank repair. The
client applies these rows individually. The server queues them before the
fatal health update because the destroyed damage panel ignores subsequent
repair events. A spectator watching a disconnected driver receives the final
HUD update before the camera switches to a surviving tank.
[OwnVehicleBase](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py#L91),
[ModulesCtrl](references/wot-src/sources-as3/gui_battle/scripts/net/wg/gui/battle/views/damagePanel/components/modules/ModulesCtrl.as#L175) and
[ModuleRepairAnim](references/wot-src/sources-as3/gui_battle/scripts/net/wg/gui/battle/views/damagePanel/components/modules/ModuleRepairAnim.as#L185).

### Drowning

The driver's water warning has three levels. Caution shows the water icon.
Danger starts a ten-second countdown. Returning to caution or dry ground
cancels the deadline, so a later deep immersion gets a fresh countdown.
The driver and anyone following that vehicle receive `OwnVehicle.drownLevel`.
Every transition carries the current arena time. Only danger supplies a nonzero
end time. Entering the arena or switching the postmortem camera during danger
uses the remaining time. Finishing the round clears an active warning for both
the driver and followers. [Client timer handler](references/wot-src/sources/res/scripts/client/Avatar.py#L1341)

Battles tests the installed map's rectangular horizontal water surfaces against
the transformed vehicle water sensor. The client places its underwater sensor
at the mounted turret pivot. The simulation starts caution when water rises 8 cm
above half the critical sensor height. It clears caution when the water falls below
that half-height point. These estimated thresholds reproduce all six transitions at
the recorded 100 ms positions in the Leo's two immersions in Abbey replay 1787.
The production thresholds on other vehicles remain unverified. If the pivot is
unavailable the server estimates the critical point from the configured engine compartment dimensions
and hull bounds. [Water sensor assembly](references/wot-src/sources/res/scripts/client/vehicle_systems/model_assembler.py#L529) · [Abbey recording](https://wotlytics.com/api/v1/replays/1787/download/)

At expiry the crew becomes inactive and the hull keeps its remaining HP. All
players receive the roster death with reason 5. Clients with the vehicle in view
then receive `Vehicle.isCrewActive=false`. The driver and followers also receive
final `vehicleHealthInfo` with the retained HP, inactive crew and death reason.
Lakeville replay 1665 shows the visible ally's roster death, then inactive crew,
with 770 HP remaining. [Vehicle crew setter](references/wot-src/sources/res/scripts/client/Vehicle.py#L724) · [Avatar health handler](references/wot-src/sources/res/scripts/client/Avatar.py#L1113) · [Lakeville recording](https://wotlytics.com/api/v1/replays/1665/download/)

Training credits the most recent shot that keeps a track disabled through expiry.
Otherwise it credits the vehicle whose powered push carried the victim into
deep water. The simulation follows the unpowered coast or fall after contact
breaks, and clears that attribution once the victim comes to rest or drives
again on supporting tracks. With neither cause the victim is its own killer.
Wargaming documents tracking and pushing credit. This movement-based rule and
the priority of competing attackers are inferences awaiting a matching replay. [Tracking credit](https://worldoftanks.eu/uk/content/docs/release_notes/release-notes-93/) · [Physics kill credit](https://worldoftanks.eu/ru/content/docs/release_notes/release-notes-86/)

Under **Admin → Battles → Battle parameters → Drowning**, drowning is enabled by
default. The caution-height ratio defaults to 0.5 and accepts zero through one.
The entry margin defaults to 0.08 m and accepts nonnegative physics distances.
Submersion time defaults to 10 seconds and accepts zero through the technical
limit of the arena clock. A zero timer defeats the crew on the first deep tick.
[Official survival guide](https://worldoftanks.eu/en/content/guide/newcomers-guide/how_to_survive/) · [Drowning rule](../src/battles/src/domain/drowning.rs)

### Consumables

Training projects installed repair kits, first aid kits and fire extinguishers
into the battle HUD. Repair kits restore damaged modules, and first aid restores
injured crew and clears stun. An automatic extinguisher activates when a fire
starts and the item is ready. The current item definitions supply cooldowns and
reuse counts. Activation requires a living player in an active round, a fitted,
ready item and an applicable condition. The [tank](../src/battles/src/domain/vehicle.rs)
updates the fitted item's remaining uses and cooldown only after applying an effect.
The [arena adapter](../src/battles/src/infrastructure/consumables.rs) uses that
effect to update visible vehicles and the driver's HUD. See the
[replay and client-definition evidence](battle-replays.md#battle-hud-events-in-lakeville-and-live-oaks).

## Movement, aiming and projectiles

| Mechanic | Game mechanic | Server coverage |
| --- | --- | --- |
| Movement and physics | Engine power relative to mass, suspension, surface resistance and slope govern acceleration and traverse. Forward and reverse limits constrain powered speed. The article also covers physical interactions such as falling and drowning. | **Partial.** Training resolves mounted mobility modifiers, simulates terrain-aware driving and replicates vehicle pose and chassis motion. See [Training movement coverage](#training-movement-coverage). |
| Aiming | Player aiming includes arcade and sniper views, target lead, auto-aim, penetration feedback and a strategic view for SPGs. Gun traverse, elevation and flight time affect where a shot can land. | **Partial.** World and relative aim points use the loaded shell's speed and gravity to calculate gun elevation. Explicit gun angles and the native auto-aim lock use the same traverse limits. The lock follows the currently spotted target's hull pose. The native gun marker computes the penetration preview from the aimed-at vehicle and selected shell. The strategic camera workflow still needs a live-client comparison. See [turret and reticle evidence](battle-replays.md#turret-and-reticle-replication). |
| Accuracy and dispersion | The aiming circle represents dispersion. Movement, traverse and firing can widen it, and it contracts as the gun settles. The server's shot distribution determines the shot direction within that model. | Training models movement, hull and turret traverse, post-shot bloom, gun damage and gunner injury. Each shell samples the current circle once. Disabling **Combat RNG** sends the shot down its center. See [shot dispersion](#shot-dispersion). |
| Ballistic trajectory | Flight time and projectile drop affect target lead and the ability to hit over terrain. EU replays record curved flight for direct-fire shells. | **Implemented in Training.** The launch uses the shell's configured speed, gravity and effective range. The server sweeps the elapsed path through terrain, cover and interpolated vehicle armor poses on the movement timeline. A tank can enter or leave an active shell's path. The first reached contact controls damage and continuation. See [projectile flight](#projectile-flight) and [direct-fire replay evidence](battle-replays.md#direct-fire-ballistics-in-the-mines-replay). |
| Damage per shot and per minute | Nominal damage per shot describes one hit. Sustained damage also depends on the gun's firing cycle, including time between shots within a magazine and the time to replenish it. | **Partial.** Training tracks rounds and supports single-shot, magazine and autoreloading cycles, plus shell selection and manual magazine reload. Live damage and reload modifiers can change actual sustained output in the official game. See [ammunition state](../src/battles/src/domain/ammunition.rs). |

### Driving and gun control

- The archive's traverse model scales the nominal yaw rate by ratios for
  installed versus stock engine power, hard-ground versus current resistance,
  and stock versus current mass. It also distinguishes turning about the
  vehicle center from steering around a track. Compare those relationships
  against speed and turn-rate measurements on each surface. The physics
  section describes traction loss, sideslip, handbrake turns, steep grades,
  airborne motion, rollover, vehicle pushing and water-depth hazards.
- Arcade view aims from a raised third-person camera. Sniper view aims from
  near the gun with magnification. That separation can change what the
  camera sees around an obstacle and what the gun can reach. The archive
  describes auto-aim following an aim point on a spotted vehicle even
  behind solid cover, with manual lead still needed for motion. A hit
  depends on what the shell intersects during flight. The gun's ballistic
  path can clear an obstacle that blocks the camera line of sight. The archive
  describes automatic elevation correction while aiming at a highlighted
  target and a projected dispersion ellipse for strategic SPG aiming.
  The [native gun marker](references/wot-src/sources/res/scripts/client/AvatarInputHandler/gun_marker_ctrl.py)
  gets collision details for the vehicle at the aim point and estimates
  penetration using the selected shell. Dispersion, incidence angle and
  intervening surfaces can change the eventual hit.
- The client reticle, server marker, rendered tracer and authoritative
  collision describe different stages of a shot. The server marker reflects
  the latest aim state received by the client. Latency and prediction can
  make the views diverge. Compare the command, gun pose, tracer and impact
  together when validating the gun path.
- For a fixed magazine of `N` rounds, the steady-state cycle is the full
  magazine reload plus `N - 1` intra-magazine intervals. Nominal sustained
  DPM is damage per shell multiplied by rounds per minute. Burst damage
  depends on how many rounds are available for the current engagement. The
  archive also describes a first-shot comparison that credits an already
  loaded gun at the start of the time window.

### Shot dispersion

The fitted gun specifies its fully aimed radius in metres at 100 m. Accounts
converts this to the client's base angle with `atan(radius / 100)`. The client
draws a circle of radius `range × dispersion`. For example, a gun rated at
0.32 m covers approximately 0.96 m either side of the aim point at 300 m
when fully aimed. [Archived accuracy guide](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Accuracy_and_Dispersion)

Battles multiplies actual forward or reverse speed, hull turn rate and
turret turn rate by the fitted suspension and gun coefficients. The squares
of these terms add to the squared firing penalty. The square root of one
plus that sum gives the instantaneous spread factor before equipment and
crew adjustments. Spread grows immediately to that floor. Above it, the
previous spread decays by `exp(-elapsed / aimingTime)`. One aim-time
interval therefore leaves about 37% of the previous spread, down to the
current floor. Smooth Ride reduces movement bloom and Snap Shot reduces turret
bloom according to the participating crew members’ perk levels. Gunner seats
share the average Snap Shot training level. See the [EU crew guide](https://worldoftanks.eu/en/content/guide/game-mechanics-and-achievements/crew-training/). Gun laying
drives shorten aim time, sights reduce overall spread, and stabilizers reduce
bloom. A damaged gun widens the circle by its resource-defined multiplier.
Injuring a gunner slows recovery and increases spread until the seat is treated.
The [EU collision mesh survey](#crew-seats-and-remaining-hull-hp) found no
authored gunner surface. Projectile-driven gunner injury still needs live validation. Vehicle-specific
accuracy modes and additional crew bonuses remain open.
A successful shot uses the pre-shot spread, then widens the
circle for the next round. See the [aiming model](../src/battles/src/domain/vehicle/aiming.rs)
and [Mines replay and client evidence](battle-replays.md#dispersion-after-firing).

Training draws a radial offset from a folded normal distribution with a
default standard deviation of half the circle radius. A draw past the edge
gets one uniform radial reroll. The bearing is uniform. Wargaming later
reduced the share of shots in the innermost of ten rings from about 16% to
10%, moving the difference to neighboring rings. Training approximates that
change by moving some inner-ring draws into the next ring. The current EU
server's exact sampling law is unpublished. The tracer and collision simulation
use the same sampled direction for the lifetime of the shell. Gravity,
traverse limits and intervening cover still apply to centered shots.
[Wargaming's 9.6 announcement](https://web.archive.org/web/20150208203303/http://worldoftanks.ru/ru/news/pc-browser/1/accuracy_9_6/) ·
[Shot sampling](../src/battles/src/domain/shot_dispersion.rs)

### Per-battle simulation parameters

Player Administration stores each administrator’s named setups and successful
dashboard launches in PostgreSQL. Both collections store the map,
duration, simulation parameter values, teams, player seats, bot behaviors, connector names and tank
configurations. Ready garage tanks include their current loadout and any
admin edits. Saving a draft with an unavailable garage tank retains its
inventory selection and existing edits. Names are unique ignoring case and
surrounding spaces. The dashboard lists all starts in reverse order, 30 per page.

Reopening Battles restores the latest recorded launch.
Explicitly loading a saved or historical setup asks for
confirmation and fetches current player availability before replacing the
form. Offline players keep their seats. Refresh players after they reconnect
or return to the garage. The panel lists launch blockers and the gateway
rechecks every player before preparing the battle. Reset clears the form.

Every adjustable mechanic and hardcoded gameplay tuning value owned by
Battles belongs in the admin Battle parameters panel. Define validated
defaults and ranges with the mechanic and pass the chosen values at launch.
Protocol identifiers, mathematical constants, resource definitions and hard
safety ceilings remain implementation details.

Battles owns the defaults and ranges in
[parameters.rs](../src/battles/src/domain/parameters.rs). The admin dashboard
can override round timing, spotting, gravity and drive response, hull contacts
and rollover, ramming damage, ballistic integration, armor and device damage, track repair,
fire, and tracer visibility. The validated values travel with the battle launch
and are shared by simulation and replication for that arena. Native Training
Rooms use the same defaults.

The dashboard takes the field limits from the server. Use only technical
constraints for per-battle minimum and maximum values. These include numeric
representation, protocol fields, required invariants, and bounded server
work. Settings may produce unrealistic gameplay or a broken simulation as
long as the server handles them safely and continues serving other battles.

Integer intervals use their Rust storage limits. Spotting intervals accept up
to 4,294,967,295 ticks and fire accepts up to 255 ticks. Loading, countdown,
active play and results share the arena's 429,496,729-second clock budget.
Spotting distances must remain strictly ordered from proximity through
maximum range. Distance checks use the largest `f32` value that can be
squared without overflow.

Decimal settings accept fractional input and round to `f32` precision.
Fractions and cosines use their mathematical ranges. The track repair
multiplier uses the 120-second maximum base repair time when calculating
its upper limit. The configured ballistic segment count is bounded at 640
and each damage roll at 12 samples. Device hits use the capacity of the
strike buffer. The ballistic step accepts up to the arena clock budget
divided by the maximum segment count.

The 60 Hz physics step and single-precision collision geometry determine the
physics limits. Geometry uses a minimum fallback collider half extent of
1 mm and a scale of approximately 8.39 km as its upper bound. The server
derives its linear velocity limit from that distance per step and its angular
velocity limit from half a turn per step. Signed gravity is limited to the acceleration that
can change velocity by the linear speed limit in one step, approximately
30.2 million m/s² in either direction. Positive values pull down and
negative values pull up. Fallback mass bounds keep the mass-to-volume ratio
and squared momentum representable.

Suspension frequency, damping, and track response accept values beyond the
stable range of the integrator. Track forces use wider intermediate
arithmetic and cap the result using the per-step velocity limit.

The native movement bitmask identifies commands. Shell ballistics and equipped
vehicle performance come from the resource bundle. Tracer delivery uses the recipient’s Vehicle visibility, camera position and the source vehicle’s artillery class.

#### Aiming

Under **Aiming**, **Auto-aim turret offset multiplier** defaults to 0.5 and
accepts any finite `f32`. **Auto-aim longitudinal offset limit (hull lengths)**
defaults to 0.2 and accepts finite nonnegative `f32` values. The first scales
the local turret offset from the hull-centred aim point. The second limits
the fore-and-aft part of that offset. The lock follows the target's current
pose as spotting updates. Physical cover can still intercept a shot.

| Accuracy parameter | Default | Supported values and effect |
| --- | ---: | --- |
| Shot spread standard deviation | 0.5 | Any finite nonnegative `f32`, in units of reticle radius. Zero centers every shot. |
| Bullseye radius | 0.1 | Zero through one, as a fraction of reticle radius. At either endpoint redistribution has no effect. |
| Fraction of bullseye shots kept in the center | 0.625 | Zero through one. The remaining draws move into the adjacent ring, bounded by the reticle edge. |
| Injured gunner efficiency | 0.57 | Any positive finite `f32`. A healthy gunner contributes 1. Dispersion and aim time scale inversely with the mean efficiency of the gunner seats. |

#### Engine audio

The driver receives relative RPM in `Avatar.ownVehicleAuxPhysicsData` and
`Avatar.ownVehicleGear` whenever the gear changes. Both updates use the same
battle tick. The server approximates gear selection from the fraction of top
speed in the current direction. RPM rises across each gear's speed band and
returns toward the low end on an upshift. At low travel speed, a pivot uses
first gear and bases RPM on the fraction of maximum traverse rate. Stopping
resets the driver to neutral. See the
[EU replay comparison](battle-replays.md#driver-engine-audio-from-eu-replays-on-2026-11-27-and-2026-11-29).

| Admin → Battles → Battle parameters → Engine audio | Default | Range |
| --- | ---: | --- |
| Idle relative RPM | 0.20 | 0–1.2 |
| Relative RPM at start of gear | 0.30 | 0–1.2 |
| Relative RPM at end of gear | 1.00 | 0–1.2 |
| Neutral speed and turn-rate fraction | 0.02 | 0–1 |
| Second gear speed fraction | 0.27 | 0–1 |
| Third gear speed fraction | 0.52 | 0–1 |
| Fourth gear speed fraction | 0.80 | 0–1 |

Gear thresholds must increase strictly, and fourth gear must begin below
1, so every active RPM ramp has a positive width. Training Rooms use the
defaults.

### Gameplay settings

In **Admin → Battles → Battle parameters**, **Gameplay** appears above the
technical settings. These controls apply to players and bots
where the mechanic applies. Native Training Rooms use the defaults.

| Setting | Default | Behavior |
| --- | --- | --- |
| Spotting system | Arcade | Arcade uses direct detection, concealment, radio sharing, and the vehicle draw radius. Everyone visible delivers every present combat vehicle across the map, including bots, regardless of range, cover, or radio links. It skips detection and Sixth Sense. Fog of war is disabled in the menu and rejected by the server. |
| Horsepower multiplier | 1 | Scales equipped engine power for acceleration and scenery pushing. Zero disables engine power. Accepts finite values from zero through the largest finite `f32`. |
| Hull rotation speed multiplier | 1 | Scales the equipped chassis base rotation rate and its chassis-specific traverse limit before terrain and steering effects. Zero removes powered hull traverse. Accepts finite values from zero through the largest finite `f32`. The physics angular speed ceiling still applies. |
| Turret rotation speed multiplier | 1 | Scales the fitted horizontal traverse rate within the vehicle’s yaw limits and collision clearance. Zero holds the current yaw. Accepts finite values from zero through the largest finite `f32`. Gun elevation keeps its fitted rate. |
| Allow chat with the enemy team | On | Both teams can use global text chat. Turning this off restricts text chat to the allied team and tactical unit. Native Training Rooms enable global chat. |
| Friendly fire | Off | Turning it on allows teammate damage from direct fire, artillery splash and ramming. Allied hulls obstruct shots in both modes. HE passes through a living protected teammate’s gun barrel. A returning shell or the shooter’s own artillery splash can damage or destroy the shooter in either mode. |
| Reload time multiplier | 1 | Scales the fitted gun's full reload, intra-clip delay, forced shell-change reload and autoreload stages. Zero makes timers ready immediately, with reloads processed on the normal simulation update. Accepts finite values from zero through the largest finite `f32`. Effective durations are capped at the arena clock limit. |
| Shell velocity multiplier | 1 | Scales each fitted shell's muzzle velocity for projectile flight, aiming and tracers. Zero removes initial motion, with gravity still acting on shells that use it. Accepts finite values from zero through the largest finite `f32`. Effective speed is capped to keep the aiming calculation finite. |
| Vehicle speed limit | On | Turning it off bypasses the forward and reverse governors at full throttle. Half- and quarter-speed commands still use their configured cruise speeds. Traction, drag, and the solver's velocity ceiling still apply. |
| Unlimited ammo | Off | Shell types with a positive starting count have a fixed in-arena stock of at least one full magazine. Shots consume loaded rounds and follow the fitted gun's normal reload, magazine, and autoreload timing. Counts in the garage are independent of the arena. |
| Max HP | Off | Every combat tank starts at 32,767 HP and has the same maximum. This overrides loadout health. The ceiling comes from the client's signed 16-bit current HP field. |
| Regeneration | Off | A living tank recovers all missing hull HP after the delay. Each actual HP loss restarts the timer. Module and crew damage, fire, and other status effects keep their usual behavior. Lethal damage destroys the tank and cancels recovery. |
| Regeneration delay (seconds) | 10 | Whole seconds from 0 through 429,496,729, the arena clock limit. Zero permits recovery on the same tick after all damage due on that tick has resolved. |
| Weight multiplier | 1 | Scales mass for Rapier contacts and the drive power-to-weight calculation. Accepts positive finite `f32` values. Effective mass is clamped to the solver's mass range described above. |
| Combat RNG | On | Turning it off removes shot dispersion. Every shell leaves along the center of the current server gun marker and uses nominal penetration and damage at the impact distance. Each eligible module or crew hit reached by the projectile or spall takes its calculated damage regardless of the hit-chance roll. The shell’s resource-defined protection lists still apply. Hit geometry, armor, damage curves, and device-strike limits still apply. Engine ignition is a separate check that triggers at 50% chance or higher in this mode when the ignition damage threshold is met. |
| Disable module damage | Off | Turning it on prevents module damage from shells, explosions, ramming and falls, including track damage, module-triggered fires and ammo rack detonation. Hull HP damage, crew injuries and stun follow their usual rules. |

Players, bots and their wrecks have dynamic rigid bodies. A destroyed tank
retains its mass, pose and momentum. It can roll, be pushed and strike other
vehicles or scenery at zero HP.

The client reads `COMMON_CHAT` through `messenger.ext.isBattleChatEnabled(True)`
when enabling the global channel. Training arena entry adds or removes this
capability in `arenaExtraData.bonusCapsOverrides` for the selected chat setting.
The local EU client’s `scripts.pkg` contains the corresponding names in
`scripts/client/messenger/ext/__init__.pyc` and `scripts/client_common/ClientArena.pyc`.

With **Friendly fire** off, Training arena entry adds both `NO_ALLY_DAMAGE`
and `CUSTOM_ALLY_DAMAGE_EFFECT`. With it on, entry removes both capabilities.
The client checks the pair to choose the
ally-specific impact sound and directional hit presentation. The registered
EU client `v.2.4.2.1 #1011` (executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`)
contains both names in `scripts.pkg` under `scripts/item_defs/bonus_caps_config.xml`.
An EU Random Battle recording shows the protected recipient receiving a
blocked direction indicator with nominal AP damage and zero HP damage on the
vehicle impact. Another records an allied artillery stun from a shell
exploding nearby. Training sends a visible protected hit to the shooter
with the direct-projectile flag, which the client uses for its ally-hit
message. In the Cliff recording, AP passed through a screen and device on
the living teammate before the hull stopped it. The shooter received those
contact flags and the teammate lost zero HP. [Replay records](battle-replays.md#friendly-hits-and-artillery-stun-in-eu-random-battles)
and [client sound selection](references/wot-src/sources/res/scripts/client/helpers/EffectsList.py#L1007).

### Vehicle position snapshots

Every 100 ms, Training sends each recipient a snapshot with `TickSync`, the
hull-relative Avatar pose, and detailed poses for their own vehicle and every
other vehicle visible to them, including parked vehicles. Mercury includes
pending ACKs on outgoing traffic. Turret angle properties have their own
delivery path.

### Training movement coverage

Accounts resolves equipped engine and module mass, chassis and terrain
parameters, optional-device mass and applicable equipment category bonuses
when preparing the Training roster. The profile includes the resource-defined
power and speed effects of turbochargers and experimental mobility equipment,
rotation mechanisms, grousers, passive fuel and applicable turbocharger and
ventilation directives. Ventilation, food and Brothers in Arms contribute to
the seated driver's terrain-resistance calculation. Clutch Braking,
Off-Road Driving and Engineer contribute with the current driver's trained
perk level and perk efficiency. See [loadout resolution](../src/accounts/src/infrastructure/client/battle_mobility.rs)
and [module extraction](../src/accounts/src/infrastructure/client/module_defs.rs).

Battles combines the fitted engine and mass ratios with the chassis traverse
rate and terrain resistance. It applies the chassis grade limit to uphill
traction and supports centered rotation, single-track
pivots, wheel steering, downhill overspeed, track-lock steering on eligible
tracked classes. Rapier resolves airborne motion and landings against terrain
and scenery. The track forces approximate traction, braking and track lock. The client speedometer admits up to 1.5 times the listed
speed in the supplied client reference. Training uses that ratio as a downhill
simulation bound. The [Lakeville recording](battle-replays.md#lakeville-climb-and-descent-on-the-same-drive-input) shows the same tank accelerating downhill and slowing uphill under one forward input. Its retail downhill speed ceiling remains unmeasured. See
[movement simulation](../src/battles/src/domain/movement.rs),
[hull physics](../src/battles/src/infrastructure/physics.rs),
[replay evidence](battle-replays.md#vehicle-movement-and-chassis-animation)
and [Wargaming's movement physics notes][eu-movement].

#### Rapier hull physics

Every arena creates a Rapier rigid-body world on the preparation worker.
Each 100 ms arena tick runs six 1/60 s physics steps. The server sends
the solved pose and chassis animation through the existing snapshot and
property updates.

The movement rules request longitudinal acceleration and yaw acceleration from
the equipped power-to-weight ratio, material resistance, speed limits, steering
and brake inputs. Up to three stations on each side distribute spring and drive
forces. Each station first probes the ground beneath it. Where a probe finds
no load-bearing ground, the server checks the mounted running gear against
nearby terrain triangles and fixed scenery. A track end or tyre shoulder
resting on the side of a ditch can transmit drive force even with daylight
under the wheelbase. A hull balanced on its belly has no drive traction.
Gravity, external pushes, attitude and landing velocity come from the
[rigid-body world](../src/battles/src/infrastructure/physics.rs). A Rapier compound uses the
equipped client collision geometry, with one convex piece for the hull and
one for each track or wheel. The mounted hull keeps its authored offset.
Track collision pieces leave room for the virtual suspension stroke while
grip checks the full track surface. Wheels use the authored radius and width.
Turrets use a separate convex shape from the client collision mesh and rotate
with the equipped turret. Missing or unusable hull geometry falls back to a
box from the available bounds. See the
[Carro replay evidence](battle-replays.md#munich-carro-rubble-recovery-from-2026-11-29).
Fixed heightfields reproduce the terrain tile triangles.
Scenery collision shapes are shared across arenas. The preparation worker
loads the spawn neighborhoods. Each physics step keeps the map placements
around the swept hulls in 32 m pages, across all elevations.
Fixed scenery meshes preserve bridges, underpasses, arena visibility and
vehicle-pass flags. Destroyed fragments affect subsequent physical contacts
in the same arena. Before each step the server sweeps the hull and tracks
along their approach to nearby obstacles. When a fragment gives way under
the impact, the tank pays its horizontal speed cost and the suspension can
reach the ground beneath it. Solid surfaces and surviving fragments still
support or deflect the hull. Armor intersections and HP decisions use the Battles rules.
The map extractor attaches vehicle-only structural wall helpers to the
destructible module with the same authored Havok material kind. Those helpers
are removed with their module unless explicitly marked for retention.
Independent ramps continue to support vehicles.
See the [Malinovka replay evidence](battle-replays.md#malinovka-gun-emplacement-from-2026-12-04).
Hulls collide with other vehicles and wrecks. A tank perched on another
vehicle can drive off when its functioning tracks or wheels reach that
vehicle. Rapier transfers traction between the two hulls and preserves their
vertical support load for [pressure damage](ramming.md#sustained-vehicle-pressure).

Each loaded suspension station takes its driving surface from the
actual contact. A solid deck or ledge supplies hard ground. A ground contact
uses the hard, medium or soft class painted into the map at that position.
The normal load carried by each station weights the fitted chassis resistance,
rolling friction and traverse response. Each station uses its own surface grip
to resist sliding.

Each track uses a convex shape from its chassis-local track armor triangles.
Wheeled vehicles use a separate cylinder per mounted wheel, using its 3D
position, radius and width. Their downward probes start at distinct tyre bottoms,
using the rear and front axles and an axle nearest the midpoint when available.
A narrow rail between tyres therefore provides no suspension support. Where
geometry is unavailable for a side,
the server fits a rounded track to the hull bounds. See
[running gear geometry](../src/battles/src/infrastructure/physics/running_gear.rs) and
[wheel resource loading](../src/accounts/src/infrastructure/client/battle_performance.rs).

Under forward or reverse power, the leading end of a supported vehicle
can engage the top edge of solid scenery. The default maximum rise is the
mounted track or wheel height. A reachable edge supplies a suspension contact
on the obstacle, letting the drive carry the hull across it. At the foot of an
incline, the box-shaped hull can meet scenery before the rounded track ends
bear on it. The climb probe samples the same solid surface up to one suspension
stroke forward and accepts only a measured rise within the configured height.
See the [Munich replay evidence](battle-replays.md#munich-obstacle-stalls-from-2026-11-29). Taller faces
continue to block the hull. Destructible parts keep their existing impact and
fracture rules. See [obstacle climbing](../src/battles/src/infrastructure/physics/tracks/climbing.rs).

Scenery that fractures during the collision solve keeps the solved contact
response and applies the fracture speed loss. The solved response includes
nearby colliders and suspension constraints. This prevents a prop that breaks
on impact from adding speed or spin when its collider is removed. See the
[Munich debris replay](battle-replays.md#munich-ebr-debris-impact-retest-from-2026-11-29).

Vehicles drive through low-durability scenery authored as fragile. Its contact
sweep triggers the native break effect without changing the vehicle's speed
or heading. These props use sensor colliders, which also exclude them from
suspension support. Solid barriers, tree trunks, structural modules and
retained vehicle walls use the regular collision response. The **Maximum
durability for drive-through fragile props** under **World contacts** defaults
to 10, applies to the placed prop's durability and accepts 0 through
4,294,967,295. Zero disables drive-through. See the
[Munich fragile-prop replay](battle-replays.md#munich-light-fragile-props-from-2026-11-29).

On impact with a tank or solid scenery, the solver transfers momentum and
separates overlapping bodies. If that contact would bounce a grounded tank
backward, the server removes the excess horizontal rebound. A moving vehicle
can still push another tank, and a tank can still slide downhill after impact.
See [collision response](../src/battles/src/infrastructure/physics/collision_response.rs).

The November 29 fixture used EU client `v.2.4.2.0 #1007`, executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
In the bundle's `G42_Maus/collision_client` resources, the track plates span
1.414 m vertically. The hull reaches about 0.19 m beyond the tracks at either
end. The [stationary approach regression](../src/battles/src/infrastructure/physics/tests/climbing.rs)
uses these longitudinal extents to cover a tank starting against a wall.
The EBR 105's two middle axles leave about 0.23 m between tyre surfaces.
The [wheel gap regression](../src/battles/src/infrastructure/physics/tests/gear_geometry.rs)
places a 0.10 m crossbar inside that gap.

The suspension probes measure support across the two tracks and along the wheelbase.
While the contact footprint supports the centre of mass, a Rapier joint
limits pitch and roll relative to the local ground plane. Its angular travel
comes from suspension travel and track dimensions. An upper limit on suspension
extension prevents an angled impact from launching a supported tank. Braking
or a wall impact can compress the front suspension. When the footprint runs
off a ledge or a crest, the joint releases and Rapier carries the vehicle's
momentum and rotation through the fall.

On supported ground, steering turns the forward component of velocity in the
ground plane at the vehicle's yaw rate. This correction acts at the centre of
mass. Material grip and contact load govern the response to an external push
and to gravity on a bank. A steep bank can still produce downhill sliding.
Hold Space while turning to allow brief sideslip. At the track-lock minimum
speed or above, braking with steering input or existing hull rotation reduces
both the sideways grip response and the correction that follows the hull's
heading. Below that speed full lateral response returns, and holding Space
at a standstill prevents an in-place turn. The **Brake drift lateral response
multiplier** under **Vehicle movement** defaults to 0.35 and accepts 0 through
1. Setting it to 1 restores full lateral response during braking. Vehicles
with track lock retain its steering and deceleration settings. Broken tracks
still apply the service brake without requesting drift.

Forward or reverse throttle first spends the time needed to stop motion in
the opposite direction, then applies power in the remainder of the same
physics step. This lets a tank start on a grade even when gravity or
suspension motion causes a small opposite drift at the start of each step.
See the [Malinovka capture](battle-replays.md#malinovka-training-capture-from-2026-11-29).

| Rapier setting | Default |
| --- | ---: |
| Suspension travel | 0.30 m |
| Suspension frequency | 3 Hz |
| Suspension damping ratio | 0.8 |
| Lateral grip response | 0.08 s |
| Maximum obstacle height | 1 × track or wheel height |
| Fallback track height | 1 m, limited by the available hull dimensions |

The [battle parameter schema](../src/battles/src/domain/parameters.rs)
publishes the supported ranges for the admin dashboard. The obstacle height
multiplier accepts zero (assistance disabled) through the largest finite
`f32`. The resulting vertical search is bounded by the physics distance limit.
The fallback track height accepts 2 mm through twice that distance limit.

These are server tuning values. The [El Halluf playtest](battle-replays.md#el-halluf-training-capture-from-2026-11-27)
informed the handling changes. Retail grip limits and suspension response
still need calibration.

##### Validation on 2026-11-27

The extracted EU client resources reported `v.2.4.2.0 #1007`. The installed
`WorldOfTanks.exe` SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
For the same test loadout, two seconds of forward input followed by a full
brake and a one-second stationary turn produced the following results.

| Ground | Acceleration distance | Braking distance | Turn |
| --- | ---: | ---: | ---: |
| Hard | 8.54 m | 0.95 m | 0.908 rad |
| Soft | 3.95 m | 0.29 m | 0.451 rad |

With one track on a deck and the other on soft ground, both tracks previously used
soft-ground resistance. In a one-second level drive the same loadout now travels
0.97 m on soft ground, 1.63 m straddling the deck edge and 2.62 m on the deck.
The straddling result was previously 0.98 m.

The Serene Coast regression drives one hull across the bridge and another
underneath. It checks the replicated positions on both levels and traces
each drive command to its position update. A separate fixture drives off a
finite deck, compares two sets of controls in free fall, and lands on a bank.
Another powers a parked tank through a destructible wall and checks the
native fracture delivery, the adjacent fragment and both tanks' HP.

In a 5 m/s powered turn on flat hard ground, sideways speed after one
second fell from 0.93 m/s to less than 0.01 m/s. The heading change was
0.78 rad in both runs. A separate fixture starts with a 2 m/s sideways
push. The tracks brought that below 0.1 m/s in 0.40 s, down from 0.65 s.
Across an 11.5° hard bank, a parked hull moved 0.009 m in four seconds,
compared with 1.41 m before the change. On a 37.2° hard bank, all three
tested headings slid downhill with the brake applied as well as in neutral.
At 26° the same hull held on hard ground and slid 1.07 m on soft ground
in two seconds. Driving across the 11.5° bank for 1.67 s produced
6.24 m of forward travel and 0.02 m of sideways drift. On the 37.2°
bank the hull still moved 5.40 m forward while sliding 1.56 m downhill
in the map plane and losing 1.18 m in height.

The El Halluf regression drives through the bush from the playtest without
publishing its fall. A separate downhill approach drives past tree 20 in
chunk `0x8081` twice, first with the trunk cleared, then with it standing.
Over the 0.30 s after the tree broke, the second run added less than 0.01°
of pitch or yaw and less than 2 mm of hull rise. On a separate flat course, an off-centre
4 m tree proxy previously added 13.86° of pitch. The same impact now adds
less than 0.02°. A 24 cm breakable prop also fractures as the track reaches it.

On an Apple M1 Max, a release build with 30 dispersed drivers on Serene
Coast measured 14.0 ms at p95 and 26.1 ms maximum over 300 timed arena
ticks. The test process peaked at 115.6 MiB RSS.
It updates the arena and queues snapshots for all 30 drivers. Gateway UDP
encoding, network transport and competition between active arenas need
separate measurements. To reproduce, set `WOT_RESOURCE_DIR` and run
`cargo test --release -p wot-battles measure_thirty -- --ignored --nocapture --test-threads=1`.
The [scenario fixtures](../src/battles/src/infrastructure/rapier_scenarios.rs)
use 20 warm-up ticks and check the queued snapshots for every recipient.

##### Validation on 2026-11-28

On flat hard ground, full left and right turns from 41 m/s in forward and
reverse kept both tracks planted, with at most 0.009 m/s of lateral slip.
From 18 m/s, the service and parking brake tests reached 0.011 and 0.060 rad
of pitch. A tank striking physical faces inclined at 35°, 55° and 65° kept
both tracks planted and rose at most 0.020 m. A 60-tonne vehicle with a 55°
face pushed a parked tank more than 3 m while its tracks stayed supported.
Separate ramp and side-ledge tests preserved upward takeoff and a full roll.
The [Westfield scenario](battle-replays.md#westfield-training-rollover-from-2026-11-28)
checks the handling on the same road as the recorded rollover.

On the Linux x86-64 E2E runner, a release build simulated 30 driving tanks
on Serene Coast with repeated steering and turret traversal. Over 300 timed
arena ticks, dispersed vehicles measured 13.6 ms median, 24.5 ms at p95 and
34.4 ms maximum. Grouped vehicles measured 9.6, 13.9 and 19.4 ms. Both runs
queued all 320 snapshots, including warm-up, for all 30 participants without
a drop. These timings cover the simulation and its outgoing queue. See the
[benchmark run](https://github.com/gabrielhamel/wot-server/actions/runs/46194235458/job/141131713970).

#### Fall damage

A tank accumulates airtime while unsupported. Fall damage is evaluated when
its tracks next find support or its hull or turret receives an upward
collision impulse from the environment. The model uses the downward speed
before the suspension or solver arrests it. If a tick contains more than one
qualifying landing for the vehicle, the largest downward speed wins.

| Admin → Battles → Battle parameters → Fall damage | Default |
| --- | ---: |
| Minimum airtime | 0.15 s |
| Safe landing speed | 8 m/s |
| Damage scale | 0.12% of maximum HP per squared m/s above the safe-speed baseline |
| Module damage multiplier | 1.0 |
| Crew injury threshold | 25% of maximum HP |
| Traverse multiplier after a crew injury | 0.85 |

At a downward speed of 20 m/s, the default damage is approximately 40% of
maximum HP, from `0.12 × (20² − 8²)`. At about 30 m/s a full-health tank can
be destroyed. Damage is rounded to the nearest HP and capped by remaining
health. A damage scale of zero disables HP loss. Native Training Rooms use
the same defaults. Ongoing track support, shallow landings, and contacts
with other vehicles use their existing physics paths.

The driver and visible viewers receive a world-collision health update.
A lethal landing counts toward team elimination and uses the same wreck
marker as ramming. Wargaming documented separate reward attribution for pushing an opponent into water or off a cliff. The observed world-collision health updates identify the damaged vehicle itself. The attribution window for the pusher and its reward settlement remain unverified. [Update 8.6 notes](https://worldoftanks.com/en/content/docs/release_notes/86-update-notes-archive/)

A surviving hit can damage one module. When the suspension catches the
vehicle, the closest track probe determines the side. For hull or turret
impact, the point with the strongest upward impulse determines the contact
face. Roof and turret landings damage the gun. A rear-face landing damages
the engine. Other hull landings damage the track on the contact side.
Module damage uses the HP loss multiplied by the module damage setting.
Tracks, engine and gun use the existing passive repair rules.
The driver and attached spectators receive native device HUD indices 11
(damaged) and 12 (destroyed) for world collisions. An injured crew member
uses index 17. These indices and the [ramming indices](ramming.md#modules-and-crew)
follow the registered client's `scripts/common/constants.pyc` damage table
(SHA-256 `3969cd0d24a12fca740fcbec5328be47c75a3722806aa929b6b61b0b1e60989c`).

Meeting the crew injury threshold injures the nearest uninjured crew member
with modeled geometry. An injury changes powered gun and turret traverse
until first aid treats the crew or the round ends. Further injuries retain
the lowest multiplier applied by a landing or ramming incident. See the [Cliff replay evidence](battle-replays.md#world-collision-after-a-descent-on-cliff).

#### Scenery contact, pushing and recovery

The hull and running gear retain their separate profiles for scenery contact.
Track dimensions provide fallback extents when collision bounds are unavailable. Arena variants
use their collision visibility mask. Tracks can find support on a raised deck
while a separate vehicle travels on the terrain underneath.

The extractor joins placed Havok models to the destruction definitions and
uses the compiled map's `WGDE` section to identify each object by chunk and
index. Placements that share that identity share fragment health within an
arena. When a fragment breaks, its transitive dependencies break in the same
simulation step and the whole set stops blocking hulls or projectiles.
Independent parts remain in place. Havok bodies can allow shells or vehicles
to pass independently. In Widepark, the vehicle-only bodies for the street
lamps trigger a fall, and the center locomotive's vehicle-only walls block
tanks and share damage with the corresponding shootable modules. Authored
vehicle-only walls on carriages and locomotives keep blocking when their
visual fragments break. This is Training policy pending a native check
after destruction. The [Widepark capture](battle-replays.md#widepark-training-capture-from-2026-11-23)
locates the stock Leopard 1 stop beside a flat carriage.
Numbered placements scale base fragment
health by the square of the model scale. Drive contact estimates scenery damage
from mass and contact speed, including the motion at the point where a turning
hull reaches an obstacle. Powered input adds sustained pressure at contact even while the hull is
stationary. Breaking scenery consumes a bounded share of the assumed impact
energy, so a light vehicle can lose more speed than a heavier one at the same
approach speed. The server deducts 30% of the share of impact energy required
for the break, after accounting for engine pressure. This caps the speed loss
at about 16.3% per fragment. The active EU client's
`scripts.pkg/scripts/client/Vehicle.pyc` confirms the impact damage
coefficient in `_isDestructibleMayBeBroken`. The method returns a fracture
prediction. Toolkit's `base/physics/rubble.rs` uses a separate speed-loss
fit from a Type 64 capture, with a coefficient applied to fragment damage and
normalized vehicle mass.

The server's previous 35% energy deduction was introduced in commit
`5c09940`. A synthetic test using the extracted stock TKS 20 mass of 2,800 kg
and the 10 health of Widepark panel 45 in chunk `0x817e` reproduced a stall
after two breaks at an entry speed of 8.5 m/s. With the current 30% deduction
the TKS breaks three at that speed, four at 9.8 m/s and all five at
10.3 m/s while losing speed. Sustained pressure and slowdown through an actual row of panels
remain open for native calibration. Shell impacts use the configured shell damage.
The EU destruction catalog gives the single metal barricade
`hd_gaf_UNI_012_Barricades_Single` 400 HP and the `Live_Oak_02` tree 300 HP
before placement scaling. A 30,000 kg hull meeting the barricade squarely at
15 m/s supplies about 506 HP of impact damage. At 12 m/s it supplies 324 HP.
The drive-contact regression reproduces the break and the surviving barricade
respectively. Grounded contact with trees leaves tank HP unchanged.
Live tank collisions use the [ramming rules](ramming.md).
[EU game manual, p. 35](https://worldoftanks.eu/dcont/fb/manuals/world_of_tanks_game_manual_eu_web.pdf#page=35)

The server publishes broken modules, fragile props and fallen columns through
the native `AreaDestructibles` entity for the affected chunk. Live updates
trigger the client's destruction and debris effects. For shell impacts,
`Avatar.explodeProjectile` also carries each break's native reference when its
object index fits the method's eight-bit field. Larger indices are carried by
the area property and use the client's delayed effect fallback. Arena entry
includes a snapshot of already broken objects. The client applies that
snapshot without replaying the initial effects.

Numbered trees use the same chunk controllers. Extraction joins each
`WGDE` entry with the tree's `SpTr` placement and destruction definition.
Drive contact can break a standing trunk with impact energy or sustained
engine force. The Rust solver uses a scaled trunk proxy for vehicle contact.
Shells pass through standing trunks, as in the Toolkit model. Bushes listed
in the vegetation catalog remain pass-through vegetation and provide
concealment. The supplied client's `AreaDestructibles.py` deactivates a bush
when its native ID arrives in a `fallenTrees` update. The extractor excludes
those IDs from the `WCT2` tree catalog. Fallen trees no
longer block hulls in the server. The native `fallenTrees` record carries the
object index, the maximum pitch, the fall direction and the initial speed
step. Each drive contact supplies its own direction and speed, including when a
tank breaks several objects during one movement update. The server estimates the pitch limit against terrain and standing
scenery. The client animates the fall and applies the settled state on entry.

The extractor reads Havok collision data for placed models through its
`tagfile`, `collision` and `mesh` modules. Tree placements come from SpeedTree
data. Server contact tests run in Rust. The native client runs its own
destruction effects.

Rapier resolves contact between live tanks, wrecks and arena boundaries.
Momentum can pass through several vehicles. A tank or wreck at the far end
can break a tree or wall with the motion it receives. When vehicles first
collide, their closing speed, mass, contact armor and fitted loadout determine
the damage to surviving tanks. A sustained side push can move both vehicles.
When one tank supports another, both can take periodic pressure damage.
A survivor that rests against a wreck can continue to take world collision damage.
The friendly fire setting controls damage between live teammates. See the [ramming model and replay evidence](ramming.md).

The equipped turret housing is a second collider on the same body. Its
local transform follows the mounted turret pivot and solved traverse angle.
The server builds a convex shape from the equipped turret mesh, with its
collision bounds as a fallback for missing or degenerate geometry, incomplete
roof coverage, or a mesh above the 4,096-triangle build limit. The hull retains
the loadout's full mass. During traverse, the server checks the swept volume
and stops the turret at the last angle with verified clearance. A turret
touching a surface can turn parallel to it or away from it.
A roof-down tank can rest on the turret. The suspension applies drive effort
only through supported running gear. See the [turret collider](../src/battles/src/infrastructure/physics/turret.rs)
and the [client roof calculation](references/wot-src/sources/res/scripts/common/physics_shared.py#L499).
The installed client exposes a turret `physicsShape` float tuple. Its mapping
to native collision geometry remains unverified.

Tipping disables powered drive. The hull-up direction, including both pitch and
roll, defines the default side threshold of 70° and roof threshold of 120°.
Both angles are adjustable under **Admin → Battles → Battle parameters → Hull
physics**. The EU client's packed `constants.OVERTURN_CONDITION` supplies the
defaults. The same class defines `IGNORING_DELAY` (0.3) and `HULL_PRESSURE`
(0.1). The installed script package has no call site for either name. Their
relationship to the server's contact and lock timing remains unverified.

On either side, a supported tank can traverse and fire. The two vehicle extras
`overturn` and `lift_over` in the current bundle both double reload time,
aiming time and shot dispersion, and halve turret traverse, gun elevation
speed and view range. Battles reads the extra for the selected mode. A reload
in progress keeps its completed fraction when the tank tips or rights itself.
The owner and a following spectator receive updated targeting, view range and
reload values. The physical spotting check uses the same range. A magazine gun retains its
ordinary interval between rounds. An automatic gun with a vehicle-defined
`reactiveDebuffs/overturn` shot interval factor uses that value.
[Vehicle extra definitions](references/wot-src/sources/res/scripts/item_defs/vehicles/common/vehicle.xml#L205)

A tank can fire in midair at any roll angle if the muzzle is clear of water.
A roof-down tank cannot fire while its hull or turret rests on terrain, scenery
or another tank. The driver receives `Avatar.isGunLocked` so the native client
disables shooting and changes camera mode as needed. The turret and gun hold
their last hull-relative angles while the roof is supported. In freefall
the gun can keep traversing even past 120°, as the Manticore's packed
gun angles show in the [Mountain Pass recording](battle-replays.md#drowning-warnings-crew-loss-and-firing-while-tipped). `OwnVehicle.fixAngles` fixes
the client aim and clears when the hull lifts off or rolls back. Reattaching to a retained
tank restores the applicable locks. The muzzle check uses the mounted gun's
collision-box maximum Z, gun pitch, turret yaw and hull pose. A shot request
with a submerged muzzle consumes no shell and starts no reload. The client
computes its underwater trigger warning locally.
[Avatar firing checks](references/wot-src/sources/res/scripts/client/Avatar.py#L2024) ·
[Barrel point](references/wot-src/sources/res/scripts/common/physics_shared.py#L820)

The registered EU installation on 2026-12-04 reports `v.2.4.2.1 #1011`.
Its package contains the setter and both aim handlers in `OwnVehicleBase.pyc`.
The selected `WorldOfTanks.exe` SHA-256 is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The running `win64/WorldOfTanks.exe` SHA-256 is
`19719934fe1a737ce6dca8a88f5f9dac3bb15cc899fa900f1683d1310a0fdcaf`. The
[client reference](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py#L157)
shows how the setter fixes or releases the aim.

A tipped vehicle can settle for recovery while
sliding or rocking slowly. A tank resting on either side can settle on one
track, even before the hull touches the ground. A tank with its hull or turret
supported by terrain or scenery can also settle. By default, its total speed
must be at most 1.0 m/s and its rotation speed at most 0.35 rad/s for three
seconds before Training starts a 15-second recovery countdown. Both durations and both speed
limits are per-battle settings. The driver receives the start and deadline on its
`OwnVehicle.overturnLevel` property. Training and admin launches enable **Automatically right immobilized vehicles**
by default and advertise `LIFT_OVER` for the native recovery text and icon.
This is a server Training customization. In the installed
`scripts/item_defs/bonus_caps_config.xml`, retail `REGULAR` includes
`LIFT_OVER` and retail `TRAINING` omits it.
Level 1 identifies a tank on its side and level 2 identifies a tank on its roof. Attaching a client to
a retained vehicle during the countdown restores the remaining time. Losing the ground contact,
exceeding either speed limit, or righting the hull cancels the countdown.
Taking ramming damage while tipped restarts the settling period, including
repeated enemy pressure on a stationary vehicle. If the countdown expires after a
vehicle impact in the same tick, Battles resolves the HP loss before attempting
upright placement. A harmless impact leaves the countdown eligible to finish
on that tick. A teammate applying powered
track force into the tipped hull also interrupts settling while the push lasts.
At expiry, Battles checks the upright hull and traversed turret for clearance.
If another object blocks the placement, the countdown closes and the server
retries while the tank stays settled. A successful recovery places the tank
on its tracks, clears its velocity, and publishes its new pose. See the
[client timer reader](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py#L381)
and [Wargaming's auto-flip notes][eu-recovery].

With automatic righting disabled, a supported tank can stay on its side until
someone rights it. Roof support starts the destruction countdown, which
defaults to 30 seconds. Losing support or rolling back onto a side cancels
that countdown. Expiry ends the vehicle's participation with the overturn
death reason (7). At roof contact, the server credits the vehicle applying a
powered push or the vehicle whose push set off the continuous, unpowered
coast or fall. Coming to rest or resuming powered travel ends that earlier
attribution. This rule approximates retail physics kill credit. Its exact
production cutoff remains unmeasured.
Battles resolves all drowning and overturn deaths in the tick before deciding
the winner. If both hazards expire for one vehicle, the earlier deadline
determines the reason. Drowning takes precedence on an exact tie.

[Wargaming survival guide](https://worldoftanks.eu/en/content/guide/newcomers-guide/how_to_survive/) ·
[Overturn kill credit](https://worldoftanks.com/en/content/docs/release_notes/update-1-5-1-list-of-changes/)

On 2026-11-28 the EU `#1007` client’s packed `OwnVehicleBase` bytecode
confirmed that the timer subtracts the supplied start from the deadline. On
attachment it uses `BigWorld.serverTime()` as the start. The packed `Avatar`
handler closes the timer for the blocked state. The two-participant regression
decodes these updates using the installed resource definitions and checks the
upright pose at expiry.

The resource-backed driving scenarios cover a three-tank impact with a wreck
at the middle or the end of the chain. The last vehicle can fracture a wall
under load or coast into a tree and break it. A separate two-tank scenario
verifies that a pushed tank breaks one numbered wall fragment while an adjacent
fragment remains intact.
Both tanks retain their health. The fracture and replicated hull pose retain
the initiating drive trace. The El Halluf scenario verifies a numbered tree
falls on contact. Serene Coast verifies hull support across a bridge and
passage on the terrain underneath. The Ensk regression checks cascaded
destruction and per-arena fracture state.

The protocol evidence comes
from the extracted EU entity definitions, the supplied
`AreaDestructibles.py`, `DestructiblesCache.py` and `Avatar.py` references, and
the Toolkit's matching captured battle in its `WGDE` decoder and
`wg-toolkit-wot/src/base/battle/areas.rs`.

| Remaining gap | What is missing |
| --- | --- |
| Scenery and ground contact fidelity | Six suspension stations and convex track or cylindrical wheel surfaces approximate the contact footprint. Native suspension tuning and grip at mixed-material contacts still need calibration. |
| Destruction coverage and fidelity | Unnumbered scenery lacks native synchronization. Trunk shapes, contact loads, pitch limits and foliage volumes are estimates. Contact between a falling tree and a tank or another tree, and authoritative debris motion, remain open. Two recorded AP rounds reproduce continuation through broken cover. Scenery damage rolls and splash destruction still need production measurements. |
| Rollover fidelity and feedback | [Mountain Pass and Glacier replays](battle-replays.md#drowning-warnings-crew-loss-and-firing-while-tipped) show side recovery, firing in a roll and changing gun angles in freefall. In a [live Lakeville battle on this server](battle-replays.md#live-local-training-battles-on-lakeville), the upside-down driver saw the firing rejection, recovery countdown and blocked placement. A retail classic roof-destruction capture remains outstanding. |
| Environmental hazards | Airborne motion lands on the height map or a supporting surface. Training and Admin Battles apply [fall damage](#fall-damage) on qualifying landings. Mapped water surfaces can trigger [drowning](#drowning) and round elimination. |
| Damage and vehicle abilities | Damaged-engine power loss, reserve tracks, crew incapacitation, emergency and active repair interactions, wheeled mode switching, and vehicle-specific boosts still need implementation or further wire evidence. |
| Full modifier fidelity | Situational perks, crew directive effects beyond the implemented equipment directives, progression slot overrides and field modifications, special equipment/vehicle overrides, and exact crew and perk stacking need further work. |
| Native verification | Total speed and traverse curves, track-lock eligibility, slope grip, pushes, tipping and recovery, drop response and loadout modifiers need controlled latest-EU comparisons. |

The movement inputs were checked against the extracted EU bundle reporting
`v.2.4.1.1 #993` and the supplied reference client source. The installed
executable reported SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`.
The launcher registry did not identify the installed executable. A separate
WGUS production lookup on 2026-11-23 reported launcher build `2.4.1.5514`.
The modeled track-lock and downhill responses are simulation choices pending
native comparison.

The bundle-backed Accounts regression resolves an E 50 Training loadout.
It checks the matching-slot Turbocharger's forward and reverse speed changes,
the added power and turret traverse from fuel, and the effects of the seated
driver's full and partial perks. The Battles regressions cover the chassis
grade limit, single-track pivots, downhill overspeed, track-lock eligibility,
and landing against the terrain height. The encrypted E2E trace connects the
mobility profile to vehicle preparation and drive steps to replication.

## Penetration, damage and feedback

| Mechanic | Game mechanic | Server coverage |
| --- | --- | --- |
| Penetration | Plate angle, normalization, caliber, range and the shell's remaining penetration determine the outcome. | **Partial.** The gun ray intersects the equipped chassis, hull, turret and gun collision meshes. The solver resolves AP-family normalization and overmatch, AP-family and HEAT ricochets, screen penetration and HEAT jet loss. AP-family shells retain 75% of remaining penetration at the first ricochet. A reflected shell keeps its remaining flight range and can hit a different plate on the same tank or a second vehicle. A shell can carry unused penetration past a screen-only contact, and a hull penetration traces internal devices for ten calibers or until the next hull surface. A wreck stops the shell and reports resolved armor contacts with zero HP loss. Protected teammates stop shells at the resolved armor contact, with an exception for HE crossing only their gun barrel. Server-only internal geometry remains open. |
| Shell and armor damage | A penetrating hit applies rolled damage and the plate's damage factor. Some contacts produce an impact with zero vehicle HP loss. | **Partial.** The server rolls penetration and hull damage from the equipped shell definitions and caps HP loss at the target's current health. The client receives the actual part and a short component-local ray through the contact. The normal roll distribution is an approximation. |
| Modern direct-fire HE | Armor penetration deals hull damage. An exterior detonation against main armor causes spall. Screens can stop the shell or reduce penetration before it reaches main armor. [Wargaming's HE rework][eu-he] | **Partial.** Modern shells can penetrate permitted screens and destructible fragments. A penetrated screen subtracts three times its effective thickness. A shell stopped at a screen or passing through a screen with no armor behind it causes zero HP damage. Spall and fragments use the shell damage curves and configured fragment absorption. Exact spall transfer and fragment geometry still need production evidence. Exterior detonations can break scenery within the shell’s resource-defined radius. Ground splash affects vehicle HP only for artillery. [Wargaming HE support][eu-he-support] |
| Module and crew damage, ramming and repair | Module and crew damage have effects independent of vehicle HP. Ramming, fire, detonation and repair have separate conditions. | **Partial.** Model materials carry device hit probabilities. The server tracks hits to modeled devices and crew, disabled tracks and engines, gun disablement, passive module recovery, replicated engine fires and loaded ammunition-rack explosions. Track HUD and sound updates use native vehicle state and shot feedback. Engine and fuel tank state and automatic repair also update the driver’s module HUD. Vehicle-to-vehicle ramming applies reciprocal HP damage and can damage modules and injure crew under the [ramming rules](ramming.md#modules-and-crew). Full crew and other module penalties and exact fire tuning remain open. Active repair and first aid use fitted consumables. |
| Zero-damage hits and ghost shells | Surface contact can occur without a loss of HP. A visual shot can also miss its intended target. | **Partial.** Armor blocks, screen stops, screen penetrations, ricochets, scene impacts and range expiry have distinct results. An AP, APCR or HEAT armor block, screen stop or ricochet with zero hull, device and crew damage gives the struck player a blocked direction indicator. A protected teammate can see that indicator without earning blocked-damage credit. An HE stop uses a resisted hit effect, awards zero blocked damage and ends the tracer. Eligible contacts on damageable targets leave a surface mark when the shell defines one. The server sends health and damage-log updates only for actual HP loss. |
| Crew voice messages | The client chooses announcements based on battle events such as penetration, ricochet and destruction. | **Partial.** The server sends the appropriate shot results and impact effects. Native cue selection and sticker placement still need a controlled client session. |

The [Ruinberg and Overlord reproductions](battle-replays.md#shots-through-cover-layered-armor-and-a-long-ricochet)
compare a ricochet ending on stone and two rounds breaking cover before
striking a tank. One hull blocks the shot and the other loses 128 HP. The
same recordings distinguish the shooter's private flags from the impact
points that another player sees on the vehicle.

### Contact and shell outcome

The extractor writes material-tagged triangles and bounds from the packaged
Havok collision models. Accounts joins the triangle material IDs to the
equipped module's armor entries and the common material defaults. Battles
transforms the ray into each part's local coordinates using hull tilt, turret
yaw and gun pitch. The local hit segment is quantized against the component
bounds for the client's `showDamageFromShot` decoder. A fresh extraction is
required to supply these collision meshes. See [resource files](resources.md).

Penetration and damage interpolate between the shell definition's near and far
values, using the default **50 m** and **500 m** anchors in the client common
helpers. The formula extends past the far anchor and clamps at zero. Effective shell reach is the shortest of the nominal range and the zero crossings for penetration, armor damage, device damage, and modern HE impact damage curves. A shell
rolls damage and penetration independently at launch. The armor solver applies
the struck material's hit-angle, normalization, overmatch and ricochet flags.
The angle is measured from the plate normal. A 100 mm plate at 60° presents
200 mm of line-of-sight armor before normalization. AP-family shots get
increased normalization above two times the plate's thickness and can bypass
ricochet above three times the thickness where that material permits it.
HEAT spends effective thickness at each screen. The next air gap begins one
nominal plate thickness beyond that contact, as in the battle client's
`_CrosshairShotResults.__shotResultDefault`. In EU `v.2.4.2.1 #1011`,
`gun_marker_ctrl.pyc` (SHA-256 `2bfe3028afe18496056e4f645da6e45f3f3b88350fe5e22daa59a573f23f7dd7`)
computes the jet start at bytecode offsets 964–978. Jet loss acts on the penetration
left after the previous screen. The same calculation applies when two screens
fall in separate simulation steps. The jet cannot ricochet. A kinetic shell
that spends its last penetration entering the hull still causes hull damage,
but cannot strike an internal device. Vehicle HP is charged once at the
first penetrated main plate. A straight shell passing only through a screen
can reach the vehicle behind it. [Wargaming PC armor penetration](https://wargaming.net/support/en/products/wot/article/10220/)

The Lakeville shooter replay records a 720 m APCR launch and a reflected
tracer with 623.656 m of remaining range. The reflected leg uses the same
shot ID, can hit terrain, scenery or another vehicle, and ends on a second
ricochet. Ten calibers is the default distance for tracing modules inside
a penetrated hull. In Admin, **Maximum ricochet range** defaults to −1 to
use the remaining shell range. Zero stops a reflected shell and a positive
value caps its travel in calibers. [Lakeville replay](battle-replays.md#he-non-penetration-and-ricochet-feedback)

For modern direct-fire HE, a successful main-armor penetration applies rolled
hull damage. After passing a screen, the shell can reach a main plate and
spall even if the screen consumed its last penetration. A further screen
with positive effective thickness stops that shell. The EU marker reduces penetration at a screen. Its separate `MODERN_HE_DAMAGE_ABSORPTION_FACTOR` is 0.0 in the checked client, so passing a screen leaves the available damage curve intact. When the shell reaches main armor and fails the penetration roll,
spall damage currently scales the configured base by the ratio of nominal
penetration to nominal penetration plus plate thickness. This is a gameplay
approximation. A modern HE shell reaching main armor removes at least one HP from a damageable target. The previous area-splash rule is historical for direct-fire HE.
A damaging nonpenetration reports a resisted projectile and explosion damage
in one shooter result. The target's `showDamageFromShot` carries a resisted
point and a damaging point at the same plate contact. Direct artillery blast
applies its armor absorption at the plate and publishes the same feedback
for its HP loss. On material marked `useAntifragmentationLining`, an
equipped Spall Liner multiplies the plate thickness used for blast absorption.
The penetration roll still uses the original plate thickness. The Lakeville
and Glacier samples show the paired points for direct HE hits.
[Replay evidence](battle-replays.md#he-non-penetration-and-ricochet-feedback)

An HE or HESH penetration detonates inside the target. Training uses the main
shell’s device damage curve and `explosionRadius`. Nonpenetrating modern HE
uses the struck plate’s inward normal, the `armorSpalls` cone and radius,
and its separate device curve. The rays test modeled devices to the sides of
the original projectile path, stop at the next structural plate and use the
target pose at contact. Several rays exposing the same material use the
strongest available contact before the hit roll. The shooter can receive
`DEVICE_PIERCED_BY_EXPLOSION` even when the device takes no damage.
Both British 183 mm HESH rounds checked in EU v.2.4.2.1 #1011 define a
5.05 m explosion and spall radius. The French 100 mm HE OE F1 defines a
1.91 m explosion and a 1.76 m spall radius. This bundle has 1,218 national
`armorSpalls` definitions and no active national `shellFragments` or
`blastWave` profile. The precise production detonation origin, angular
distribution and damage transfer remain unverified. The impact-normal cone was described in Wargaming’s HE sandbox, and the compiled EU client reads the cosine of the configured spall angle. [Wargaming HE mechanics][eu-he-support] · [Sandbox geometry](https://worldoftanks.com/en/news/updates/sandbox-october/) · [Client shell reader](references/wot-src/sources/res/scripts/common/items/vehicles.py#L7667)

For artillery ground impacts, the server samples rays toward the hull and the
centers of modeled devices. Terrain and scenery block each ray. Screens and
main armor absorb damage along it. Each device receives one explosion hit
roll using its strongest exposed contact. A track can take damage even when
armor absorbs all hull damage. Each ray stops looking for internal devices at
the next structural plate or the configured ten-caliber reach from the
explosion. The archive rules out internal damage from more distant ground
impacts. Its full cone and the exact depth from closer ground impacts still
need production evidence. For a nonpenetrating direct artillery hit, the server samples internal devices within a cone around the incoming direction. Admin exposes its full width from 0° to 360° and defaults to the archive’s 45°.
[Archived battle mechanics](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#HE_Shells)

Shells with a stun profile can stun targets within their
own radius. A direct hit uses zero stun distance at the moment of contact.
A protected teammate hit directly by a stun-capable artillery shell takes
the shell's guaranteed stun duration if it meets the minimum, with zero HP loss.
When the direct target's stun begins or extends, its single shooter result includes
`STUN_STARTED` with the projectile contact flags. The same `Avatar.showShotResults` callback includes an `EXTERNAL_EXPLOSION`
entry for each other visible vehicle affected by blast, excluding the shooter’s
own tank. This lets the client choose a single voice cue across the targets.
The vehicle hit by splash receives the incoming shell direction, actual hull HP
loss, critical-device flags and the HE indicator. A track critical with zero hull
damage produces the direction and received-critical event without an HP update. The M12 direct hit
and nearby allied stun are recorded in the [artillery replay evidence](battle-replays.md#friendly-hits-and-artillery-stun-in-eu-random-battles).
Training resolves the blast before sending the shooter's combined result.
For a direct hit, the result follows the tracer stop and precedes the visible
vehicle impact. For a terrain hit, it precedes the scene explosion and visible
vehicle damage effects. Both sequences occur in the M12 replay.
Nearby vehicles use their own blast exposure, distance and team damage rules. The shooter can
take splash damage from a nearby impact, including a shell fired into a wall. Training
publishes the vehicle's stun timer and reduces gun traverse and view range.
The effective view range used for detection and the owner's HUD uses the
shell's maximum view penalty from `common/stun.xml`. For a 400 m observer the
current EU defaults give 325 m on a zero-damage stun and 300 m at full damage.
The shell's guaranteed and damage-dependent coefficients set the penalty between
those endpoints. Overlapping stuns apply the strongest active view penalty.
When it expires, any weaker remaining effect takes over. A first aid kit
removes all active stun penalties. [Wargaming’s artillery guide](https://wargaming.net/support/en/products/wot/article/19514/)
The server approximates blast exposure and stun falloff. It still needs a
native comparison for timers and the full stun effects on vehicle stats.

AP, APCR and obstacle-capable HE/HESH can break light cover and hit a vehicle
behind it on the same shot. HEAT and shells with obstacle penetration disabled
stop at the first blocking fragment. Each eligible fragment must break, its
initial scaled HP must be within `maxHpForShootingThrough`, and the shell
must retain positive penetration. The material costs the greater of its
configured minimum and its fraction of the incoming penetration. A shell's
explicit `obstacles/powerReduction` overrides that cost, including zero.
Losses accumulate across successive fragments before the hull armor check.
Fragments whose collision permits shells to pass consume no penetration.
[Wargaming's obstacle classification](https://worldoftanks.eu/en/news/updates/1-16-1-CT1/)

On an exterior HE burst, Battles measures the distance to each destructible
collision surface and applies scenery damage once per fragment. A tree uses
its full resource height for blast range. Trees and columns felled by splash
fall away from the burst toward their placement pivot. The server applies the vehicle blast exposure against
the scenery present at impact, then breaks eligible scenery and publishes
its persistent state to native clients. The scene explosion carries each
representable native chunk, item and struck material. An FV4005 ground burst
on Nebelburg broke eight fragiles and toppled a column in one shot.
[HE and HESH replay evidence](battle-replays.md#direct-fire-he-through-cover-and-identified-hesh-rounds)

On 2026-12-04 the registered EU installation (`v.2.4.2.1 #1011`,
executable SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`)
contained a 19 HP limit and a 25 mm minimum with zero proportional loss for
all seven effect materials in `scripts.pkg:scripts/destructibles.xml`.
These values come from the resource bundle at runtime. The production replay
does not reveal a shell's hidden penetration roll. The two-fragment regression
therefore controls the incoming penetration and checks whether the target receives
damage, an armor block, or no contact. [Client destruction settings](references/wot-src/sources/res/scripts/common/DestructiblesCache.py) · [Battle regressions](../src/battles/src/infrastructure/projectile_tests/flight.rs)

QuickyBaby reads stock shell and fragment definitions to estimate whether one
shot can reach an enemy behind destructible cover. A round can also clear cover
for a follow-up. The server sends native `AreaDestructibles` updates to
every entered seat, including events beyond draw range or behind cover.
Later arrivals receive the accumulated state at entry. The graphical client
decides what to display. [Bot control](bot-control.md)

The 2026-11-23 production WGUS lookup reported EU SD build `2.4.1.5514`.
The registered EU client matched that build in Game Center metadata and
reported `v.2.4.1.1 #993` in `version.xml`. The collision
data was freshly extracted from that installation with executable SHA-256
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`.
The pinned source reference locates the field definitions in
`items/vehicles.py` and the corresponding penetration preview in
`AvatarInputHandler/gun_marker_ctrl.py` and
`gui/impl/lobby/vehicle_hub/sub_presenters/armor/penetration_utils.py`.
`helpers_common.py` and `VehicleEffects.py` describe local hit-segment
encoding and decoding. The preview supplies evidence for the mechanics it
describes, while server-specific damage and RNG behavior need live comparison.
[Wargaming's penetration guide][eu-penetration] · [Wargaming's HE rework][eu-he]

### Projectile flight

The shoot command consumes a ready round and emits the launch tracer. The
shell then advances along bounded swept segments on the 60 Hz movement
timeline. Each segment uses the two vehicle armor poses around that interval.
Translations and rotations between Rapier samples are approximated in the
local armor casts. Armor layers reached within the segment are resolved in
path order. Wrecks stop shells, as do the hull, turret and chassis of a
protected teammate. HE can pass through that teammate’s gun barrel and hit
a vehicle behind it. The shooter’s armor is eligible for hits after the shell clears the launch
geometry, including when a vertical shot falls back onto the shooter. When a
wreck has no usable hull triangles, the shell checks its physical hull bounds.
Penetrated screens, destructible cover and ricochets can leave an active shell
for the next segment. An earlier shell can break cover
before a later shell reaches it. When a hit changes collision geometry, each
other shell advances to the change time along its already clear path. The
remaining path then sees newly exposed rubble or a cleared opening. Contacts
already reached at the same instant resolve in shot-ID order. Vehicle-driven scenery damage is sampled
at the movement step boundary. Losing sight of a target changes aiming
and feedback eligibility. Collision still follows the physical path.

After a railway carriage or locomotive breaks, later shells can hit its
authored damaged collision mesh. The contact stops the shell without
destroying the same object again. Destructible scene impacts use the
surface in the client catalog for the impact effect.
See the [Ensk replay evidence](battle-replays.md#ensk-railway-impacts-from-2026-12-04).

The maximum ballistic segments and ballistic integration step settings
set a per-leg time budget for curved flight. The physics timeline may
split an integration step into shorter sweeps. The fixed active-shell
capacity is 256 per arena. Reaching the effective range retires the
shell and lets the client expire its tracer.

### Projectile tracers

For SPGs, Training compares the **shell’s path** with a three-dimensional draw
sphere around each recipient. The default radius is 565 m. A round can enter
from behind the camera or from a shooter outside draw range. The first
`Avatar.showTracer` for that recipient carries the shot ID, start position,
velocity and remaining range for the corresponding 100 ms flight sample. The
recipient gets one launch per leg and its terminal tracer stop or scene effect,
including when the endpoint lies outside the sphere. An earlier impact can
end the shell before it reaches another recipient. The same rules apply to SPG AP and HE.
The graphical client chooses how to render the shell effect.

A live SPG’s native `Avatar.moveTo` supplies the detached camera position in
strategic and trajectory view. Rebinding to its own vehicle restores the hull
as the view center. First-person observers can follow a driver’s camera.
These camera inputs affect tracer delivery independently of spotting and gun aim.

The **Minimum hidden artillery tracer offset** defaults to 10 m. **Additional
random artillery tracer offset** defaults to 20 m. Both accept finite
nonnegative distances through the largest finite `f32`. With
Combat RNG enabled, Training samples the additional distance uniformly up to
that setting and starts at the first eligible flight sample. Disabling RNG
uses the minimum. Wargaming publishes the 10 m minimum. The additional spread
is a Training approximation fitted to the observed one- and two-tick starts.
An independently visible shooter can produce a full-range muzzle launch.
[Wargaming’s SPG changes](https://worldoftanks.com/en/news/updates/update-1-13-spg-changes/) ·
[Replay recipients, positions and camera modes](battle-replays.md#artillery-tracer-recipients-and-camera-position)

For other vehicles, Training uses the 565 m draw range for known sources and
the archived direct-view rule for hidden sources, within 445 m and 25° of the
viewing direction. The direct-view approximation uses the viewer’s gun.
Production viewport selection for hidden non-SPG shots in strategic view
remains unverified.

Opposing seats receive an enemy artillery minimap marker when an SPG shell
reaches a vehicle, terrain or terminal scenery. Both AP and HE produce a
marker. The current client displays the impact position for ten seconds
in direct, artillery and postmortem views when the marker is enabled. An
observer outside tracer range can receive just the marker. [Recorded recipients](battle-replays.md#artillery-tracer-recipients-and-camera-position)

### Critical damage and recovery

Shell definitions can protect whole groups or named module materials.
`deviceDamagePossibility/protectFromDirectHits` applies to a projectile
strike and to the internal detonation of a penetrating HE shell. `protectFromIndirectHits` applies to spall and exterior artillery blast. Battles resolves these
lists before the module damage roll. In the EU `v.2.4.2.1 #1011` resource
bundle checked on 2026-12-04, 45 national shell definitions protect crew
from direct hits and 52 protect internal modules and crew from indirect
hits. Groups and material IDs come from `vehicle_common.xml` and
`system/data/material_kinds.xml`. [Shell reader](references/wot-src/sources/res/scripts/common/items/vehicles.py)

Each nonpenetrating explosion can injure up to half of the vehicle's crew.
Training rounds the limit up for odd-sized crews. In Admin, **Maximum crew
fraction injured by a nonpenetrating explosion** accepts values from 0 to 1.
An HE main-armor penetration can injure every crew member that the shot
reaches. Mounted equipment can lower both direct and explosive crew hit
chances through `miscAttrs/crewChanceToHitFactor`. The current Spall Liner
multiplies those chances by 0.5 in an ordinary slot or 0.4 with the matching
slot bonus. [Wargaming HE support][eu-he-support]

Vehicle HP, module HP and crew state are independent. The implementation uses packaged client collision materials and an estimated engine compartment where exhaust hardpoints are available. One projectile can
affect more than one of them along its path. The archive describes a
module-specific chance to take damage after a hit and a separate crew chance
for direct hits and explosions. Treat the historical probabilities and perk
adjustments as test hypotheses.

The archived hit-to-damage probabilities are 100% for suspension, 45% for
engine, fuel, optics, radio and turret ring, 33% for the gun, and 27% for
the ammunition rack. It lists crew incapacitation at 33% for AP/APCR/HEAT
contact and 10% for an internal blast. The article also describes a
Deadeye adjustment. The EU `v.2.4.2.1 #1011` common materials for commander,
driver, gunner, loader and radio operator instead give 33% projectile and
15% explosion chances. Battles reads those values from each contact's
material and applies the mounted equipment factor.

| Subsystem | State changes described in the article |
| --- | --- |
| Tracks and suspension | A broken track immobilizes a vehicle. Hit location and vehicle-specific mechanisms such as reserve tracks affect disablement and recovery. The article marks its track damage multiplier as unofficial. |
| Engine and fuel | Engine damage can impair mobility. The archive describes an ignition roll on engine destruction and automatic ignition at zero fuel tank HP. Fire deals repeated damage to the vehicle and its internals and affects concealment. Firefighting, crew perks and extinguishers affect prevention or recovery. |
| Gun, turret, optics and radio | Damage or destruction can worsen accuracy, restrict elevation or traverse, prevent firing, or reduce view or signal range. |
| Ammunition rack | Damage slows reloading. Destruction can detonate a loaded rack and destroy the vehicle regardless of its remaining HP. The archive gives an exception for an empty rack. |
| Crew | Loss of a crew member impairs the corresponding role. Loss of the full crew can end participation with hull HP remaining. First aid restores eligible incapacitated crew. |
| Passive and active repair | Crew repair can restore a destroyed module to a functional but damaged state. Repair kits can restore modules fully, with scope and cooldown depending on the consumable. Verify module HP thresholds, timer inputs and cooldowns. |
| Ramming and falling | Vehicle collisions can impart motion and deal damage. The archive's ramming model depends on relative speed, vehicle mass, contact armor and modifiers such as Spall Liner and Controlled Impact. Training and Admin Battles implement [ramming HP damage](ramming.md). [Fall damage](#fall-damage) applies to qualifying landings. Controlled tests cover grounded impacts with solid walls and breakable props. A production HP rule for striking a fixed wall on level ground remains unverified. |

#### Crew seats and remaining hull HP

The EU `v.2.4.2.1 #1011` extraction on 2026-12-04 contained 5,269 vehicle
part meshes with 3,772,241 material-tagged triangles. Of the eight crew
materials named in `system/data/material_kinds.xml`, only `driver` and
`radioman_1` occurred. The M3 Light hull has 28 triangles for each and was
the only mesh with a crew material. Its four seats are commander (also
loader), gunner, radioman and driver. Training keeps both authored surfaces
using the common material's zero thickness and hit probabilities when the
hull has no local material override. For a material marked `collideOnceOnly`,
the entry and exit faces of one component share one penetration charge and
one opportunity for injury, including when the hit roll misses.
Ramming, falls, shots and splash all
select injuries from modeled positions. None of the vehicles in this
extraction supplies positions for every seat. The installed packages contain
5,331 vehicle `collision_client/*.havok` files and no vehicle
`collision/*.havok` counterparts for the separate server collision model
references. [Client material lookup](references/wot-src/sources/res/scripts/client_common/shared_utils/vehicle_utils.py)
and [material definitions](references/wot-src/sources/res/scripts/common/items/vehicles.py).

The client tracks activity per crew seat. With `isCrewActive=false` and
positive HP it enters its death lifecycle. Above water it keeps the
undamaged vehicle model and plays the crew-death effect. The property is
visible to all clients receiving the vehicle. Across 50 public replays with
post-battle results, 1,213 of 1,500 vehicle entries had a positive
`deathCount`. Four of those entries had remaining HP, all with the vehicle
as its own `killerID` and `deathReason=5` (drowning). The Lakeville example
ended with 770 HP for vehicle 19834837. The other three had 1,208, 1,950
and 1,640 HP. The sample contains no shot-attributed full-crew defeat.
Its shooter, driver and observer message order remains unverified.
[Vehicle lifecycle](references/wot-src/sources/res/scripts/client/Vehicle.py),
[damage visuals](references/wot-src/sources/res/scripts/client/vehicle_systems/vehicle_damage_state.py),
[replay 1522](https://wotlytics.com/api/v1/replays/1522/download/),
[replay 1665](https://wotlytics.com/api/v1/replays/1665/download/) and
[replay 1696](https://wotlytics.com/api/v1/replays/1696/download/).

#### Engine fire

The archived wiki describes ignition on engine destruction. Wargaming's
support guide describes ignition regardless of remaining engine HP. Training
follows the support guide for engine hits and the archive for transmission hits.
A hit on authored transmission geometry damages the shared module without
rolling for ignition. The installed engine supplies its ignition probability. The
server applies the threshold to the rolled module damage. The client bundle
names the threshold `minFireStartingDamage` and loads it on the engine
descriptor. The exact production damage operand is unverified. Fuel tank
ignition uses the transition to zero fuel tank HP on authored geometry.
The original attacker keeps credit throughout the fire, including if they
leave the arena. Repeat hits during a fire leave its remaining duration and
attacker intact. [Archived fire mechanics](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Fire_Damage) · [Wargaming module damage guide](https://wargaming.net/support/en/products/wot/article/15762/?redirect_lang=en)

When engine or fuel tank HP crosses the module's critical threshold or reaches
zero, the driver receives the corresponding module state in
`OwnVehicle.vehicleDamageInfoList`. Automatic recovery sends the repaired
state and refreshes `OwnVehicle.destroyedDevicesIsRepairing`. The timer list
also includes tracks with repairs in progress. A hit above the critical
threshold can ignite the engine without changing its module icon.

In the sampled WZ-113G FT bundle, the hull has exhaust hardpoints for an
estimated engine compartment. The vehicle collision meshes contain no fuel
tank triangles, so that vehicle can have an engine fire in Training and has
no modeled fuel tank strike.

The extracted client hull meshes rarely contain engine triangles. Training
prefers authored engine geometry where present. Otherwise it estimates a
volume inside the mounted hull's collision bounds, centered laterally and
vertically. The average longitudinal position of the exhaust hardpoints
anchors the volume, which is moved inward as needed to fit the bounds. A shot
must reach that volume through actual armor and pass the engine's module
damage roll. The
estimate may differ from the production hitbox, especially on vehicles
with exhaust routed away from the engine.

**Admin → Battles → Battle parameters → Fire** exposes the settings below.
Native Training Rooms use the same defaults.

| Setting | Default | Accepted range |
| --- | ---: | ---: |
| Estimated engine compartment width | 0.70 of hull width | 0–1 |
| Estimated engine compartment height | 0.75 of hull height | 0–1 |
| Estimated engine compartment length | 0.35 of hull length | 0–1 |
| Minimum module damage for engine ignition | 21 HP | 0–65,535 HP |
| Fire tick interval | 0.5 s | 0.1–10 s |
| Fire damage ticks | 12 | 0–30 |
| Maximum HP lost on the first tick | 4% of maximum vehicle HP | 0.01–25% |

A zero compartment dimension disables the estimate. Zero fire ticks disables
ignition. Damage declines linearly with the remaining tick count and rounds
to at least 1 HP while the target is alive. The cadence comes from production
replays. Damage, decay and total duration are server estimates.

The burning vehicle receives the `Fire` component on every entered client
and in the arena snapshot for late arrivals. The driver also receives
`Fire.fireInfo` with the ignited module, attacker and server time, which
drives the fire HUD and warnings. The attacker receives the ignition flag
and damage log entries. Damage ticks replicate health to all witnesses,
update `OwnVehicle.vehicleHealthInfo` for the driver and use fire attack
reason in the private attacker and victim logs. Component removal stops the
effect after burnout, destruction or round end. See the
[replay evidence](battle-replays.md#vehicle-fire).

Secondary module and crew damage from burning, firefighting perks, extinguishers, and the production treatment of some
front-mounted transmissions remain open.

#### Tracks and automatic repair

Each side has its own HP from the equipped chassis. A shell that penetrates
a modeled track plate applies the shell's rolled vehicle damage to the track's
own HP. A hit at the drive sprocket or idler uses that value in full. The
center divides it by the chassis's `bulkHealthFactor`. The server projects
the end zones inward from the track collision mesh using the named front and
rear driving wheel radii and the wheel-size coefficient in the client reader.
This projection approximates the production hitzones. When the bundle lacks
usable zone data, a penetrated track takes full damage. Repeated contacts on
one track along the resolved path count once. A shot that
crosses both track plates below the hull can damage both with zero hull damage. When an AP or APCR shot crosses the hull, the server
requires enough penetration for the entry and exit faces and the far track.
The server applies hull damage once. This is a simulation rule for the
client-supplied meshes, pending comparison with a controlled live shot.

A track that reaches the chassis's regeneration threshold is marked damaged.
At zero HP it breaks and disables powered movement and hull steering until
both tracks are functional. Grounded broken tracks apply the existing service
brake response to arrest longitudinal momentum and hull rotation, including
after a collision. The selected brake deceleration and turn response parameters
also govern this stop. Gravity and external collision forces still apply.
See the [Abbey replay evidence](battle-replays.md#abbey-track-break-capture-from-2026-11-29).
The turret and gun can still operate. Each side
repairs on its own timer and returns at its chassis regeneration HP. A damaging
hit on a broken track restarts that side's full repair time. The countdown
updates even when the shot deals zero hull HP damage. The
loadout projects the base chassis repair time, the crew's average trained
**Repairs** perk (scaled by perk efficiency), and passive general and
suspension repair-speed modifiers from equipment and consumables. The
**Automatic track repair time multiplier** under **Admin → Battles → Battle
parameters → Tracks** defaults to 1.0 and accepts 0.1–10.0. Training Rooms use
the default.

The driver's `OwnVehicle.vehicleDamageInfoList` carries the side and damage
or repair code before `OwnVehicle.destroyedDevicesIsRepairing` carries the
countdown. The client's `ModulesCtrl` registers the destroyed chassis side
before applying its timer, and the server initializes both properties on
vehicle entry. `Vehicle.publicStateModifiers` carries broken-track extras to both
clients for the damaged model. The shooter receives
`CHASSIS_DAMAGED_BY_PROJECTILE` in `Avatar.showShotResults` for direct
track strikes. The extra IDs come from the bundle's
`scripts/item_defs/vehicles/common/vehicle.xml` in its declared order. The
client reference routes these fields through `OwnVehicleBase`,
`Avatar.showVehicleDamageInfo`, and `TrackHealth`. The schema and serialized
updates are covered by the battle tests. Native audio and rendering still need
a two-client check.

Local validation used EU production build `2.4.2.5524`, labeled
`v.2.4.2.0 #1000` by the client, with executable SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The extracted T1 Cunningham chassis mesh has separate left- and right-track
materials with a projectile damage chance of 1.0. A two-participant battle
test with a controlled collision fixture decodes the shooter and driver
feedback and checks that the repairs trace back to the shot. In the same
bundle, the AMX 30 B's APCR lists 390 vehicle damage and 150 internal-module
damage. The HWK 40 has 240 HP per track and a center divisor of 3. At the
nominal roll the simulation applies 390 HP at either end or 130 HP at the
center. The track damage zones and divisor are based on
[controlled live tracking tests](https://www.reddit.com/r/WorldofTanks/comments/1p5a0ry/the_mechanics_of_tracking_tanks/),
`Chassis.drivingWheelsSizes` in the client reference, and the extracted chassis
definition.

The scope covers the primary left and right tracks. Repair kits use the
[consumable workflow](#consumables). Reserve tracks and the situational
Field Support perk remain open. See the
[archived battle mechanics](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics)
and [current crew guide](https://worldoftanks.eu/en/content/guide/game-mechanics-and-achievements/crew-training/).

### Hit interpretation and voice cues

A stopped tracer, ricochet, non-penetration or external-module hit can all
produce effects with zero hull damage. An apparent shell passing through a
vehicle can also result from prediction, missing tracer effects, a gap in
collision geometry or a cosmetic part with no collision. Compare server
contact and the effects seen by shooter and target before assigning a cause.

A screen or external device followed by a hull or turret contact can produce
two component-local hit points in `Vehicle.showDamageFromShot`. Each viewer
with the target entity receives the points. Only the shooter receives the
combined screen, device and main-armor flags, when the target is visible.
The hit direction identifies each critical or destroyed device by its native
bit and each injured crew member by role. A ricochet that continues uses
intermediate effect 1 in the segment and final ricochet code 2 in its material
parameters. Its reflected tracer reuses the incoming shot ID.

A track can take damage with zero hull HP loss, including when a shell
continues into the hull and ricochets. The driver's
`Avatar.showOwnVehicleHitDirection` sends zero HP damage with the track
critical or destroyed bit and the blocked flag cleared. The client's
`crits_mask_parser` maps that bit to the track icon in the critical-hit
direction indicator. The shooter receives the chassis damage and device
penetration flags in `Avatar.showShotResults` for the track-hit cue.
For a damaged module, the public segment can carry effect 6
(`ARMOR_PIERCED_DEVICE_DAMAGED`). A broken module or injured crew member can
carry effect 5 (`CRITICAL_HIT`). The material parameters separately describe
what happened to the plate: a penetrated track with no hull hit retains
material effect 0, and a penetrated hull retains material effect 4. A track
critical can have zero hull damage and `lastMaterialIsShield` set. The native
client consumes both fields when choosing a visual or voice cue. The tests
cover bare tracks and layered contacts that also block, ricochet or penetrate.
Native rendering remains unverified.

The article's voice inventory maps cues to round start, auto-aim acquisition
and loss, hit outcome, enemy destruction, damage and recovery by module,
crew loss by role, vehicle or crew defeat, and friendly destruction. It
describes cases where several hit outcomes apply but the client plays one
cue. It also lists historical unused cues for reload, spotting, nearby
explosions, allied and enemy deaths, and round results. Map these to semantic
events and verify cue selection in the client.

## Remaining projectile and damage work

- **HE and artillery.** Establish the production spall and fragmentation
  formulas, splash exposure and falloff, and stun stacking and penalties.
- **Modules and crew.** Fill gaps in the internal hit geometry, implement the
  remaining module and crew penalties, and handle full crew incapacitation.
  The client's `Avatar.updateVehicleHealth` enters postmortem with positive
  hull HP when `isCrewActive` is false. Training enters postmortem
  on hull destruction and on drowning with hull HP remaining. A production recording of the last crew injury
  would establish the public and private packet sequence for this case.
  Calibrate fire damage and passive module repair timing.
- **Tracers and aim.** Verify strategic viewport selection for hidden non-SPG tracers. Capture the current native lock transitions and compare client
  aim, authoritative gun pitch and impact for the same shots.
- **Native client validation.** Verify stun timers, module and crew indicators,
  ammo-rack effects, and artillery tracers in a live client session.

## Evidence for unresolved rules

- Use the [current resource bundle](resources.md) to identify vehicle, shell
  and arena inputs. Resource values establish what the client ships. Runtime
  modifier order, server timers and server decision rules need separate evidence.
- Use [battle replays](battle-replays.md) for observed sequences. Use a
  controlled bidirectional capture to verify client commands and delivery,
  with both the initiating and observing clients recorded for per-viewer rules.
- Record mode, client identity, input setup and observed outcome. Keep the
  archive's exact formulas, timing tables, random distributions and reward
  coefficients historical until evidence supports their use on current EU.

[eu-communication]: https://worldoftanks.eu/uk/news/general-news/1-10-battle-communication/
[eu-matchmaker]: https://worldoftanks.eu/en/news/general-news/update-2-0-matchmaker/
[eu-history]: https://worldoftanks.eu/en/content/docs/release_notes/
[eu-crew]: https://worldoftanks.eu/en/news/general-news/crew-perks-expansion-2026/
[eu-spotting]: https://wargaming.net/support/en/products/wot/article/10222/
[eu-concealment-video]: https://www.youtube.com/watch?v=rgEE7L7jXvI
[blitz-spotting]: https://wargaming.net/support/en/products/wotb/article/15414/
[eu-cadence]: https://worldoftanks.eu/en/news/general-news/version-916-spotting-improvement/
[eu-penetration]: https://worldoftanks.eu/en/content/guide/newcomers-guide/how_to_survive/
[eu-he-support]: https://wargaming.net/support/en/products/wot/article/15053/
[eu-he]: https://worldoftanks.eu/en/news/general-news/1-13-HE-shells/
[eu-movement]: https://worldoftanks.eu/en/news/general-news/ver914-new-physics-final/
[eu-recovery]: https://worldoftanks.eu/en/content/docs/release_notes/release-notes-1-22/

[wg-archived-battle-mechanics]: https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics

## Random Battle queue protocol

The installed EU client's `res/packages/scripts.pkg` confirms the garage
commands in the table. On 2026-12-09, disassembly of `scripts/client/Account.pyc`
and `scripts/common/AccountCommands.pyc` from client `v.2.4.2.1 #1011`,
executable SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`,
showed that all three use `REQUEST_ID_NO_RESPONSE`. Their native response is an
Account callback. The gateway binds the callbacks against the current bundle's
entity definitions when it starts. [Client Account](references/wot-src/sources/res/scripts/client/Account.py) · [Account schema](../src/player-sessions/src/infrastructure/schema.rs)

| Garage action | Account base method and command | Account callback |
| --- | --- | --- |
| Click Battle in Random Battles | `doCmdIntArr`, 700, arguments `[1, vehicleInventoryID, gameplaysMask, arenaTypeID]` | `onEnqueued(1)` or `onEnqueueFailure(1, JOIN_FAILURE, "")` |
| Refresh the queue screen | `doCmdInt3`, 502, arguments `[1, 0, 0]` | `receiveQueueInfo` with `classes` and `players` |
| Leave the queue | `doCmdInt`, 701, argument `1` | `onDequeued(1)` |

The compiled `RandomQueueProvider.processQueueInfo` sums the `classes` list
for the displayed total. It indexes that list using `VEHICLE_CLASS_INDICES`
in the order light, medium, heavy, artillery, tank destroyer. The queue screen
requests another snapshot every five seconds. Counts include queued humans
whose match is being prepared until handoff, cancellation, or failure.
The oldest ready ticket starts matchmaking on the server timer even if no
queue-info request arrives. [Queue provider](references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/lobby/battle_queue/battle_queue.py) · [Class indices and queue types](references/wot-src/sources/res/scripts/common/constants.py) · [Gateway adapter](../src/player-sessions/src/infrastructure/gateway/random_queue.rs)

A duplicate admission keeps the first vehicle and its original deadline.
Disconnecting or explicitly leaving cancels that admission, including during
arena preparation. A subsequent entry creates a new ticket. Players whose
garage writes are in progress keep their place and become eligible when the
writes finish. If preparation fails, the gateway sends `onKickedFromQueue(1)`
to the affected queued players. A successful handoff sends `onArenaCreated()`
before replacing the garage Account with its arena Avatar. The encrypted E2E
peer exercises the garage and battle wire sequence. Timing and roster policy
are server choices. [E2E flow](../tests/support/random_battle_flow.rs) · [Arena handoff](../src/player-sessions/src/infrastructure/gateway/battles.rs)
