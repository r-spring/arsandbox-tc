// AR Sandbox TC: TCP server streaming 3D sandbox grids, look state, and viewer poses.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on RemoteServer.cpp of the AR Sandbox (Oliver Kreylos,
// GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::codec::{self, EncoderScratch, QuantizedFrame};
use super::{
    decode_viewer_pose, encode_viewer_list, read_client_hello, read_message, write_message, LookState, QuantRange, ServerHello, ViewerPose,
    CMSG_HEARTBEAT, CMSG_REQUEST_KEYFRAME, CMSG_VIEWER_POSE, HELLO_FLAG_HAS_SNOW, HELLO_FLAG_HAS_WATER, MSG_DELTA_FRAME, MSG_HEARTBEAT,
    MSG_KEYFRAME, MSG_LOOK_STATE, MSG_SERVER_NOTICE, MSG_VIEWER_LIST, PROTOCOL_VERSION,
};
use crate::log;
use std::collections::VecDeque;
use std::io::BufWriter;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MAX_CLIENTS: usize = 16;
const MAX_PENDING_DELTAS: usize = 4;
const KEYFRAME_INTERVAL: u32 = 60;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const VIEWER_BROADCAST_INTERVAL: Duration = Duration::from_millis(100);

/// Raw float grids submitted from the sandbox frame loop for encoding.
pub struct RawGridUpdate {
    pub app_time_ms: u64,
    pub bathymetry: Vec<f32>,
    pub water_level: Vec<f32>,
    pub snow_height: Vec<f32>,
    pub has_water: bool,
    pub has_snow: bool,
}

#[derive(Clone)]
struct WirePacket {
    kind: u8,
    bytes: Arc<Vec<u8>>,
}

struct ClientMailbox {
    keyframe: Option<WirePacket>,
    deltas: VecDeque<WirePacket>,
    look: Option<WirePacket>,
    viewers: Option<WirePacket>,
    notice: Option<WirePacket>,
    /// True until the client has been handed a keyframe (or after a slow-client drop / resync request).
    needs_keyframe: bool,
    closed: bool,
}

struct ClientEntry {
    id: u32,
    pose: Mutex<Option<([f32; 3], [f32; 3])>>,
    mailbox: Mutex<ClientMailbox>,
    wake: Condvar,
}

impl ClientEntry {
    fn new(id: u32, initial_look: Option<WirePacket>) -> Arc<Self> {
        Arc::new(ClientEntry {
            id,
            pose: Mutex::new(None),
            mailbox: Mutex::new(ClientMailbox {
                keyframe: None,
                deltas: VecDeque::new(),
                look: initial_look,
                viewers: None,
                notice: None,
                needs_keyframe: true,
                closed: false,
            }),
            wake: Condvar::new(),
        })
    }

    fn close(&self) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.closed = true;
        self.wake.notify_all();
    }

    fn request_keyframe(&self) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.deltas.clear();
        mb.needs_keyframe = true;
        self.wake.notify_all();
    }

    fn push_keyframe(&self, pkt: WirePacket) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.deltas.clear();
        mb.keyframe = Some(pkt);
        mb.needs_keyframe = false;
        self.wake.notify_all();
    }

    /// Queues a delta packet unless the client needs a keyframe or fell behind (which resets it to a keyframe).
    /// Returns `true` if the client now needs a keyframe.
    fn push_delta(&self, pkt: WirePacket) -> bool {
        let mut mb = self.mailbox.lock().unwrap();
        if mb.needs_keyframe || mb.keyframe.is_some() {
            // If an undrained keyframe is still queued from an earlier seq, mark stale so it gets replaced cleanly.
            if mb.keyframe.is_some() {
                mb.needs_keyframe = true;
            }
            return true;
        }
        if mb.deltas.len() >= MAX_PENDING_DELTAS {
            mb.deltas.clear();
            mb.needs_keyframe = true;
            self.wake.notify_all();
            return true;
        }
        mb.deltas.push_back(pkt);
        self.wake.notify_all();
        false
    }

    fn set_look(&self, pkt: WirePacket) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.look = Some(pkt);
        self.wake.notify_all();
    }

    fn set_viewers(&self, pkt: WirePacket) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.viewers = Some(pkt);
        self.wake.notify_all();
    }

    fn set_notice(&self, msg: &str) {
        let mut mb = self.mailbox.lock().unwrap();
        mb.notice = Some(WirePacket { kind: MSG_SERVER_NOTICE, bytes: Arc::new(msg.as_bytes().to_vec()) });
        mb.closed = true;
        self.wake.notify_all();
    }
}

struct EncoderInbox {
    latest: Option<RawGridUpdate>,
    force_keyframe: bool,
    stop: bool,
}

struct ServerShared {
    grid_size: (usize, usize),
    cell_size: [f32; 2],
    target_fps: f32,
    initial_quant: Mutex<QuantRange>,
    initial_flags: AtomicU32,
    clients: Mutex<Vec<Arc<ClientEntry>>>,
    client_count: AtomicU32,
    next_id: AtomicU32,
    latest_look: Mutex<Option<WirePacket>>,
    encoder_inbox: Mutex<EncoderInbox>,
    encoder_wake: Condvar,
    stop: AtomicBool,
    bytes_sent: AtomicU64,
    frames_sent: AtomicU64,
    keyframes_sent: AtomicU64,
}

impl ServerShared {
    fn wake_encoder_for_keyframe(&self) {
        let mut inbox = self.encoder_inbox.lock().unwrap();
        inbox.force_keyframe = true;
        self.encoder_wake.notify_one();
    }

    fn remove_client(&self, id: u32) {
        let mut list = self.clients.lock().unwrap();
        if let Some(pos) = list.iter().position(|c| c.id == id) {
            let entry = list.swap_remove(pos);
            entry.close();
            self.client_count.store(list.len() as u32, Ordering::Release);
        }
    }

    fn viewer_poses(&self) -> Vec<ViewerPose> {
        let list = self.clients.lock().unwrap();
        let mut out = Vec::with_capacity(list.len());
        for c in list.iter() {
            if let Some((pos, dir)) = *c.pose.lock().unwrap() {
                out.push(ViewerPose { id: c.id, pos, dir });
            }
        }
        out
    }
}

/// Statistics snapshot for logs, HUD, or tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServerStats {
    pub clients: u32,
    pub bytes_sent: u64,
    pub frames_sent: u64,
    pub keyframes_sent: u64,
}

/// Multi-client 3D sandbox streaming server.
pub struct RemoteServer {
    addr: SocketAddr,
    target_interval: Duration,
    last_submit: Option<Instant>,
    shared: Arc<ServerShared>,
    accept_thread: Option<JoinHandle<()>>,
    encoder_thread: Option<JoinHandle<()>>,
}

impl RemoteServer {
    pub fn start(
        bind_addr: SocketAddr,
        grid_size: (usize, usize),
        cell_size: [f32; 2],
        initial_quant: QuantRange,
        target_fps: f32,
        has_water: bool,
        has_snow: bool,
    ) -> Result<Self, String> {
        let fps = target_fps.clamp(1.0, 60.0);
        let listener = TcpListener::bind(bind_addr).map_err(|e| format!("Cannot open 3D stream port {bind_addr}: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let flags = u32::from(if has_water { HELLO_FLAG_HAS_WATER } else { 0 } | if has_snow { HELLO_FLAG_HAS_SNOW } else { 0 });
        let shared = Arc::new(ServerShared {
            grid_size,
            cell_size,
            target_fps: fps,
            initial_quant: Mutex::new(initial_quant),
            initial_flags: AtomicU32::new(flags),
            clients: Mutex::new(Vec::new()),
            client_count: AtomicU32::new(0),
            next_id: AtomicU32::new(1),
            latest_look: Mutex::new(None),
            encoder_inbox: Mutex::new(EncoderInbox { latest: None, force_keyframe: false, stop: false }),
            encoder_wake: Condvar::new(),
            stop: AtomicBool::new(false),
            bytes_sent: AtomicU64::new(0),
            frames_sent: AtomicU64::new(0),
            keyframes_sent: AtomicU64::new(0),
        });

        let accept_shared = shared.clone();
        let accept_thread = std::thread::Builder::new()
            .name("remote-3d-accept".into())
            .spawn(move || accept_loop(listener, accept_shared))
            .map_err(|e| e.to_string())?;

        let enc_shared = shared.clone();
        let encoder_thread = std::thread::Builder::new()
            .name("remote-3d-encode".into())
            .spawn(move || encoder_loop(enc_shared))
            .map_err(|e| e.to_string())?;

        Ok(RemoteServer {
            addr,
            target_interval: Duration::from_secs_f64(1.0 / fps as f64),
            last_submit: None,
            shared,
            accept_thread: Some(accept_thread),
            encoder_thread: Some(encoder_thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn has_clients(&self) -> bool {
        self.shared.client_count.load(Ordering::Acquire) > 0
    }

    /// Returns `true` when at least one client is connected and the capture interval has elapsed (or `force` is true).
    pub fn should_capture(&mut self, force: bool) -> bool {
        if !self.has_clients() {
            return false;
        }
        if force {
            self.last_submit = Some(Instant::now());
            return true;
        }
        let now = Instant::now();
        match self.last_submit {
            Some(prev) if now.duration_since(prev) < self.target_interval => false,
            _ => {
                self.last_submit = Some(now);
                true
            }
        }
    }

    /// Submits a raw float grid snapshot (latest-wins: overwrites any unencoded older snapshot).
    pub fn submit_grids(&self, update: RawGridUpdate) {
        if !self.has_clients() {
            return;
        }
        let mut inbox = self.shared.encoder_inbox.lock().unwrap();
        inbox.latest = Some(update);
        self.shared.encoder_wake.notify_one();
    }

    /// Updates and broadcasts the sandbox's visual look state to all connected 3D viewers.
    pub fn update_look(&self, look: &LookState) {
        let pkt = WirePacket { kind: MSG_LOOK_STATE, bytes: Arc::new(look.encode()) };
        *self.shared.latest_look.lock().unwrap() = Some(pkt.clone());
        let list = self.shared.clients.lock().unwrap();
        for c in list.iter() {
            c.set_look(pkt.clone());
        }
    }

    /// Current poses reported by connected 3D viewers in grid coordinates (`x, y, z` cm).
    pub fn viewer_poses(&self) -> Vec<ViewerPose> {
        self.shared.viewer_poses()
    }

    pub fn stats(&self) -> ServerStats {
        ServerStats {
            clients: self.shared.client_count.load(Ordering::Acquire),
            bytes_sent: self.shared.bytes_sent.load(Ordering::Relaxed),
            frames_sent: self.shared.frames_sent.load(Ordering::Relaxed),
            keyframes_sent: self.shared.keyframes_sent.load(Ordering::Relaxed),
        }
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        {
            let mut inbox = self.shared.encoder_inbox.lock().unwrap();
            inbox.stop = true;
            self.shared.encoder_wake.notify_all();
        }
        {
            let list = self.shared.clients.lock().unwrap();
            for c in list.iter() {
                c.set_notice("The sandbox server has shut down.");
            }
        }
        // Wake blocking accept() without polling.
        let wake_ip = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(wake_ip, self.addr.port()), Duration::from_millis(50));
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.encoder_thread.take() {
            let _ = t.join();
        }
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<ServerShared>) {
    for incoming in listener.incoming() {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(stream) = incoming else {
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if shared.client_count.load(Ordering::Acquire) as usize >= MAX_CLIENTS {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let mut s = stream;
            let _ = write_message(&mut s, MSG_SERVER_NOTICE, b"Server has reached maximum viewer capacity.");
            continue;
        }
        let shared_c = shared.clone();
        std::thread::spawn(move || handle_new_client(stream, shared_c));
    }
}

fn handle_new_client(mut stream: TcpStream, shared: Arc<ServerShared>) {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_else(|_| "unknown".into());
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
    if let Err(e) = read_client_hello(&mut stream) {
        log::warn(&format!("Rejected remote 3D connection from {peer}: {e}"));
        return;
    }
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    let quant = *shared.initial_quant.lock().unwrap();
    let hello = ServerHello {
        version: PROTOCOL_VERSION,
        flags: shared.initial_flags.load(Ordering::Acquire) as u16,
        grid_w: shared.grid_size.0 as u32,
        grid_h: shared.grid_size.1 as u32,
        cell_size: shared.cell_size,
        elev_min: quant.min,
        elev_max: quant.max,
        target_fps: shared.target_fps,
        viewer_id: id,
    };
    if let Err(e) = hello.write_to(&mut stream) {
        log::warn(&format!("Failed sending 3D stream hello to {peer}: {e}"));
        return;
    }
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));

    let Ok(read_stream) = stream.try_clone() else {
        return;
    };
    let initial_look = shared.latest_look.lock().unwrap().clone();
    let entry = ClientEntry::new(id, initial_look);
    {
        let mut list = shared.clients.lock().unwrap();
        if list.len() >= MAX_CLIENTS || shared.stop.load(Ordering::Acquire) {
            return;
        }
        list.push(entry.clone());
        shared.client_count.store(list.len() as u32, Ordering::Release);
    }
    shared.wake_encoder_for_keyframe();
    log::info(&format!("Remote 3D viewer #{id} connected from {peer}"));

    let r_shared = shared.clone();
    let r_entry = entry.clone();
    let reader = std::thread::Builder::new()
        .name(format!("remote-3d-r-{id}"))
        .spawn(move || client_read_loop(read_stream, r_entry, r_shared))
        .ok();

    client_write_loop(stream, &entry, &shared);

    shared.remove_client(id);
    if let Some(t) = reader {
        let _ = t.join();
    }
    log::info(&format!("Remote 3D viewer #{id} disconnected ({peer})"));
}

fn client_read_loop(mut stream: TcpStream, entry: Arc<ClientEntry>, shared: Arc<ServerShared>) {
    let mut buf = Vec::new();
    while !shared.stop.load(Ordering::Acquire) {
        let kind = match read_message(&mut stream, &mut buf) {
            Ok(k) => k,
            Err(_) => break,
        };
        match kind {
            CMSG_VIEWER_POSE => {
                if let Ok((pos, dir)) = decode_viewer_pose(&buf) {
                    *entry.pose.lock().unwrap() = Some((pos, dir));
                }
            }
            CMSG_REQUEST_KEYFRAME => {
                entry.request_keyframe();
                shared.wake_encoder_for_keyframe();
            }
            CMSG_HEARTBEAT => {}
            _ => {
                // Unknown future client messages are safely skipped because frames are length-prefixed.
            }
        }
    }
    entry.close();
}

fn client_write_loop(stream: TcpStream, entry: &ClientEntry, shared: &ServerShared) {
    let mut out = BufWriter::with_capacity(64 * 1024, stream);
    let mut last_send = Instant::now();
    loop {
        let mut batch: Vec<WirePacket> = Vec::new();
        let mut send_heartbeat = false;
        let should_exit;
        {
            let mut mb = entry.mailbox.lock().unwrap();
            if mb.look.is_none() && mb.keyframe.is_none() && mb.deltas.is_empty() && mb.viewers.is_none() && mb.notice.is_none() && !mb.closed {
                let wait = HEARTBEAT_INTERVAL.saturating_sub(last_send.elapsed());
                let (guard, timeout) = entry.wake.wait_timeout(mb, wait).unwrap();
                mb = guard;
                if timeout.timed_out()
                    && mb.look.is_none()
                    && mb.keyframe.is_none()
                    && mb.deltas.is_empty()
                    && mb.viewers.is_none()
                    && mb.notice.is_none()
                    && !mb.closed
                {
                    send_heartbeat = true;
                }
            }
            if let Some(p) = mb.look.take() {
                batch.push(p);
            }
            if let Some(p) = mb.keyframe.take() {
                batch.push(p);
            }
            while let Some(p) = mb.deltas.pop_front() {
                batch.push(p);
            }
            if let Some(p) = mb.viewers.take() {
                batch.push(p);
            }
            if let Some(p) = mb.notice.take() {
                batch.push(p);
            }
            should_exit = mb.closed;
        }
        for pkt in batch {
            let wire_len = (super::ENVELOPE_LEN + pkt.bytes.len()) as u64;
            if write_message(&mut out, pkt.kind, &pkt.bytes).is_err() {
                return;
            }
            shared.bytes_sent.fetch_add(wire_len, Ordering::Relaxed);
            if pkt.kind == MSG_KEYFRAME {
                shared.keyframes_sent.fetch_add(1, Ordering::Relaxed);
                shared.frames_sent.fetch_add(1, Ordering::Relaxed);
            } else if pkt.kind == MSG_DELTA_FRAME {
                shared.frames_sent.fetch_add(1, Ordering::Relaxed);
            }
            last_send = Instant::now();
        }
        if send_heartbeat {
            if write_message(&mut out, MSG_HEARTBEAT, &[]).is_err() {
                return;
            }
            last_send = Instant::now();
        }
        if std::io::Write::flush(&mut out).is_err() {
            return;
        }
        if should_exit {
            return;
        }
    }
}

fn finite_minmax(data: &[f32]) -> Option<(f32, f32)> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &v in data {
        if v.is_finite() {
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}

fn encoder_loop(shared: Arc<ServerShared>) {
    let mut scratch = EncoderScratch::default();
    let mut quant = *shared.initial_quant.lock().unwrap();
    let mut cur = QuantizedFrame::new(shared.grid_size, quant);
    let mut prev: Option<QuantizedFrame> = None;
    let mut seq: u64 = 0;
    let mut frames_since_key: u32 = 0;
    let mut last_viewer_broadcast = Instant::now();
    let mut last_viewers_empty = true;

    loop {
        let (update, force_key) = {
            let mut inbox = shared.encoder_inbox.lock().unwrap();
            while inbox.latest.is_none() && !inbox.force_keyframe && !inbox.stop {
                let (guard, timeout) = shared.encoder_wake.wait_timeout(inbox, VIEWER_BROADCAST_INTERVAL).unwrap();
                inbox = guard;
                if timeout.timed_out() {
                    break;
                }
            }
            if inbox.stop {
                break;
            }
            let force = std::mem::take(&mut inbox.force_keyframe);
            (inbox.latest.take(), force)
        };

        // Periodically broadcast connected viewer poses to all viewers so each sees the others in 3D.
        if last_viewer_broadcast.elapsed() >= VIEWER_BROADCAST_INTERVAL && shared.client_count.load(Ordering::Acquire) > 0 {
            let poses = shared.viewer_poses();
            if !poses.is_empty() || !last_viewers_empty {
                let pkt = WirePacket { kind: MSG_VIEWER_LIST, bytes: Arc::new(encode_viewer_list(&poses)) };
                let list = shared.clients.lock().unwrap();
                for c in list.iter() {
                    c.set_viewers(pkt.clone());
                }
                last_viewers_empty = poses.is_empty();
            }
            last_viewer_broadcast = Instant::now();
        }

        let Some(raw) = update else {
            // If a newly connected client requested a keyframe while no fresh frame has arrived yet, re-send `prev`.
            if force_key {
                if let Some(last) = prev.as_ref() {
                    if let Ok(encoded) = codec::encode_keyframe(seq, 0, last, &mut scratch) {
                        let pkt = WirePacket { kind: MSG_KEYFRAME, bytes: Arc::new(encoded) };
                        let list = shared.clients.lock().unwrap();
                        for c in list.iter() {
                            if c.mailbox.lock().unwrap().needs_keyframe {
                                c.push_keyframe(pkt.clone());
                            }
                        }
                    }
                }
            }
            continue;
        };

        // Dynamically expand quantization range if sand, water, or snow exceeds the current range.
        let mut range_changed = false;
        let mut check_range = |slice: &[f32]| {
            if let Some((lo, hi)) = finite_minmax(slice) {
                if quant.expand_to_fit(lo, hi) {
                    range_changed = true;
                }
            }
        };
        check_range(&raw.bathymetry);
        if raw.has_water {
            check_range(&raw.water_level);
        }
        if raw.has_snow {
            check_range(&raw.snow_height);
        }
        if range_changed {
            *shared.initial_quant.lock().unwrap() = quant;
        }
        let flags = u32::from(if raw.has_water { HELLO_FLAG_HAS_WATER } else { 0 } | if raw.has_snow { HELLO_FLAG_HAS_SNOW } else { 0 });
        shared.initial_flags.store(flags, Ordering::Release);

        cur.quant = quant;
        cur.has_water = raw.has_water;
        cur.has_snow = raw.has_snow;
        codec::quantize_grid(&raw.bathymetry, &mut cur.bathymetry, quant);
        if raw.has_water {
            codec::quantize_grid(&raw.water_level, &mut cur.water_level, quant);
        }
        if raw.has_snow {
            codec::quantize_grid(&raw.snow_height, &mut cur.snow_height, quant);
        }

        let topology_changed = prev.as_ref().is_none_or(|p| p.has_water != cur.has_water || p.has_snow != cur.has_snow);
        let clients_snapshot: Vec<Arc<ClientEntry>> = shared.clients.lock().unwrap().clone();
        if clients_snapshot.is_empty() {
            prev = Some(cur.clone());
            continue;
        }
        let mut any_needs_key = force_key || range_changed || topology_changed || frames_since_key >= KEYFRAME_INTERVAL;
        let mut every_client_needs_key = true;
        for c in &clients_snapshot {
            let need = c.mailbox.lock().unwrap().needs_keyframe;
            any_needs_key |= need;
            every_client_needs_key &= need;
        }
        let all_need_key = range_changed || topology_changed || prev.is_none() || frames_since_key >= KEYFRAME_INTERVAL || every_client_needs_key;

        if all_need_key {
            seq += 1;
            match codec::encode_keyframe(seq, raw.app_time_ms, &cur, &mut scratch) {
                Ok(encoded) => {
                    let pkt = WirePacket { kind: MSG_KEYFRAME, bytes: Arc::new(encoded) };
                    for c in &clients_snapshot {
                        c.push_keyframe(pkt.clone());
                    }
                    prev = Some(cur.clone());
                    frames_since_key = 0;
                }
                Err(e) => log::warn(&format!("Failed to encode 3D keyframe: {e}")),
            }
            continue;
        }

        // Some clients are in sync on `prev`: compute a delta relative to `prev` if anything changed.
        let base_seq = seq;
        let prev_ref = prev.as_ref().expect("prev exists");
        let delta_pkt = match codec::encode_delta(base_seq + 1, raw.app_time_ms, base_seq, prev_ref, &cur, &mut scratch) {
            Ok(Some(encoded)) => {
                seq = base_seq + 1;
                frames_since_key += 1;
                Some(WirePacket { kind: MSG_DELTA_FRAME, bytes: Arc::new(encoded) })
            }
            Ok(None) => None,
            Err(e) => {
                log::warn(&format!("Failed to encode 3D delta frame: {e}"));
                None
            }
        };

        let mut late_needs_key = any_needs_key;
        if let Some(ref dp) = delta_pkt {
            for c in &clients_snapshot {
                if !c.mailbox.lock().unwrap().needs_keyframe {
                    late_needs_key |= c.push_delta(dp.clone());
                }
            }
        }

        if late_needs_key {
            match codec::encode_keyframe(seq, raw.app_time_ms, &cur, &mut scratch) {
                Ok(encoded) => {
                    let pkt = WirePacket { kind: MSG_KEYFRAME, bytes: Arc::new(encoded) };
                    for c in &clients_snapshot {
                        if c.mailbox.lock().unwrap().needs_keyframe {
                            c.push_keyframe(pkt.clone());
                        }
                    }
                }
                Err(e) => log::warn(&format!("Failed to encode catch-up 3D keyframe: {e}")),
            }
        }
        if delta_pkt.is_some() {
            prev = Some(cur.clone());
        }
    }
}
