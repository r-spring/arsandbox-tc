# Part 9: Fork features

Everything the fork adds to the plain sandbox that TC does not have yet: the living overlays (reaction-diffusion,
crust, slime), colour cycling and the world label, the abyss game, hand gestures, the easter eggs, and what keeps the
exhibit running by itself (world auto-cycle, playlists, the arcade buttons). Facts below are from the fork at commit `28e2d39`; the
line numbers in the fork's `docs/rewrite/01-inventory.md` are 70 to 90 lines out of date since then.

## Already in TC

The 14 worlds, as world files. The 12 toys, as animation layers (up to eight per world, with blend modes, opacity,
speed and a height band), including the channels the fork implements: noise, sand height, water and the previous
frame. The lava look of red water. World switching by key and command, and the look editor. Sand sculpting with the
mouse (left raises, right digs; the fork's brush, 6 cm wide at 10 cm a second, held inside the valid heights).

The conversion left out what TC could not do yet; each world file says so in its first lines (for example "this
world also has crust, reaction-diffusion, wave bursts").

## What it replaces

| Feature | Fork files (lines) | Worlds using it |
|---|---|---|
| Reaction-diffusion | `ReactionField` (750), `ReactionUpdateShader.fs` (228), `SurfaceAddReaction.fs` (91) | 12 of 18 scripts |
| Crust | `CrustField` (419), `CrustUpdateShader.fs` (88), `SurfaceAddCrust.fs` (124) | 4 |
| Slime (Physarum) | `PhysarumSim` (653, CPU), `PhysarumField` (264), `SurfaceAddPhysarum.fs` (74) | 3 |
| Colour cycling | `ElevationColorMap::updateColorCycle` (`ElevationColorMap.cpp:298-376`) | 0 at start; buttons |
| World label, world reset | `Sandbox.cpp:3956-4039`, `:4849-4868`, `:5134-5165` | all |
| Abyss game | `AbyssGame` (2,763), `NavField` (626), sprites (289), `SurfaceAddAbyss.fs` (807), turtle and gulls in `Sandbox.cpp:3280-3436` | 5 |
| Hands and gestures | `HandExtractor` (fork's 92 added lines), `HandTracker` (274), `FistBumpDetector` (519), `Shockwave` (233), halos and hearts in `Sandbox.cpp:2197-2301, 2580-2695` | wave bursts in 2 |
| Easter eggs | `EggTriggers` (526), payoffs and read-back in `Sandbox.cpp:2348-2488, 3499-3566, 5056-5089` | off as shipped |
| Exhibit operation | world auto-cycle (`Sandbox.cpp:2310-2321, 2513-2520`), `bin/arcade-buttons.py` (1,189), `bin/arcade-map.json`, `bin/next-world.sh` and the other world, toy, ecosystem and reaction cycle scripts, `etc/worlds.list`, `etc/worlds.catalog`, `etc/playlists/`, `bin/curate-worlds.sh` (394) | the exhibit |

## In scope

Six stages. Each ends with a program that runs and is released to the branch on its own.

**Stage 1: world extras.**

- Colour cycling as today: the hue of every colour-map entry turns, brightness kept, at speed/100 turns a second;
  the three forms of `colorCycle`; keys `5` and `6` (×1.5 slower and faster, from 10 up to 60, off below 2);
  `worldColorCycleMaxSpeed` and `worldColorCycleDecaySec` 30 and 30.
- The world label: shown for 7 s when a world starts, in the box's top-right corner, 3.5 cm high and 2 cm in, its
  colours changing every 0.6 s through six high-contrast pairs. `worldLabel` sets or hides it.
- `worldReset` resets what it resets today: wave rings, reaction-diffusion, crust, slime, the abyss game and the
  water, and nothing else.

**Stage 2: the living overlays.** Reaction-diffusion, crust and slime, ported pass for pass on the water grid
(640 by 480), in today's order after the water: crust, reaction, slime upload, then the surface.

- Reaction-diffusion: 14 steps a frame as shipped, the height band −10 to 14 cm, water wipes it and it regrows,
  seeds and regimes as today.
- Crust: grows where the sand in its band has been still for `crustBloomTime` (4 s), halved by digging.
- Slime: 80,000 agents on the CPU, reading the sand and water grids back four times a second, finding dug basins
  and linking them. This is the first reading of grids back for game logic, which part 4 left out.
- The couplings stay: slime feeds and grazes the reaction, the reaction steers the slime, slime holds back crust.
  The four ecosystem states of `ecosystem-cycle.sh` (off, predation, aggressive, mutualism) become one command,
  `ecosystem <state>`.
- World files gain `[reaction]`, `[crust]` and `[slime]` sections with the settings world scripts send today, and
  the 14 worlds get back what the conversion left out. The editor gets a section for each: on or off, colours,
  height band, speed.
- Every command word of these effects keeps today's spelling and arguments.

**Stage 3: running the exhibit by itself.**

- World auto-cycle, on, every 300 s, as the code default is today. Any world change restarts the timer.
- The playlist becomes one setting, `worlds = ["coral-lagoon", "abyss", …]` in `sandbox.toml`, in order. It
  replaces `worlds.list`, `worlds.catalog`, the playlist files and `curate-worlds.sh`; the editor can add, remove
  and reorder.
- The arcade buttons are read by TC itself, from the game controller, on Linux and Windows. The map is a file,
  `buttons.toml`, with today's ten buttons (2 to 11) and the stick: previous and next world, toy off and next toy,
  drain and add water (held: the rate goes back when released), ecosystem cycle, reaction cycle, colour cycle
  slower and faster; the stick steers the whale. The toy, ecosystem and reaction cycles become built-in actions.
  This replaces the Python daemon and the cycle scripts.

**Stage 4: the abyss game.** One whale, up to five squids and 18 fish in the deep parts of the sand; the whale
wanders, spouts, dives to a squid and wins the fight; the squid count follows the area of deep sand; the stick and
`whaleControl` steer the whale for 1.2 s. The turtle and the gulls come with it. Settings with the shipped values
(`etc/SARndbox.cfg:42-79`), commands and keys `U`, `I`, `B` as today. Code the fork never runs (the dig hint, whale
respawn, `findNearestGap`) is not ported.

Creature art of our own (owner, 2026-12-21): the fork's sprite sheet is not used. The same 12 animations, 62 frames
in all: whale swimming and attacking, squid idle, attacking and dying (8 frames each), green and blue fish, dark and
brown ray, crab and turtle (3 each), gull (4). Drawn for TC, with the drawings and the script that builds the sheet
in the repository under its licence. TC reads the sheet's layout file instead of tables compiled into the program.
Until the art is done, the creatures are the shader's drawn silhouettes, its path from before the sprites. Their
motion should feel alive, as the owner asks of every animation: bodies bend along their length, speeds ease in and
out, no two fish move in step.

**Stage 5: hands.** The hand finder with the fork's fist path, the hand tracker, the fist bump with its ring, wave
bursts (`waveBurst`, key `W`), hand halos (off, as shipped), the hearts gesture (four fists together: the Hearts
animation for 12 s), and rain under open hands, as upstream has it. Closed fists only make gestures and no longer rain
(owner, 2026-12-21); today they rain as a side effect of the fork's fist path. The C++ unit tests come across first,
case for case, then the code.

**Stage 6: easter eggs** (owner, 2026-12-21). Shapes built in the sand set off surprises. Five eggs, with today's
shape tests: a crater (Volcano), two peaks of like height 60 to 300 cells apart (TwinPeaks), enclosed water off the
edges, 400 to 40,000 cells deeper than 0.3 (Lagoon), the whole box flat within 1 cm for 8 s (Flat), and any spot dug
to −8 cm or lower (DeepDig). The payoffs as today: the world label for 7 s, rings that add no water, a band of
embers for 30 s, reaction seeds, a slow colour cycle for 60 s, a kraken visit for 20 s. They read the sand and
water grids the slime already reads back; scan every 0.75 s, 120 s between eggs, 10 s to re-arm. Settings
(`eggs*`, `Sandbox.cpp:961-969`) and the commands `eggs on|off [id]`, `eggs only <id>`, `eggStatus` and
`eggFire <0-4>` as today. The C++ tests come across first (`EggTriggers_test.cpp`, 10). Last, because the payoffs need
the rings, the kraken, crust, reaction and colour cycling from the stages before.

## Out of scope

- The sculpting commands `sculptAt` and `sculptReset`: the mouse and the editor's Undo button do their work.
- **The dipping bed.** No world, button or script uses it.
- `toyMask` (a stub today), the toy channels "reaction" and "slime" (never implemented: they show black), the squid
  "worm" in the reaction pattern (`rdSquidWorm` off).
- The effect stack of the December plan (§5.2 step 2): TC's layers already go part of the way; the rest waits until
  this part is done.
- The engineering water mode and its roughness and absorption grids, which some world scripts still set.
- The exhibit's start-up script, screen keep-awake and log handling: part 7.

These answer `error not in this version`, as today.

## Done when

1. Each fork unit test of the ported logic has a Rust twin with the same cases, passing: `HandTracker` (6),
   `FistBumpDetector` (16), `Shockwave` (7), `PhysarumSim`, `EggTriggers` (10), the nav-field clearance test, the
   sprite-clip test.
2. Reaction-diffusion and crust, in fixed-step mode on Mesa llvmpipe with seeds placed by command, match the C++
   reference build at five fixed frames, as pictures with the tolerance of `03-terrain.md` check 2. Needs the
   reference build's fixed-step patch to cover these effects too (`08-verification.md`).
3. Slime, given the same recorded grids and time steps, leaves a trail grid within 0.0001 of the C++'s after 300
   steps (same generator, same seed).
4. The abyss game passes behaviour checks on synthetic scenes: the squid count follows the deep area; on a scene with
   one deep pit the whale reaches the squid and the fight ends within one hunt interval; steering never takes the
   whale onto sand it cannot cross; reset brings back the start.
5. A test sends each of the fork's 77 command words: each one either works or, for the out-of-scope ones only,
   answers `error not in this version`.
6. With a fake controller, every button and the stick do what stage 3 says; on the exhibit, with the real one.
7. On the exhibit, each world side by side with the C++ program, judged the same by the owner; frame rate with all
   of a world's effects no lower than the C++ program's; one hour without a stall.
8. On the rig: a fist bump makes a ring at least 8 times in 10, and no ring fires in 10 minutes of ordinary play.
9. Each egg fires on its synthetic scene (`crater`, `twinpeaks`, `flat`, `deeppit`; the Lagoon on a basin filled by
   command) within 5 s of the scene settling, and none fires in 10 minutes on `maui`. On the rig, each fires when
   built, and none fires in 30 minutes of ordinary play.

## Risks and unknowns

- **The fork's sprite art cannot go into TC**, hence our own (stage 4). The fish and turtle are cut from a paid art
  pack whose terms say nothing about passing it on; the whale is from a CC BY-NC-SA model or re-rendered from
  another, and the fork's notes disagree; the gulls have no recorded source (`assets/sprites-src/SOURCES.md`).
- **The gestures have never been seen working on the rig.** The shipped `handMaxFgDepth 0` probably stops the fist
  bump from firing at all (the settings file says so). Stage 5 needs rig time for tuning.
- **Exact comparison is possible for few of these.** On top of wall-clock time, the C++ shares one unseeded `rand()`
  between the reaction seeds, the abyss game and `Sandbox.cpp`, and the game draws from the C++ library's own
  random distributions. Hence checks 2 and 3 fix the inputs, and check 4 checks behaviour instead.
- **Slime cost.** 80,000 agents on one CPU thread plus two grid read-backs four times a second. Measured in check 7.
- **The eggs have only misfired on the rig.** Sand piled against the wall set off TwinPeaks twice; an edge margin
  fixed it, and no intended trigger is on record. Check 9 is the first.
- **Speed follows frame rate.** Reaction steps per frame and the crust's disturbance average do not scale with time,
  so a faster PC grows patterns faster. Kept, for parity; noted in the guide.

## My calls

- Toys stay TC's animation layers. The fork's `toy*` commands drive one "toy" layer on top of the world's own.
- One random generator per effect with a fixed seed, in place of the shared `rand()`: runs repeat, and nothing on
  screen depends on which numbers come out.
- Three fixes: crust reset works while crust is off (today `worldReset` leaves the old crust drawn); any world
  change restarts the auto-cycle timer (today an arcade press does not, so an automatic switch can follow within
  seconds); the button numbers come from today's map file (2 to 11), not the daemon's built-in 0 to 10.
- The arcade daemon moves into the program: one process less, and it works on Windows.
- Eggs off by default, as shipped, until check 9 passes on the rig; then on. The Lagoon egg's crust speed-up is undone
  when its payoff ends (today it stays at 3 s for good).
- Order: the stages above, by what the exhibit shows most and what it needs to run unattended. Hands come last
  because they need the rig.

## Decided

- The fork's sprite art is dropped; TC gets creature art of its own (owner, 2026-12-21).
- Only open hands make rain (owner, 2026-12-21).
- Every animation should feel organic, the animation layers first (owner, 2026-12-21).
- The easter eggs are in (owner, 2026-12-21). The dipping bed stays out: nothing uses it.
- Mouse sculpting is back, for testing without a camera (owner, 2026-12-21); done.

## Decisions for the owner

None open, apart from approving this scope.
