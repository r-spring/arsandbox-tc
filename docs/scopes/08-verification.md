# Part 8: Verification

How we know TC does what the C++ program does, and when it is allowed to be released and, later, to run the
exhibit. The other parts name their own checks; this part builds what those checks need and holds the gates.

## Why it is a part of its own

A rewrite has no old code to lean on. The only proof that it is right is a comparison with the program it replaces,
on the same input. That needs work on the C++ side too, and it has to exist before the first comparison, so it is
planned, not improvised.

## In scope

**A reference build of the C++ program.** The 5.1.304 code with additions on a branch of its own. It is built in
the packaging containers (`packaging/Dockerfile`), which hold Vrui and the Kinect package, and run from an unpacked
folder; it is never installed:

- A fixed-step mode: a set simulation time step and no dependence on frame time, because today the simulated time
  per frame is frame time times `waterSpeed`, so a faster build runs differently.
- Dump commands that write the filtered depth image and the water-level grid of the current frame to files.
- GPU timer queries around the water sub-steps and the surface pass, and CPU time for the filter thread. Today only
  the CPU time to submit the water loop is measured, which is not the real cost (`01-inventory.md` §7).
- The graphics driver and version written to its log.

**Shared input.** Streams played from files: synthetic scenes written out with `tools/synth-kinect`, and one
recording from the real camera. Each has its own box layout and a projector matrix that both programs load, and a
fixed command script (for water: add, wait, drain). The built-in synthetic source is not used for comparisons,
because the C++ program ignores the projector matrix with it. Scenes are generated from seeds, not stored; the
recording is stored once. Test scenes use irregular natural shapes. Every record names the colour mode it was made
in (`03-terrain.md`, "Colour output").

**The comparison tools.** Small programs that compare two depth dumps, two water dumps and two pictures and print
how many values differ by how much. They run in the automatic builds.

**The gates.**

| Gate | What must hold | Where |
|---|---|---|
| G0 Reference | Pictures, dumps and timings of the reference build are recorded for every shared input | exhibit PC, without the projector |
| G1 Same result on Linux | Checks 2 of part 2, 2 to 4 of part 3 and 1 to 3 and 5 of part 4 pass against G0 | same PC as G0 |
| G2 Windows | The same checks pass on a Windows PC. Speed is compared with G1 only if the PC can start both systems; otherwise the figures are reported as they are | Windows test PC |
| G3 Real sand | With the exhibit's camera, projector and unchanged calibration files: contour lines sit on the real sand as they do with the C++ program; one hour without a stall; at least 99% of camera frames processed; the delay from moving sand to moving picture is no longer than the C++ program's, filmed in slow motion | exhibit |
| G4 Install | The install checks of part 7 | clean systems |

- A preview release needs G1, G2 and G4.
- Running the exhibit on TC needs G3 as well, and the fork features, which are a later scope.

**Rules for every test.**

- Tests run without windows on anyone's desktop: a hidden window or a virtual display. Pictures and dumps need no
  camera and no screen. Timings need the real graphics chip, so those runs open a window on a real screen; they are
  announced first and say so in their report.
- On the exhibit PC, no running sandbox is ever stopped by name; a test stops only what it started.
- A report gives the command that was run and its output. "Passes" without them does not count.
- Whoever built a part does not also do its final check.

## Out of scope

Comparing the fork features (their gates come with their scopes). Testing cameras other than the Kinect v1.
Load tests on PCs slower than the exhibit's. Long-term soak tests beyond one hour.

## Done when

1. The reference build exists on its branch, and G0 is recorded: files, the commands that made them, and the PC's
   processor, graphics chip and driver.
2. Running the reference build twice gives identical dumps, which shows the fixed-step mode is deterministic. If it
   is not, the remaining source of variation is found before any comparison with TC.
3. The comparison tools are in the automatic builds, with G0's files or the means to regenerate them.
4. Each gate has a written procedure a second person can follow, and a place where its results are kept.

## Risks and unknowns

- **The reference may not be deterministic** even with a fixed step, because the water loop reads back one value
  per frame and the filter runs on its own thread. Check 2 is there to find out early.
- **The tolerances in the other parts are first guesses.** They are set after the first real comparison, each
  change written down with its reason.
- **G2 needs a Kinect and a projector at the Windows test PC** (overview, "Still open").
- **G3 needs the exhibit**, with the Kinect and projector connected and no visitors. It is the one gate that cannot
  be automated.

## My calls

- The reference additions live on a branch and never ship: they change how the program runs.
- Scenes are generated from seeds, not stored as large files in the repository.
- Speed on Windows is not held to the Linux figure unless the same PC can start both systems.
