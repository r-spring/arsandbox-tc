// AR Sandbox TC: TCP client receiving 3D sandbox grids, look state, and viewer poses with auto-reconnect.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on RemoteClient.cpp of the AR Sandbox (Oliver Kreylos,
// GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::codec::{self, QuantizedFrame};
use super::{
    decode_viewer_list, encode_viewer_pose, parse_connect_addr, read_message, write_client_hello, write_message, GridSnapshot, LookState,
    QuantRange, ServerHello, ViewerPose, CMSG_REQUEST_KEYFRAME, CMSG_VIEWER_POSE, ENVELOPE_LEN, MSG_DELTA_FRAME, MSG_HEARTBEAT,
    MSG_KEYFRAME, MSG_LOOK_STATE, MSG_SERVER_NOTICE, MSG_VIEWER_LIST,
};
use std::io;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const POSE_INTERVAL: Duration = Duration::from_millis(66); // <= 15 Hz

/// Live telemetry shown in the 3D viewer HUD and logs.
#[derive(Clone, Debug, Default)]
pub struct ClientStats {
    pub connected: bool,
    pub status: String,
    pub viewer_id: u32,
    pub grid_size: (usize, usize),
    pub cell_size: [f32; 2],
    pub elev_range: (f32, f32),
    pub server_fps: f32,
    pub recv_fps: f64,
    pub bytes_per_sec: f64,
    pub last_packet_bytes: usize,
    pub last_raw_bytes: usize,
    pub last_was_keyframe: bool,
    pub keyframes: u64,
    pub deltas: u64,
    pub resyncs: u64,
    pub fatal: Option<String>,
}

struct SharedClientState {
    stats: ClientStats,
    snapshot: Option<Arc<GridSnapshot>>,
    snapshot_version: u64,
    look: LookState,
    look_version: u64,
    viewers: Vec<ViewerPose>,
    writer: Option<Arc<Mutex<TcpStream>>>,
}

/// Non-blocking remote 3D client running on a background thread with automatic reconnection.
pub struct RemoteClient {
    shared: Arc<Mutex<SharedClientState>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last_pose: Option<([f32; 3], [f32; 3])>,
    last_pose_sent: Option<Instant>,
}

impl RemoteClient {
    pub fn start(target_spec: &str, on_update: Option<Arc<dyn Fn() + Send + Sync>>) -> Result<Self, String> {
        let addr = parse_connect_addr(target_spec)?;
        let shared = Arc::new(Mutex::new(SharedClientState {
            stats: ClientStats { status: format!("Connecting to {addr}..."), ..ClientStats::default() },
            snapshot: None,
            snapshot_version: 0,
            look: LookState::default(),
            look_version: 0,
            viewers: Vec::new(),
            writer: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let t_shared = shared.clone();
        let t_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("remote-3d-client".into())
            .spawn(move || client_loop(&addr, t_shared, t_stop, on_update))
            .map_err(|e| e.to_string())?;
        Ok(RemoteClient { shared, stop, thread: Some(thread), last_pose: None, last_pose_sent: None })
    }

    /// Returns a new grid snapshot if a newer frame arrived since `known_version`.
    pub fn poll_snapshot(&self, known_version: u64) -> Option<(u64, Arc<GridSnapshot>)> {
        let st = self.shared.lock().unwrap();
        if st.snapshot_version > known_version {
            st.snapshot.clone().map(|s| (st.snapshot_version, s))
        } else {
            None
        }
    }

    /// Returns a new `LookState` if the server updated it since `known_version`.
    pub fn poll_look(&self, known_version: u64) -> Option<(u64, LookState)> {
        let st = self.shared.lock().unwrap();
        if st.look_version > known_version {
            Some((st.look_version, st.look.clone()))
        } else {
            None
        }
    }

    pub fn viewers(&self) -> (u32, Vec<ViewerPose>) {
        let st = self.shared.lock().unwrap();
        (st.stats.viewer_id, st.viewers.clone())
    }

    pub fn stats(&self) -> ClientStats {
        self.shared.lock().unwrap().stats.clone()
    }

    /// Sends this viewer's camera position and look direction (grid coordinates) to the server, throttled to <= 15 Hz.
    pub fn send_pose(&mut self, pos: [f32; 3], dir: [f32; 3]) {
        if let Some((lp, ld)) = self.last_pose {
            let moved = (0..3).any(|i| (pos[i] - lp[i]).abs() > 0.05 || (dir[i] - ld[i]).abs() > 0.005);
            if !moved {
                return;
            }
        }
        if let Some(last) = self.last_pose_sent {
            if last.elapsed() < POSE_INTERVAL {
                return;
            }
        }
        let writer = self.shared.lock().unwrap().writer.clone();
        if let Some(w) = writer {
            let payload = encode_viewer_pose(pos, dir);
            if let Ok(mut stream) = w.try_lock() {
                let _ = write_message(&mut *stream, CMSG_VIEWER_POSE, &payload);
            }
            self.last_pose = Some((pos, dir));
            self.last_pose_sent = Some(Instant::now());
        }
    }
}

impl Drop for RemoteClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(w) = self.shared.lock().unwrap().writer.take() {
            if let Ok(stream) = w.lock() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn connect_once(addr: &str) -> io::Result<(TcpStream, ServerHello)> {
    let mut addrs = addr.to_socket_addrs()?;
    let sock_addr = addrs.next().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("Could not resolve {addr}.")))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, CONNECT_TIMEOUT)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    write_client_hello(&mut stream)?;
    let hello = ServerHello::read_from(&mut stream)?;
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    Ok((stream, hello))
}

fn sleep_interruptible(dur: Duration, stop: &AtomicBool) {
    let start = Instant::now();
    while start.elapsed() < dur && !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn client_loop(addr: &str, shared: Arc<Mutex<SharedClientState>>, stop: Arc<AtomicBool>, on_update: Option<Arc<dyn Fn() + Send + Sync>>) {
    let mut backoff = Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) {
        {
            let mut st = shared.lock().unwrap();
            st.stats.connected = false;
            st.stats.status = format!("Connecting to {addr}...");
            st.writer = None;
        }
        if let Some(cb) = &on_update {
            cb();
        }
        let (mut stream, hello) = match connect_once(addr) {
            Ok(pair) => pair,
            Err(e) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                {
                    let mut st = shared.lock().unwrap();
                    st.stats.connected = false;
                    st.stats.status = format!("Cannot reach {addr}: {e} (retrying in {}s)", backoff.as_secs());
                }
                if let Some(cb) = &on_update {
                    cb();
                }
                sleep_interruptible(backoff, &stop);
                backoff = (backoff * 2).min(Duration::from_secs(5));
                continue;
            }
        };
        backoff = Duration::from_secs(1);
        let Ok(write_clone) = stream.try_clone() else {
            sleep_interruptible(backoff, &stop);
            continue;
        };
        let writer = Arc::new(Mutex::new(write_clone));
        let grid_size = (hello.grid_w as usize, hello.grid_h as usize);
        let initial_quant = QuantRange { min: hello.elev_min, max: hello.elev_max };
        {
            let mut st = shared.lock().unwrap();
            st.writer = Some(writer.clone());
            st.stats.connected = true;
            st.stats.status = format!("Connected to {addr} ({}x{})", grid_size.0, grid_size.1);
            st.stats.viewer_id = hello.viewer_id;
            st.stats.grid_size = grid_size;
            st.stats.cell_size = hello.cell_size;
            st.stats.elev_range = (hello.elev_min, hello.elev_max);
            st.stats.server_fps = hello.target_fps;
        }
        if let Some(cb) = &on_update {
            cb();
        }

        let mut qframe = QuantizedFrame::new(grid_size, initial_quant);
        let mut have_keyframe = false;
        let mut cur_seq: u64 = 0;
        let mut buf = Vec::new();
        let mut rate_window_start = Instant::now();
        let mut rate_bytes: usize = 0;
        let mut rate_frames: u32 = 0;

        while !stop.load(Ordering::Acquire) {
            let kind = match read_message(&mut stream, &mut buf) {
                Ok(k) => k,
                Err(e) => {
                    if !stop.load(Ordering::Acquire) {
                        let mut st = shared.lock().unwrap();
                        st.stats.connected = false;
                        st.stats.status = format!("Disconnected from {addr}: {e}");
                        st.writer = None;
                    }
                    break;
                }
            };
            let wire_bytes = ENVELOPE_LEN + buf.len();
            match kind {
                MSG_HEARTBEAT => {}
                MSG_KEYFRAME => match codec::decode_keyframe(&buf, &mut qframe) {
                    Ok(info) => {
                        have_keyframe = true;
                        cur_seq = info.seq;
                        let snap = unquantize_snapshot(info.seq, info.app_time_ms, hello.cell_size, &qframe);
                        rate_bytes += wire_bytes;
                        rate_frames += 1;
                        let mut st = shared.lock().unwrap();
                        st.snapshot = Some(Arc::new(snap));
                        st.snapshot_version += 1;
                        st.stats.elev_range = (qframe.quant.min, qframe.quant.max);
                        st.stats.last_packet_bytes = wire_bytes;
                        st.stats.last_raw_bytes = qframe.raw_bytes_present();
                        st.stats.last_was_keyframe = true;
                        st.stats.keyframes += 1;
                        update_rates(&mut st.stats, &mut rate_window_start, &mut rate_bytes, &mut rate_frames);
                        drop(st);
                        if let Some(cb) = &on_update {
                            cb();
                        }
                    }
                    Err(e) => {
                        request_resync(&writer, &shared);
                        let mut st = shared.lock().unwrap();
                        st.stats.status = format!("Keyframe decode error ({e}); resyncing...");
                    }
                },
                MSG_DELTA_FRAME => {
                    if !have_keyframe {
                        request_resync(&writer, &shared);
                        continue;
                    }
                    match codec::peek_delta_header(&buf) {
                        Ok(hdr) if hdr.base_seq == cur_seq => match codec::decode_delta(&buf, &mut qframe) {
                            Ok(info) => {
                                cur_seq = info.seq;
                                let snap = unquantize_snapshot(info.seq, info.app_time_ms, hello.cell_size, &qframe);
                                rate_bytes += wire_bytes;
                                rate_frames += 1;
                                let mut st = shared.lock().unwrap();
                                st.snapshot = Some(Arc::new(snap));
                                st.snapshot_version += 1;
                                st.stats.last_packet_bytes = wire_bytes;
                                st.stats.last_raw_bytes = qframe.raw_bytes_present();
                                st.stats.last_was_keyframe = false;
                                st.stats.deltas += 1;
                                update_rates(&mut st.stats, &mut rate_window_start, &mut rate_bytes, &mut rate_frames);
                                drop(st);
                                if let Some(cb) = &on_update {
                                    cb();
                                }
                            }
                            Err(_) => {
                                have_keyframe = false;
                                request_resync(&writer, &shared);
                            }
                        },
                        _ => {
                            have_keyframe = false;
                            request_resync(&writer, &shared);
                        }
                    }
                }
                MSG_LOOK_STATE => {
                    if let Ok(look) = LookState::decode(&buf) {
                        let mut st = shared.lock().unwrap();
                        st.look = look;
                        st.look_version += 1;
                        drop(st);
                        if let Some(cb) = &on_update {
                            cb();
                        }
                    }
                }
                MSG_VIEWER_LIST => {
                    if let Ok(viewers) = decode_viewer_list(&buf) {
                        shared.lock().unwrap().viewers = viewers;
                        if let Some(cb) = &on_update {
                            cb();
                        }
                    }
                }
                MSG_SERVER_NOTICE => {
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    shared.lock().unwrap().stats.status = text;
                    if let Some(cb) = &on_update {
                        cb();
                    }
                }
                _ => {
                    // Forward-compatible: unknown message IDs are cleanly skipped.
                }
            }
        }
        shared.lock().unwrap().writer = None;
        if !stop.load(Ordering::Acquire) {
            sleep_interruptible(backoff, &stop);
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }
}

fn request_resync(writer: &Arc<Mutex<TcpStream>>, shared: &Arc<Mutex<SharedClientState>>) {
    if let Ok(mut w) = writer.lock() {
        let _ = write_message(&mut *w, CMSG_REQUEST_KEYFRAME, &[]);
    }
    shared.lock().unwrap().stats.resyncs += 1;
}

fn update_rates(stats: &mut ClientStats, window_start: &mut Instant, bytes: &mut usize, frames: &mut u32) {
    let dt = window_start.elapsed().as_secs_f64();
    if dt >= 0.5 {
        let bps = *bytes as f64 / dt;
        let fps = *frames as f64 / dt;
        stats.bytes_per_sec = if stats.bytes_per_sec == 0.0 { bps } else { stats.bytes_per_sec * 0.6 + bps * 0.4 };
        stats.recv_fps = if stats.recv_fps == 0.0 { fps } else { stats.recv_fps * 0.6 + fps * 0.4 };
        *bytes = 0;
        *frames = 0;
        *window_start = Instant::now();
    }
}

fn unquantize_snapshot(seq: u64, app_time_ms: u64, cell_size: [f32; 2], qf: &QuantizedFrame) -> GridSnapshot {
    let mut bathymetry = vec![0.0f32; qf.bathymetry.len()];
    let mut water_level = vec![0.0f32; qf.water_level.len()];
    let mut snow_height = vec![0.0f32; qf.snow_height.len()];
    codec::unquantize_grid(&qf.bathymetry, &mut bathymetry, qf.quant);
    if qf.has_water {
        codec::unquantize_grid(&qf.water_level, &mut water_level, qf.quant);
    } else {
        water_level.fill(qf.quant.min);
    }
    if qf.has_snow {
        codec::unquantize_grid(&qf.snow_height, &mut snow_height, qf.quant);
    }
    GridSnapshot {
        seq,
        app_time_ms,
        grid_size: qf.grid_size,
        bathy_size: qf.bathy_size,
        cell_size,
        quant: qf.quant,
        has_water: qf.has_water,
        has_snow: qf.has_snow,
        bathymetry,
        water_level,
        snow_height,
    }
}
