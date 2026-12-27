// AR Sandbox TC: tests for 3D remote streaming protocol, codec, server/client loopback, and GL viewer.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::picture::Picture;
use arsandbox_tc::remote::client::RemoteClient;
use arsandbox_tc::remote::codec::{self, EncoderScratch, QuantizedFrame};
use arsandbox_tc::remote::server::{RawGridUpdate, RemoteServer};
use arsandbox_tc::remote::{
    decode_viewer_list, encode_viewer_list, encode_viewer_pose, is_listen_arg, parse_connect_addr, parse_listen_addr, read_client_hello,
    read_message, write_client_hello, write_message, GridSnapshot, LookState, QuantRange, ServerHello, ViewerPose, GRID_BATHY, GRID_SNOW,
    GRID_WATER, MAX_PAYLOAD_BYTES, PROTOCOL_VERSION,
};
use std::io::{Cursor, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn synthetic_terrain(w: usize, h: usize, water_bump: f32, water_level_base: f32) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let (bw, bh) = (w - 1, h - 1);
    let mut bathy = Vec::with_capacity(bw * bh);
    for y in 0..bh {
        for x in 0..bw {
            let nx = x as f32 / bw as f32 - 0.5;
            let ny = y as f32 / bh as f32 - 0.5;
            let r1 = ((nx + 0.14) * (nx + 0.14) + (ny - 0.05) * (ny - 0.05)).sqrt();
            let r2 = ((nx - 0.18) * (nx - 0.18) + (ny + 0.12) * (ny + 0.12)).sqrt();
            let island = 18.0 * (-r1 * r1 * 18.0).exp() + 12.0 * (-r2 * r2 * 24.0).exp() - 8.0;
            bathy.push(island);
        }
    }
    let mut water = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let nx = x as f32 / w as f32 - 0.5;
            let ny = y as f32 / h as f32 - 0.5;
            let ripple = if nx.hypot(ny) > 0.25 { water_bump * (nx * 40.0 + ny * 32.0).sin() } else { 0.0 };
            water.push(water_level_base + ripple);
        }
    }
    let snow = vec![0.0f32; w * h];
    (bathy, water, snow)
}

#[test]
fn address_parsers_accept_valid_and_reject_invalid() {
    assert_eq!(parse_listen_addr("").unwrap(), "0.0.0.0:26000".parse::<SocketAddr>().unwrap());
    assert_eq!(parse_listen_addr("26005").unwrap(), "0.0.0.0:26005".parse::<SocketAddr>().unwrap());
    assert_eq!(parse_listen_addr("127.0.0.1:0").unwrap(), "127.0.0.1:0".parse::<SocketAddr>().unwrap());
    assert!(parse_listen_addr("not-an-addr").is_err());
    assert!(is_listen_arg("26000"));
    assert!(is_listen_arg("127.0.0.1:0"));
    assert!(!is_listen_arg("--source"));
    assert!(!is_listen_arg("synthetic:maui"));

    assert_eq!(parse_connect_addr("sandbox1").unwrap(), "sandbox1:26000");
    assert_eq!(parse_connect_addr("10.0.0.5:26111").unwrap(), "10.0.0.5:26111");
    assert_eq!(parse_connect_addr("[::1]").unwrap(), "[::1]:26000");
    assert_eq!(parse_connect_addr("[::1]:26222").unwrap(), "[::1]:26222");
    assert_eq!(parse_connect_addr("::1").unwrap(), "[::1]:26000");
    assert!(parse_connect_addr("").is_err());
    assert!(parse_connect_addr("host:0").is_err());
    assert!(parse_connect_addr(":26000").is_err());
}

#[test]
fn handshake_and_framing_validate_peers_and_limits() {
    let mut wire = Vec::new();
    let hello = ServerHello {
        version: PROTOCOL_VERSION,
        flags: 1,
        grid_w: 64,
        grid_h: 48,
        cell_size: [1.5, 1.5],
        elev_min: -12.0,
        elev_max: 28.0,
        target_fps: 20.0,
        viewer_id: 7,
    };
    hello.write_to(&mut wire).unwrap();
    assert_eq!(ServerHello::read_from(&mut Cursor::new(&wire)).unwrap(), hello);

    // HTTP traffic is rejected cleanly.
    let http = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
    assert!(read_client_hello(&mut Cursor::new(http)).is_err());

    // 2D PNG stream magic produces a clear mismatch error.
    let mut png_magic = vec![0u8; 44];
    png_magic[0..8].copy_from_slice(b"ARSTCSTR");
    let err = ServerHello::read_from(&mut Cursor::new(&png_magic)).unwrap_err().to_string();
    assert!(err.contains("2D PNG"), "unexpected error: {err}");

    // Oversized message payload header is rejected before allocating.
    let mut bad_env = [0u8; 5];
    bad_env[0] = 1;
    bad_env[1..5].copy_from_slice(&((MAX_PAYLOAD_BYTES as u32) + 1).to_le_bytes());
    let mut buf = Vec::new();
    assert!(read_message(&mut Cursor::new(&bad_env), &mut buf).is_err());

    // LookState & ViewerList round-trip.
    let look = LookState {
        use_contour_lines: false,
        contour_spacing: 3.5,
        water_opacity: 1.25,
        water_color: [0.1, 0.4, 0.9],
        water_reflection_color: [0.9, 0.95, 1.0],
        color_min: -10.0,
        color_max: 25.0,
        lut_rgb: (0..256 * 3).map(|i| (i % 256) as u8).collect(),
    };
    assert_eq!(LookState::decode(&look.encode()).unwrap(), look);
    assert!(LookState::decode(&[0u8; 10]).is_err());

    let viewers = vec![
        ViewerPose { id: 1, pos: [10.0, 20.0, 30.0], dir: [0.0, 0.0, -1.0] },
        ViewerPose { id: 2, pos: [40.0, 50.0, 60.0], dir: [0.5, -0.5, -0.7] },
    ];
    assert_eq!(decode_viewer_list(&encode_viewer_list(&viewers)).unwrap(), viewers);
    assert!(encode_viewer_pose([1.0; 3], [0.0, 0.0, -1.0]).len() == 24);
}

#[test]
fn grid_interpolation_and_ray_intersection_match_surface() {
    let mut snap = GridSnapshot::empty((11, 11), [10.0, 10.0], QuantRange { min: -10.0, max: 30.0 });
    // Sloped plane z(x, y) = 0.1 * x + 0.05 * y (vertex-centered bathymetry starts at (cellSize, cellSize)).
    let (bw, bh) = snap.bathy_size;
    for y in 0..bh {
        for x in 0..bw {
            let wx = (x + 1) as f32 * 10.0;
            let wy = (y + 1) as f32 * 10.0;
            snap.bathymetry[y * bw + x] = 0.1 * wx + 0.05 * wy;
        }
    }
    let z = snap.calc_bathymetry(45.0, 55.0);
    assert!((z - (4.5 + 2.75)).abs() < 1e-4, "got {z}");

    let p0 = [50.0, 50.0, 40.0];
    let p1 = [50.0, 50.0, -10.0];
    let t = snap.intersect_line(p0, p1);
    let hit_z = p0[2] + (p1[2] - p0[2]) * t;
    assert!((hit_z - 7.5).abs() < 1e-3, "expected z=7.5, got {hit_z} (t={t})");

    // Ray above the plane completely misses.
    assert_eq!(snap.intersect_line([50.0, 50.0, 40.0], [50.0, 50.0, 20.0]), 1.0);
}

#[test]
fn codec_round_trips_losslessly_and_compresses_well() {
    let (gw, gh) = (640, 480);
    let range = QuantRange::with_margin(-10.0, 25.0);
    let (bathy, water0, snow0) = synthetic_terrain(gw, gh, 0.0, -2.0);
    let (_, water1, _) = synthetic_terrain(gw, gh, 0.25, -1.9);

    let mut q0 = QuantizedFrame::new((gw, gh), range);
    q0.has_water = true;
    q0.has_snow = false;
    codec::quantize_grid(&bathy, &mut q0.bathymetry, range);
    codec::quantize_grid(&water0, &mut q0.water_level, range);
    codec::quantize_grid(&snow0, &mut q0.snow_height, range);

    let mut scratch = EncoderScratch::default();
    let kf_bytes = codec::encode_keyframe(1, 100, &q0, &mut scratch).unwrap();
    let raw_bytes = q0.raw_bytes_present();
    let kf_ratio = raw_bytes as f64 / kf_bytes.len() as f64;
    eprintln!("640x480 keyframe: {raw_bytes} B -> {} B ({kf_ratio:.2}x)", kf_bytes.len());
    assert!(kf_ratio > 6.0, "expected strong keyframe compression, got {kf_ratio:.2}x");

    let mut dec = QuantizedFrame::new((gw, gh), range);
    let info = codec::decode_keyframe(&kf_bytes, &mut dec).unwrap();
    assert_eq!((info.seq, info.app_time_ms), (1, 100));
    assert_eq!(dec.bathymetry, q0.bathymetry);
    assert_eq!(dec.water_level, q0.water_level);
    assert!(dec.has_water && !dec.has_snow);

    // Identical frame yields Ok(None).
    assert!(codec::encode_delta(2, 150, 1, &q0, &q0, &mut scratch).unwrap().is_none());

    // Only water changed -> bathymetry bit must be 0!
    let mut q1 = q0.clone();
    codec::quantize_grid(&water1, &mut q1.water_level, range);
    let df_bytes = codec::encode_delta(2, 150, 1, &q0, &q1, &mut scratch).unwrap().unwrap();
    let df_ratio = raw_bytes as f64 / df_bytes.len() as f64;
    eprintln!("640x480 water-only delta: {raw_bytes} B -> {} B ({df_ratio:.2}x)", df_bytes.len());
    let dhdr = codec::peek_delta_header(&df_bytes).unwrap();
    assert_eq!(dhdr.changed_mask & GRID_BATHY, 0);
    assert_ne!(dhdr.changed_mask & GRID_WATER, 0);
    assert_eq!(dhdr.changed_mask & GRID_SNOW, 0);
    assert!(df_ratio > 8.0, "expected strong delta compression, got {df_ratio:.2}x");

    codec::decode_delta(&df_bytes, &mut dec).unwrap();
    assert_eq!(dec.bathymetry, q1.bathymetry);
    assert_eq!(dec.water_level, q1.water_level);
}

#[test]
fn server_client_loopback_streams_keyframes_deltas_look_poses_and_range_expansion() {
    let grid_size = (64, 48);
    let cell_size = [1.5f32, 1.5f32];
    let quant = QuantRange::with_margin(-10.0, 20.0);
    let server = RemoteServer::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), grid_size, cell_size, quant, 30.0, true, false).unwrap();
    let addr = server.addr().to_string();

    // HTTP client probing the port must be rejected immediately without crashing the server.
    {
        let mut probe = TcpStream::connect(server.addr()).unwrap();
        probe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        probe.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut resp = [0u8; 32];
        assert!(matches!(probe.read(&mut resp), Ok(0) | Err(_)));
    }

    let look = LookState {
        use_contour_lines: false,
        contour_spacing: 4.0,
        water_opacity: 1.8,
        water_color: [0.05, 0.35, 0.95],
        water_reflection_color: [0.95, 0.98, 1.0],
        color_min: -10.0,
        color_max: 20.0,
        lut_rgb: (0..256 * 3).map(|i| (i % 256) as u8).collect(),
    };
    server.update_look(&look);

    let mut c1 = RemoteClient::start(&addr, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server.has_clients() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(server.has_clients(), "client 1 failed to connect");

    let (mut bathy, water, snow) = synthetic_terrain(grid_size.0, grid_size.1, 0.1, -1.0);
    server.submit_grids(RawGridUpdate {
        app_time_ms: 10,
        bathymetry: bathy.clone(),
        water_level: water.clone(),
        snow_height: snow.clone(),
        has_water: true,
        has_snow: false,
    });

    let wait_snap = |client: &RemoteClient, after: u64| -> (u64, std::sync::Arc<GridSnapshot>) {
        let dl = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(pair) = client.poll_snapshot(after) {
                return pair;
            }
            assert!(Instant::now() < dl, "timed out waiting for snapshot > {after}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    let (v1, s1) = wait_snap(&c1, 0);
    assert_eq!(s1.grid_size, grid_size);
    assert!(s1.has_water && !s1.has_snow);
    let max_err = s1.bathymetry.iter().zip(&bathy).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(max_err <= quant.step() * 1.1, "quant error too high: {max_err}");

    let (_, got_look) = c1.poll_look(0).expect("look state should arrive");
    assert_eq!(got_look, look);

    // Send a delta update (water rises).
    let (_, water2, _) = synthetic_terrain(grid_size.0, grid_size.1, 0.4, 2.5);
    server.submit_grids(RawGridUpdate {
        app_time_ms: 50,
        bathymetry: bathy.clone(),
        water_level: water2.clone(),
        snow_height: snow.clone(),
        has_water: true,
        has_snow: false,
    });
    let (v2, s2) = wait_snap(&c1, v1);
    assert!(c1.stats().deltas >= 1, "expected delta frame, stats={:?}", c1.stats());
    assert!((s2.water_level[0] - water2[0]).abs() < 0.02);

    // Second client joins late -> must receive catch-up keyframe and stay synced.
    let mut c2 = RemoteClient::start(&addr, None).unwrap();
    let dl = Instant::now() + Duration::from_secs(5);
    while server.stats().clients < 2 && Instant::now() < dl {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(server.stats().clients, 2);
    let (_, c2_s1) = wait_snap(&c2, 0);
    assert!(c2.stats().keyframes >= 1);
    assert!((c2_s1.water_level[0] - water2[0]).abs() < 0.02);

    // Bidirectional pose feedback + ViewerList broadcast.
    c1.send_pose([20.0, 30.0, 45.0], [0.0, 0.5, -0.866]);
    c2.send_pose([60.0, 15.0, 50.0], [-0.5, 0.5, -0.7]);
    let dl = Instant::now() + Duration::from_secs(3);
    loop {
        if server.viewer_poses().len() == 2 && c1.viewers().1.len() == 2 {
            break;
        }
        assert!(Instant::now() < dl, "timed out waiting for viewer pose sync");
        std::thread::sleep(Duration::from_millis(15));
    }

    // Dynamic range expansion: spike above initial max=21 forces a keyframe carrying the wider range.
    bathy[100] = 65.0;
    server.submit_grids(RawGridUpdate {
        app_time_ms: 100,
        bathymetry: bathy.clone(),
        water_level: water2,
        snow_height: snow,
        has_water: true,
        has_snow: false,
    });
    let (_, s3) = wait_snap(&c1, v2);
    assert!((s3.bathymetry[100] - 65.0).abs() < 0.05, "expected dynamic range expansion, got {}", s3.bathymetry[100]);
    assert!(s3.quant.max > 65.0);

    drop(c1);
    drop(c2);
    drop(server);
}

#[test]
fn raw_handshake_helper_rejects_bad_version() {
    let mut bad = Vec::new();
    let _ = write_client_hello(&mut bad);
    bad[8..10].copy_from_slice(&99u16.to_le_bytes());
    assert!(read_client_hello(&mut Cursor::new(&bad)).is_err());

    let mut frame = Vec::new();
    write_message(&mut frame, 3, b"hello").unwrap();
    let mut buf = Vec::new();
    assert_eq!(read_message(&mut Cursor::new(&frame), &mut buf).unwrap(), 3);
    assert_eq!(buf, b"hello");
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tc-remote-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// End-to-end OpenGL test: runs `arsandbox-tc --remote` (with water) and `arsandbox-tc --client` on loopback,
/// verifies the 3D viewer renders a non-blank 640x480 terrain+water screenshot, and also checks `waterSpeed = 0`
/// fallback elevation streaming. Only runs with `ARSANDBOX_TC_GL_TESTS=1` under `xvfb-run -a`.
#[test]
fn gl_server_streams_3d_sandbox_to_client_viewer() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        eprintln!("skipped: set ARSANDBOX_TC_GL_TESTS=1 and run under xvfb-run");
        return;
    }
    let dir = temp_dir("gl-loopback");
    let script = dir.join("script.txt");
    std::fs::write(&script, "10 addWater 0.8\n25 addWater -0.8\n").unwrap();
    let mut srv = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
            .env_remove("WAYLAND_DISPLAY")
            .args(["--source", "synthetic:maui", "--window", "640x480", "--fixed-step", "0.0333333", "--remote", "127.0.0.1:0", "--frames", "300", "--settings"])
            .arg(dir.join("sandbox.toml"))
            .arg("--script")
            .arg(&script)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    use std::io::{BufRead, BufReader};
    let mut lines = BufReader::new(srv.0.stdout.take().unwrap()).lines();
    let port: u16 = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| l.strip_prefix("REMOTEPORT ").map(|p| p.parse().unwrap()))
        .expect("server prints REMOTEPORT");

    let shot = dir.join("client-3d.png");
    let out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY")
        .args([
            "--client",
            &format!("127.0.0.1:{port}"),
            "--window",
            "640x480",
            "--frames",
            "5",
            "--screenshot",
            &format!("5:{}", shot.display()),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "client failed: {}", String::from_utf8_lossy(&out.stderr));
    let pic = Picture::read(&shot).expect("client screenshot written");
    assert_eq!((pic.width, pic.height), (640, 480));
    let bright_pixels = pic.rgb.chunks_exact(3).filter(|p| p[0] > 40 || p[1] > 40 || p[2] > 40).count();
    let share = bright_pixels as f64 / (pic.width * pic.height) as f64;
    eprintln!("3D viewer screenshot bright share: {:.2}%", share * 100.0);
    assert!(share > 0.15, "3D viewer screenshot looks blank (bright share {:.2}%)", share * 100.0);
    drop(srv);

    // Verify waterSpeed = 0 fallback terrain-only streaming also works cleanly.
    let dry_settings = dir.join("dry.toml");
    std::fs::write(&dry_settings, "waterSpeed = 0\n").unwrap();
    let mut dry_srv = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
            .env_remove("WAYLAND_DISPLAY")
            .args(["--source", "synthetic:maui", "--window", "320x240", "--fixed-step", "0.0333333", "--remote", "127.0.0.1:0", "--frames", "120", "--settings"])
            .arg(&dry_settings)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut dry_lines = BufReader::new(dry_srv.0.stdout.take().unwrap()).lines();
    let dry_port: u16 = dry_lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| l.strip_prefix("REMOTEPORT ").map(|p| p.parse().unwrap()))
        .expect("dry server prints REMOTEPORT");
    let dry_shot = dir.join("client-dry.png");
    let dry_out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY")
        .args([
            "--client",
            &format!("127.0.0.1:{dry_port}"),
            "--window",
            "320x240",
            "--frames",
            "2",
            "--screenshot",
            &format!("2:{}", dry_shot.display()),
        ])
        .output()
        .unwrap();
    assert!(dry_out.status.success(), "dry client failed: {}", String::from_utf8_lossy(&dry_out.stderr));
    let dry_pic = Picture::read(&dry_shot).expect("dry screenshot written");
    let dry_bright = dry_pic.rgb.chunks_exact(3).filter(|p| p[0] > 40 || p[1] > 40 || p[2] > 40).count();
    assert!(dry_bright as f64 / (dry_pic.width * dry_pic.height) as f64 > 0.15, "dry 3D view looks blank");

    std::fs::remove_dir_all(&dir).ok();
}
