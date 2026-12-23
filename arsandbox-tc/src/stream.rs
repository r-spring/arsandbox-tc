// AR Sandbox TC: live-view streaming server and client protocol over TCP.
// Copyright (C) 2026 the AR Sandbox TC authors. Concept mirrors RemoteServer / SARndboxClient of the AR Sandbox
// (Oliver Kreylos, GPL 2 or later); streams the live rendered RGB frames (including worlds, contours, water and
// GPU animation layers) as fast PNG packets so viewers see exactly what is projected on the sand.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

pub mod viewer;

use crate::log;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Default TCP port, matching original SARndbox `-remote`.
pub const DEFAULT_PORT: u16 = 26000;
/// Protocol hello sent by the server on accept (8-byte magic + u16 version + u16 flags).
const SERVER_MAGIC: &[u8; 8] = b"ARSTCSTR";
/// Protocol hello sent by the viewer after verifying the server hello.
const CLIENT_MAGIC: &[u8; 8] = b"ARSTCVWR";
const PROTOCOL_VERSION: u16 = 1;
const HELLO_LEN: usize = 12;
/// Fixed packet header: kind (1) + seq (8) + app_time_ms (8) + width (4) + height (4) + payload_len (4).
const FRAME_HEADER_LEN: usize = 29;
const KIND_HEARTBEAT: u8 = 0;
const KIND_PNG_FRAME: u8 = 1;
/// Hard limits to bound memory and prevent a malformed peer from allocating uncontrollably.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DIMENSION: usize = 4096;
const MAX_CLIENTS: usize = 4;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

/// An encoded frame ready to broadcast to connected viewers.
#[derive(Clone, Debug)]
pub struct EncodedFrame {
    pub seq: u64,
    pub app_time_ms: u64,
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

/// A decoded RGB frame (8-bit RGB, top row first).
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedFrame {
    pub seq: u64,
    pub app_time_ms: u64,
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// An incoming packet from a streaming server.
#[derive(Clone, Debug)]
pub enum Packet {
    Heartbeat,
    Frame(EncodedFrame),
}

/// Parses a listen specification: bare port (`"26000"` -> `0.0.0.0:26000`) or full `SocketAddr`.
pub fn parse_listen_addr(spec: &str) -> Result<SocketAddr, String> {
    let s = spec.trim();
    if s.is_empty() {
        return Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_PORT));
    }
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port));
    }
    s.parse::<SocketAddr>()
        .map_err(|e| format!("Stream listen address {s} is not a port or ip:port ({e})."))
}

/// Returns true when `arg` looks like an optional `--stream` listen value (port or socket address).
pub fn is_listen_arg(arg: &str) -> bool {
    !arg.starts_with('-') && (arg.parse::<u16>().is_ok() || arg.parse::<SocketAddr>().is_ok())
}

/// Normalizes a viewer target (`host`, `host:port`, `ip`, `[ipv6]`, `[ipv6]:port`), defaulting to `DEFAULT_PORT`.
pub fn parse_connect_addr(spec: &str) -> Result<String, String> {
    let s = spec.trim();
    if s.is_empty() {
        return Err("Give a host or host:port to view (for example: sandbox1 or 100.116.44.46:26000).".into());
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            if host.is_empty() {
                return Err(format!("Bad stream address {s}."));
            }
            if after.is_empty() {
                return Ok(format!("[{host}]:{DEFAULT_PORT}"));
            }
            let port_str = after.strip_prefix(':').ok_or_else(|| format!("Bad stream address {s}."))?;
            let port: u16 = port_str.parse().map_err(|_| format!("Bad port in stream address {s}."))?;
            if port == 0 {
                return Err(format!("Port must be 1 to 65535 in {s}."));
            }
            return Ok(format!("[{host}]:{port}"));
        }
        return Err(format!("Bad stream address {s}."));
    }
    if let Some((host, port_str)) = s.rsplit_once(':') {
        if !host.contains(':') {
            if host.is_empty() {
                return Err(format!("Bad stream address {s}."));
            }
            let port: u16 = port_str.parse().map_err(|_| format!("Bad port in stream address {s}."))?;
            if port == 0 {
                return Err(format!("Port must be 1 to 65535 in {s}."));
            }
            return Ok(format!("{host}:{port}"));
        }
        // Bare IPv6 address without brackets.
        let ip: IpAddr = s.parse().map_err(|_| format!("Bad stream address {s}."))?;
        return Ok(SocketAddr::new(ip, DEFAULT_PORT).to_string());
    }
    Ok(format!("{s}:{DEFAULT_PORT}"))
}

/// Box-filter downsamples an RGB8 image when wider than `max_width`, preserving aspect ratio.
pub fn downsample_rgb(width: usize, height: usize, rgb: &[u8], max_width: usize) -> (usize, usize, Vec<u8>) {
    if width == 0 || height == 0 || max_width == 0 || width <= max_width {
        return (width, height, rgb.to_vec());
    }
    let dst_w = max_width;
    let dst_h = ((height as u64 * max_width as u64 + (width as u64 / 2)) / width as u64).max(1) as usize;
    let mut out = vec![0u8; dst_w * dst_h * 3];
    for dy in 0..dst_h {
        let sy0 = dy * height / dst_h;
        let sy1 = ((dy + 1) * height / dst_h).max(sy0 + 1).min(height);
        for dx in 0..dst_w {
            let sx0 = dx * width / dst_w;
            let sx1 = ((dx + 1) * width / dst_w).max(sx0 + 1).min(width);
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for sy in sy0..sy1 {
                let row = sy * width * 3;
                for sx in sx0..sx1 {
                    let i = row + sx * 3;
                    sum[0] += rgb[i] as u32;
                    sum[1] += rgb[i + 1] as u32;
                    sum[2] += rgb[i + 2] as u32;
                    count += 1;
                }
            }
            let d = (dy * dst_w + dx) * 3;
            let half = count / 2;
            out[d] = ((sum[0] + half) / count) as u8;
            out[d + 1] = ((sum[1] + half) / count) as u8;
            out[d + 2] = ((sum[2] + half) / count) as u8;
        }
    }
    (dst_w, dst_h, out)
}

/// Fast-encodes an 8-bit RGB image (top row first) as PNG bytes.
pub fn encode_png_rgb(width: usize, height: usize, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity((width * height).max(4096));
    {
        let mut enc = png::Encoder::new(&mut bytes, width as u32, height as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.set_filter(png::Filter::Sub);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(rgb).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

/// Decodes a PNG frame (RGB8 or RGBA8) into tightly packed RGB8 bytes, top row first.
pub fn decode_png_rgb(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let mut dec = png::Decoder::new(io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().map_err(|e| format!("bad PNG stream frame: {e}"))?;
    let info = r.info();
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(format!("stream frame size {w}x{h} is out of bounds"));
    }
    let out_len = r.output_buffer_size().ok_or("stream frame is too large")?;
    let max_buf = MAX_DIMENSION.checked_mul(MAX_DIMENSION).and_then(|p| p.checked_mul(4)).unwrap();
    if out_len > max_buf {
        return Err("stream frame buffer exceeds limit".into());
    }
    let mut buf = vec![0u8; out_len];
    let frame_info = r.next_frame(&mut buf).map_err(|e| format!("bad PNG stream frame: {e}"))?;
    let pixels = (frame_info.width as usize).checked_mul(frame_info.height as usize).ok_or("frame size overflow")?;
    let rgb_len = pixels.checked_mul(3).ok_or("frame size overflow")?;
    let rgb = match frame_info.color_type {
        png::ColorType::Rgb => {
            if buf.len() < rgb_len {
                return Err("PNG frame is truncated".into());
            }
            buf.truncate(rgb_len);
            buf
        }
        png::ColorType::Rgba => {
            let rgba_len = pixels.checked_mul(4).ok_or("frame size overflow")?;
            if buf.len() < rgba_len {
                return Err("PNG frame is truncated".into());
            }
            for i in 0..pixels {
                let s = i * 4;
                let d = i * 3;
                buf[d] = buf[s];
                buf[d + 1] = buf[s + 1];
                buf[d + 2] = buf[s + 2];
            }
            buf.truncate(rgb_len);
            buf
        }
        other => return Err(format!("unsupported stream frame colour type {other:?}")),
    };
    Ok((frame_info.width as usize, frame_info.height as usize, rgb))
}

fn encode_hello(magic: &[u8; 8]) -> [u8; HELLO_LEN] {
    let mut buf = [0u8; HELLO_LEN];
    buf[..8].copy_from_slice(magic);
    buf[8..10].copy_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    buf[10..12].copy_from_slice(&0u16.to_le_bytes());
    buf
}

fn verify_hello(buf: &[u8; HELLO_LEN], expected_magic: &[u8; 8], who: &str) -> Result<(), String> {
    if &buf[..8] != expected_magic {
        return Err(format!("unexpected hello from {who}"));
    }
    let ver = u16::from_le_bytes([buf[8], buf[9]]);
    if ver != PROTOCOL_VERSION {
        return Err(format!("incompatible stream protocol version {ver} from {who} (expected {PROTOCOL_VERSION})"));
    }
    Ok(())
}

fn write_packet(w: &mut impl Write, kind: u8, seq: u64, app_time_ms: u64, width: u32, height: u32, payload: &[u8]) -> io::Result<()> {
    let mut hdr = [0u8; FRAME_HEADER_LEN];
    hdr[0] = kind;
    hdr[1..9].copy_from_slice(&seq.to_le_bytes());
    hdr[9..17].copy_from_slice(&app_time_ms.to_le_bytes());
    hdr[17..21].copy_from_slice(&width.to_le_bytes());
    hdr[21..25].copy_from_slice(&height.to_le_bytes());
    hdr[25..29].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    w.write_all(&hdr)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    Ok(())
}

fn read_packet(r: &mut impl Read) -> Result<Packet, String> {
    let mut hdr = [0u8; FRAME_HEADER_LEN];
    r.read_exact(&mut hdr).map_err(|e| format!("stream closed: {e}"))?;
    let kind = hdr[0];
    let seq = u64::from_le_bytes(hdr[1..9].try_into().unwrap());
    let app_time_ms = u64::from_le_bytes(hdr[9..17].try_into().unwrap());
    let width = u32::from_le_bytes(hdr[17..21].try_into().unwrap());
    let height = u32::from_le_bytes(hdr[21..25].try_into().unwrap());
    let payload_len = u32::from_le_bytes(hdr[25..29].try_into().unwrap()) as usize;
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err(format!("stream payload too large ({payload_len} bytes)"));
    }
    match kind {
        KIND_HEARTBEAT if payload_len == 0 => Ok(Packet::Heartbeat),
        KIND_PNG_FRAME => {
            if width == 0 || height == 0 || width as usize > MAX_DIMENSION || height as usize > MAX_DIMENSION {
                return Err(format!("stream frame size {width}x{height} is out of bounds"));
            }
            let mut png = vec![0u8; payload_len];
            r.read_exact(&mut png).map_err(|e| format!("stream closed mid-frame: {e}"))?;
            Ok(Packet::Frame(EncodedFrame { seq, app_time_ms, width, height, png }))
        }
        _ => Err(format!("unknown stream packet kind {kind} (len {payload_len})")),
    }
}

/// Connects to a streaming server and validates the handshake.
pub fn connect(addr_spec: &str, timeout: Duration) -> Result<(String, TcpStream), String> {
    let addr_str = parse_connect_addr(addr_spec)?;
    let addrs: Vec<SocketAddr> = addr_str
        .to_socket_addrs()
        .map_err(|e| format!("Cannot resolve {addr_str}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("Cannot resolve {addr_str}."));
    }
    let mut last_err = None;
    let mut stream = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream.ok_or_else(|| format!("Cannot connect to {addr_str}: {}", last_err.unwrap()))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
    let mut srv_hello = [0u8; HELLO_LEN];
    stream.read_exact(&mut srv_hello).map_err(|e| format!("Stream handshake failed from {addr_str}: {e}"))?;
    verify_hello(&srv_hello, SERVER_MAGIC, &addr_str)?;
    stream.write_all(&encode_hello(CLIENT_MAGIC)).map_err(|e| format!("Stream handshake write failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    Ok((addr_str, stream))
}

/// Reads and returns the next packet from a connected stream.
pub fn next_packet(stream: &mut TcpStream) -> Result<Packet, String> {
    read_packet(stream)
}

/// Raw RGB frame queued from the main GL thread to the background encoder thread.
struct RawFrameRgb {
    seq: u64,
    app_time_ms: u64,
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

/// Per-client latest-frame mailbox so slow viewers drop stale frames instead of stalling others.
struct ClientSlot {
    latest: Mutex<Option<Arc<EncodedFrame>>>,
    cond: Condvar,
    alive: AtomicBool,
    socket: TcpStream,
}

impl ClientSlot {
    fn push(&self, frame: Arc<EncodedFrame>) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
        self.cond.notify_one();
    }

    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        let _ = self.socket.shutdown(Shutdown::Both);
        self.cond.notify_one();
    }
}

/// TCP live-view streaming server embedded in the sandbox.
pub struct StreamServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    client_count: Arc<AtomicUsize>,
    pending: Arc<(Mutex<Option<RawFrameRgb>>, Condvar)>,
    encoder_busy: Arc<AtomicBool>,
    min_interval: Duration,
    last_capture: Option<Instant>,
    clients: Arc<Mutex<Vec<Arc<ClientSlot>>>>,
    listener_thread: Option<JoinHandle<()>>,
    encoder_thread: Option<JoinHandle<()>>,
}

impl StreamServer {
    /// Starts listening on `listen_addr` (port `0` picks any free port).
    pub fn start(listen_addr: SocketAddr, fps: u32, max_width: usize) -> Result<StreamServer, String> {
        let listener = TcpListener::bind(listen_addr)
            .map_err(|e| format!("Cannot open live-view stream on {listen_addr}: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let fps = fps.clamp(1, 30);
        let max_width = max_width.clamp(160, MAX_DIMENSION);
        let min_interval = Duration::from_secs_f64(1.0 / fps as f64);

        let stop = Arc::new(AtomicBool::new(false));
        let client_count = Arc::new(AtomicUsize::new(0));
        let pending = Arc::new((Mutex::new(None::<RawFrameRgb>), Condvar::new()));
        let encoder_busy = Arc::new(AtomicBool::new(false));
        let clients: Arc<Mutex<Vec<Arc<ClientSlot>>>> = Arc::new(Mutex::new(Vec::new()));
        let last_encoded: Arc<Mutex<Option<Arc<EncodedFrame>>>> = Arc::new(Mutex::new(None));

        let encoder_thread = {
            let stop = stop.clone();
            let pending = pending.clone();
            let encoder_busy = encoder_busy.clone();
            let clients = clients.clone();
            let last_encoded = last_encoded.clone();
            std::thread::spawn(move || {
                let (lock, cond) = &*pending;
                loop {
                    let raw = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.is_none() && !stop.load(Ordering::Acquire) {
                            guard = cond.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        guard.take()
                    };
                    let Some(raw) = raw else { continue };
                    encoder_busy.store(true, Ordering::Release);
                    let (w, h, rgb) = downsample_rgb(raw.width, raw.height, &raw.rgb, max_width);
                    let encoded = encode_png_rgb(w, h, &rgb);
                    encoder_busy.store(false, Ordering::Release);
                    match encoded {
                        Ok(png) if png.len() <= MAX_PAYLOAD_BYTES => {
                            let frame = Arc::new(EncodedFrame {
                                seq: raw.seq,
                                app_time_ms: raw.app_time_ms,
                                width: w as u32,
                                height: h as u32,
                                png,
                            });
                            *last_encoded.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame.clone());
                            let list = clients.lock().unwrap_or_else(|e| e.into_inner());
                            for c in list.iter() {
                                c.push(frame.clone());
                            }
                        }
                        Ok(png) => log::warn(&format!("Stream frame dropped: encoded PNG too large ({} bytes)", png.len())),
                        Err(e) => log::warn(&format!("Stream PNG encode failed: {e}")),
                    }
                }
            })
        };

        let listener_thread = {
            let stop = stop.clone();
            let client_count = client_count.clone();
            let clients = clients.clone();
            let last_encoded = last_encoded.clone();
            std::thread::spawn(move || {
                for incoming in listener.incoming() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    };
                    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_else(|_| "unknown".into());
                    if client_count.load(Ordering::Acquire) >= MAX_CLIENTS {
                        log::warn(&format!("Stream client {peer} refused: already at max {MAX_CLIENTS} viewers"));
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    let stop_c = stop.clone();
                    let client_count_c = client_count.clone();
                    let clients_c = clients.clone();
                    let last_encoded_c = last_encoded.clone();
                    std::thread::spawn(move || {
                        if let Err(e) = serve_client(stream, &peer, stop_c, client_count_c, clients_c, last_encoded_c) {
                            log::info(&format!("Stream viewer {peer} disconnected: {e}"));
                        }
                    });
                }
            })
        };

        Ok(StreamServer {
            addr,
            stop,
            client_count,
            pending,
            encoder_busy,
            min_interval,
            last_capture: None,
            clients,
            listener_thread: Some(listener_thread),
            encoder_thread: Some(encoder_thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// True when at least one viewer is connected and it is time to capture another frame.
    pub fn wants_frame(&self) -> bool {
        if self.client_count.load(Ordering::Acquire) == 0 || self.encoder_busy.load(Ordering::Acquire) {
            return false;
        }
        self.last_capture.is_none_or(|t| t.elapsed() >= self.min_interval)
    }

    /// Queues a rendered RGB frame (top row first) for background downsampling, PNG encoding and broadcast.
    pub fn submit(&mut self, seq: u64, app_time_ms: u64, width: usize, height: usize, rgb: Vec<u8>) {
        self.last_capture = Some(Instant::now());
        let (lock, cond) = &*self.pending;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(RawFrameRgb { seq, app_time_ms, width, height, rgb });
        cond.notify_one();
    }
}

fn serve_client(
    mut stream: TcpStream,
    peer: &str,
    stop: Arc<AtomicBool>,
    client_count: Arc<AtomicUsize>,
    clients: Arc<Mutex<Vec<Arc<ClientSlot>>>>,
    last_encoded: Arc<Mutex<Option<Arc<EncodedFrame>>>>,
) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    stream.write_all(&encode_hello(SERVER_MAGIC)).map_err(|e| format!("handshake write: {e}"))?;
    let mut cli_hello = [0u8; HELLO_LEN];
    stream.read_exact(&mut cli_hello).map_err(|e| format!("handshake read: {e}"))?;
    verify_hello(&cli_hello, CLIENT_MAGIC, peer)?;

    let sock_dup = stream.try_clone().map_err(|e| format!("socket clone: {e}"))?;
    let initial = last_encoded.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let slot = Arc::new(ClientSlot {
        latest: Mutex::new(initial),
        cond: Condvar::new(),
        alive: AtomicBool::new(true),
        socket: sock_dup,
    });
    // Re-check MAX_CLIENTS under the list lock so simultaneous handshakes cannot exceed the cap.
    {
        let mut list = clients.lock().unwrap_or_else(|e| e.into_inner());
        if list.len() >= MAX_CLIENTS {
            return Err("max viewers reached".into());
        }
        list.push(slot.clone());
        client_count.store(list.len(), Ordering::Release);
    }
    log::info(&format!("Stream viewer connected: {peer}"));

    let result = (|| -> Result<(), String> {
        while !stop.load(Ordering::Acquire) && slot.alive.load(Ordering::Acquire) {
            let next = {
                let mut guard = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_none() && !stop.load(Ordering::Acquire) && slot.alive.load(Ordering::Acquire) {
                    let (g, _) = slot.cond.wait_timeout(guard, HEARTBEAT_INTERVAL).unwrap_or_else(|e| e.into_inner());
                    guard = g;
                }
                guard.take()
            };
            if stop.load(Ordering::Acquire) || !slot.alive.load(Ordering::Acquire) {
                break;
            }
            match next {
                Some(f) => write_packet(&mut stream, KIND_PNG_FRAME, f.seq, f.app_time_ms, f.width, f.height, &f.png)
                    .map_err(|e| format!("send frame: {e}"))?,
                None => write_packet(&mut stream, KIND_HEARTBEAT, 0, 0, 0, 0, &[])
                    .map_err(|e| format!("send heartbeat: {e}"))?,
            }
        }
        Ok(())
    })();

    slot.alive.store(false, Ordering::Release);
    {
        let mut list = clients.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|c| !Arc::ptr_eq(c, &slot));
        client_count.store(list.len(), Ordering::Release);
    }
    result
}

impl Drop for StreamServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.pending.1.notify_all();
        {
            let list = self.clients.lock().unwrap_or_else(|e| e.into_inner());
            for c in list.iter() {
                c.close();
            }
        }
        // Wake listener.incoming() cleanly using the same loopback dial pattern as control.rs.
        let wake_ip = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            other => other,
        };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(wake_ip, self.addr.port()), Duration::from_millis(50));
        if let Some(t) = self.listener_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.encoder_thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listen_and_connect_addresses() {
        assert_eq!(parse_listen_addr("").unwrap(), "0.0.0.0:26000".parse().unwrap());
        assert_eq!(parse_listen_addr("26001").unwrap(), "0.0.0.0:26001".parse().unwrap());
        assert_eq!(parse_listen_addr("127.0.0.1:27000").unwrap(), "127.0.0.1:27000".parse().unwrap());
        assert!(parse_listen_addr("not-an-addr").is_err());
        assert!(is_listen_arg("26000") && is_listen_arg("0.0.0.0:26000") && !is_listen_arg("--window") && !is_listen_arg("foo"));

        assert_eq!(parse_connect_addr("sandbox1").unwrap(), "sandbox1:26000");
        assert_eq!(parse_connect_addr("100.116.44.46").unwrap(), "100.116.44.46:26000");
        assert_eq!(parse_connect_addr("sandbox1:26005").unwrap(), "sandbox1:26005");
        assert_eq!(parse_connect_addr("[::1]").unwrap(), "[::1]:26000");
        assert_eq!(parse_connect_addr("[::1]:26005").unwrap(), "[::1]:26005");
        assert!(parse_connect_addr("").is_err());
        assert!(parse_connect_addr("sandbox1:0").is_err());
        assert!(parse_connect_addr("sandbox1:abc").is_err());
    }

    #[test]
    fn downsamples_and_roundtrips_png() {
        // 4x2 image: left half pure red, right half pure blue.
        let mut rgb = Vec::with_capacity(4 * 2 * 3);
        for _ in 0..2 {
            rgb.extend_from_slice(&[255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255]);
        }
        let (w, h, small) = downsample_rgb(4, 2, &rgb, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(small, vec![255, 0, 0, 0, 0, 255]);
        let png = encode_png_rgb(w, h, &small).unwrap();
        assert_eq!(decode_png_rgb(&png).unwrap(), (2, 1, small));
        assert_eq!(downsample_rgb(4, 2, &rgb, 8), (4, 2, rgb));
    }

    #[test]
    fn server_streams_frames_to_client() {
        let mut server = StreamServer::start("127.0.0.1:0".parse().unwrap(), 30, 640).unwrap();
        let addr = server.local_addr().to_string();
        let (_, mut client) = connect(&addr, Duration::from_secs(2)).unwrap();
        // Wait briefly for server handshake registration.
        let start = Instant::now();
        while !server.wants_frame() && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(server.wants_frame());
        let rgb = vec![10, 20, 30, 200, 150, 100, 50, 60, 70, 255, 0, 128];
        server.submit(7, 1234, 2, 2, rgb.clone());
        match next_packet(&mut client).unwrap() {
            Packet::Frame(f) => {
                assert_eq!((f.seq, f.app_time_ms, f.width, f.height), (7, 1234, 2, 2));
                assert_eq!(decode_png_rgb(&f.png).unwrap(), (2, 2, rgb));
            }
            Packet::Heartbeat => panic!("expected frame"),
        }
    }
}
