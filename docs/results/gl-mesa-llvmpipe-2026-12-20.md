# Graphics proof (gl-check) on Mesa llvmpipe under Xvfb, 2026-12-20

Plan: [Task 5](../plans/2026-12-20-step-0-proofs.md#task-5-the-graphics-proof). This is the software-renderer run
on the owner's Linux PC, not a run on its real graphics chips (those need a real screen session and get their own
files).

**Verdict:** every check passes, exit code 0. OpenGL 4.6 is refused; the program steps down to 4.5 core and runs
every check on it.

## Machine and software

- Debian GNU/Linux 13 (trixie), kernel 7.2.12+deb13-amd64, x86_64.
- Mesa 25.0.7-2+deb13u1, llvmpipe (LLVM 19.1.7, 256 bits); Xvfb 2:21.1.16-1.3+deb13u4.
- rustc 1.100.1; winit 0.30.13, glutin 0.32.3, glutin-winit 0.5.0, glow 0.18.0, raw-window-handle 0.6.2.
- Window system path: X11 (gl-check forces X11 on Linux), GLX (glutin-winit's default on X11), hidden window.
- gl-check source: the commit that adds this file.

## Commands

As the plan gives them:

```
xvfb-run -a cargo test -p gl-check
xvfb-run -a cargo run -p gl-check
```

On this PC they were run as below. The session's `TMPDIR` contains a space, and `xvfb-run` passes its auth file to
Xvfb unquoted, so Xvfb would not start. `xvfb-run` alone gets a space-free `TMPDIR` (it removes its own folder
there on exit); the command inside gets the original back. Nothing else differs.

```
T="$TMPDIR"; TMPDIR=$XDG_RUNTIME_DIR xvfb-run -a env TMPDIR="$T" cargo test -p gl-check
T="$TMPDIR"; TMPDIR=$XDG_RUNTIME_DIR xvfb-run -a env TMPDIR="$T" cargo run -p gl-check
```

The local checkout path in the output is shortened to `<repo>`, and the home folder to `~`. Each `exit=` line is
the command's exit status, added by the shell after the run.

## `xvfb-run -a cargo test -p gl-check`

```
   Compiling gl-check v0.1.0 (<repo>/proofs/gl-check)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.26s
     Running unittests src/main.rs (target/debug/build/gl-check/8c8e555ac6d930a4/out/gl_check-8c8e555ac6d930a4)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests/report.rs (target/debug/build/gl-check/f0e866a2e08ce912/out/report-f0e866a2e08ce912)

running 1 test
test runs_headless_and_reports ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

exit=0
```

## `xvfb-run -a cargo run -p gl-check`

```
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.05s
     Running `target/debug/gl-check`
CHECK context PASS 4.5; refused 4.6 ([a7] GLXBadFBConfig)
CHECK mrt_rgba32f_rect PASS 2 GL_RGBA32F rectangle attachments, complete
CHECK float_roundtrip PASS [-1.5, 0.25, 3000000.0, 1.0] and [1e-6, -2.0, 0.5, 7.0] read back bit for bit
CHECK rect_sampler_330 PASS 16 distinct GL_R32F texels read back exactly
CHECK rect_sampler_450 PASS 16 distinct GL_R32F texels read back exactly
CHECK r32f_readback_1px PASS -87.6543
CHECK grid_strip PASS 306081 pixels, each covered once
CHECK timer_query PASS grid draw 22924426 ns
CHECK srgb_default_fb INFO sRGB-capable
GL vendor=Mesa renderer=llvmpipe (LLVM 19.1.7, 256 bits) version=4.5 (Core Profile) Mesa 25.0.7-2+deb13u1 glsl=4.50
exit=0
```

GL line:

```
GL vendor=Mesa renderer=llvmpipe (LLVM 19.1.7, 256 bits) version=4.5 (Core Profile) Mesa 25.0.7-2+deb13u1 glsl=4.50
```

## Two more runs of the same build

Not asked for by the plan; they show the two failure paths of Review Focus 4 and of a missing display.

Mesa capped at OpenGL 3.3 (`MESA_GL_VERSION_OVERRIDE=3.3 MESA_GLSL_VERSION_OVERRIDE=330`, same `xvfb-run` line,
`target/debug/gl-check`): 4.6, 4.5 and 4.3 are refused, 3.3 is obtained, every later check still runs, and
`rect_sampler_450` is INFO, not FAIL.

```
CHECK context PASS 3.3; refused 4.6 ([a7] GLXBadFBConfig), 4.5 ([a7] GLXBadFBConfig), 4.3 ([a7] GLXBadFBConfig)
CHECK mrt_rgba32f_rect PASS 2 GL_RGBA32F rectangle attachments, complete
CHECK float_roundtrip PASS [-1.5, 0.25, 3000000.0, 1.0] and [1e-6, -2.0, 0.5, 7.0] read back bit for bit
CHECK rect_sampler_330 PASS 16 distinct GL_R32F texels read back exactly
CHECK rect_sampler_450 INFO context 3.3 is below 4.5, not run
CHECK r32f_readback_1px PASS -87.6543
CHECK grid_strip PASS 306081 pixels, each covered once
CHECK timer_query PASS grid draw 19355694 ns
CHECK srgb_default_fb INFO sRGB-capable
GL vendor=Mesa renderer=llvmpipe (LLVM 19.1.7, 256 bits) version=3.3 (Core Profile) Mesa 25.0.7-2+deb13u1 glsl=3.30
exit=0
```

No display at all (`env -u DISPLAY -u WAYLAND_DISPLAY target/debug/gl-check`, so nothing can reach the desktop):
every check is still listed, the exit code is the number of FAIL lines, and there is no GL line because there is
no context. In the same environment `cargo test -p gl-check` skips the test with
`skipped: DISPLAY is unset (run under xvfb-run -a)` and reports it as passed.

```
CHECK context FAIL no event loop: os error at ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/winit-0.30.13/src/platform_impl/linux/mod.rs:788: Failed to open connection to X server
CHECK mrt_rgba32f_rect FAIL no context
CHECK float_roundtrip FAIL no context
CHECK rect_sampler_330 FAIL no context
CHECK rect_sampler_450 FAIL no context
CHECK r32f_readback_1px FAIL no context
CHECK grid_strip FAIL no context
CHECK timer_query FAIL no context
CHECK srgb_default_fb INFO no context
exit=8
```

## Notes

- `srgb_default_fb`: Xvfb's GLX offers an sRGB-capable framebuffer config, and gl-check picks one when offered.
  Task 8 expects the C++ reference to print `srgb=0` under Mesa software rendering; if it does, the difference
  lies in what Vrui asks for, not in what this server offers.
- `timer_query`: the number is llvmpipe's time for the 640 by 480 grid draw. It says only that the query works;
  it is no timing figure for real hardware.
