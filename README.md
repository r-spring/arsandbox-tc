# AR Sandbox TC

AR Sandbox TC ("total conversion") is a from-scratch Rust version of the AR Sandbox, for Windows 10 and 11 and for
Linux, from one code base. The first version covers sand colours, contour lines, water and the set-up of the box and
the projector. It has its own camera code for the Kinect v1 (Xbox 360 Kinect) and draws with OpenGL.

Nothing runs yet. Step 0 is three small proofs: reading depth from the Kinect with our own USB code, checking the
OpenGL features on the graphics drivers, and recording reference output from the C++ program.

- Scopes: [docs/scopes/](docs/scopes/README.md)
- Plan for step 0: [docs/plans/2026-12-20-step-0-proofs.md](docs/plans/2026-12-20-step-0-proofs.md)
- Results of proof runs: [docs/results/](docs/results/)

## Licence

GNU General Public License, version 2 or (at your option) any later version. See [COPYING](COPYING).

## Credit

Based on the Augmented Reality Sandbox (SARndbox) by Oliver Kreylos, UC Davis, through the fork
https://github.com/r-spring/arsandbox.
