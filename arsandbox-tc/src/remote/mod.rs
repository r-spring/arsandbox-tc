// AR Sandbox TC: 3D remote streaming protocol (server and client).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on RemoteServer.cpp, RemoteClient.cpp and SandboxClient.cpp
// of the AR Sandbox (SARndbox) by Oliver Kreylos, UC Davis (GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! Streams the live 3D simulation grids (bathymetry, water surface, snow height) plus look state and connected
//! viewer poses over TCP so another computer running `arsandbox-tc --client <host[:port]>` can render and
//! explore the sandbox interactively in full 3D.
//!
//! Improvements over the original SARndbox `-remote` / `SARndboxClient` protocol:
//! - Explicit little-endian, versioned, length-framed binary protocol (distinct magic bytes reject HTTP/wrong peers).
//! - Adaptive serpentine Paeth + ZigZag byte-plane deflate keyframes and changed-row delta frames (no hardcoded
//!   dataset Huffman codebook); unchanged grids (e.g. static sand or zero snow) cost 0 bytes.
//! - Dynamic elevation quantization range carried on keyframes, with `base_seq` validation and `RequestKeyframe`
//!   recovery for resync or late/slow clients.
//! - Live `LookState` sync (color map LUT, contour lines, water color/reflection/opacity).
//! - Per-client non-blocking writer threads with stale-delta coalescing into a fresh keyframe, plus shared
//!   single-pass encoding across all connected viewers.

pub mod client;
pub mod codec;
pub mod readback;
pub mod server;
pub mod viewer;

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Default TCP port, matching original SARndbox `-remote`.
pub const DEFAULT_PORT: u16 = 26000;
/// Protocol version.
pub const PROTOCOL_VERSION: u16 = 1;
/// Server hello magic (8 bytes) — distinct from 2D PNG live-view magic.
pub const SERVER_MAGIC: &[u8; 8] = b"ARSTC3DS";
/// Client hello magic (8 bytes).
pub const CLIENT_MAGIC: &[u8; 8] = b"ARSTC3DC";

/// Hard safety caps to prevent a malformed or hostile peer from triggering huge allocations.
pub const MAX_GRID_DIM: usize = 4096;
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_VIEWERS: usize = 64;
pub const MAX_NOTICE_BYTES: usize = 1024;

/// Grid presence / change bit flags.
pub const GRID_BATHY: u8 = 1 << 0;
pub const GRID_WATER: u8 = 1 << 1;
pub const GRID_SNOW: u8 = 1 << 2;

/// Server capability / initial stream flags carried in `ServerHello`.
pub const HELLO_FLAG_HAS_WATER: u16 = 1 << 0;
pub const HELLO_FLAG_HAS_SNOW: u16 = 1 << 1;

/// Server -> client message IDs.
pub const MSG_HEARTBEAT: u8 = 0;
pub const MSG_KEYFRAME: u8 = 1;
pub const MSG_DELTA_FRAME: u8 = 2;
pub const MSG_LOOK_STATE: u8 = 3;
pub const MSG_VIEWER_LIST: u8 = 4;
pub const MSG_SERVER_NOTICE: u8 = 5;

/// Client -> server message IDs.
pub const CMSG_VIEWER_POSE: u8 = 0;
pub const CMSG_REQUEST_KEYFRAME: u8 = 1;
pub const CMSG_HEARTBEAT: u8 = 2;

/// Size of the fixed frame envelope: `[kind: u8][payload_len: u32 LE]`.
pub const ENVELOPE_LEN: usize = 5;

/// Server hello wire payload length.
/// `magic(8) + version(2) + flags(2) + grid_w(4) + grid_h(4) + cell_x(4) + cell_y(4) + elev_min(4) + elev_max(4) + target_fps(4) + viewer_id(4)`
pub const SERVER_HELLO_LEN: usize = 44;
/// Client hello wire payload length.
/// `magic(8) + version(2) + flags(2) + reserved(4)`
pub const CLIENT_HELLO_LEN: usize = 16;

/// Size of serialized `LookState` payload:
/// `contours(1) + spacing(4) + water_opacity(4) + water_color(12) + refl_color(12) + color_min(4) + color_max(4) + lut(768)`.
pub const LOOK_STATE_LEN: usize = 1 + 4 + 4 + 12 + 12 + 4 + 4 + 256 * 3;

/// Initial metadata sent by the server on connection accept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerHello {
    pub version: u16,
    pub flags: u16,
    pub grid_w: u32,
    pub grid_h: u32,
    pub cell_size: [f32; 2],
    pub elev_min: f32,
    pub elev_max: f32,
    pub target_fps: f32,
    pub viewer_id: u32,
}

impl ServerHello {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        let mut buf = [0u8; SERVER_HELLO_LEN];
        buf[0..8].copy_from_slice(SERVER_MAGIC);
        buf[8..10].copy_from_slice(&self.version.to_le_bytes());
        buf[10..12].copy_from_slice(&self.flags.to_le_bytes());
        buf[12..16].copy_from_slice(&self.grid_w.to_le_bytes());
        buf[16..20].copy_from_slice(&self.grid_h.to_le_bytes());
        buf[20..24].copy_from_slice(&self.cell_size[0].to_le_bytes());
        buf[24..28].copy_from_slice(&self.cell_size[1].to_le_bytes());
        buf[28..32].copy_from_slice(&self.elev_min.to_le_bytes());
        buf[32..36].copy_from_slice(&self.elev_max.to_le_bytes());
        buf[36..40].copy_from_slice(&self.target_fps.to_le_bytes());
        buf[40..44].copy_from_slice(&self.viewer_id.to_le_bytes());
        w.write_all(&buf)
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let mut buf = [0u8; SERVER_HELLO_LEN];
        r.read_exact(&mut buf)?;
        if &buf[0..8] != SERVER_MAGIC {
            if &buf[0..8] == b"ARSTCSTR" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "This server is streaming 2D PNG video, not 3D sandbox grids.",
                ));
            }
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Server did not send a valid AR Sandbox TC 3D stream header."));
        }
        let version = u16::from_le_bytes([buf[8], buf[9]]);
        if version != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported 3D stream protocol version {version} (expected {PROTOCOL_VERSION})."),
            ));
        }
        let flags = u16::from_le_bytes([buf[10], buf[11]]);
        let grid_w = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
        let grid_h = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
        let cell_x = f32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
        let cell_y = f32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
        let elev_min = f32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]);
        let elev_max = f32::from_le_bytes([buf[32], buf[33], buf[34], buf[35]]);
        let target_fps = f32::from_le_bytes([buf[36], buf[37], buf[38], buf[39]]);
        let viewer_id = u32::from_le_bytes([buf[40], buf[41], buf[42], buf[43]]);
        validate_grid_params(grid_w as usize, grid_h as usize, [cell_x, cell_y], elev_min, elev_max)?;
        Ok(ServerHello {
            version,
            flags,
            grid_w,
            grid_h,
            cell_size: [cell_x, cell_y],
            elev_min,
            elev_max,
            target_fps: if target_fps.is_finite() && target_fps > 0.0 { target_fps } else { 20.0 },
            viewer_id,
        })
    }
}

pub fn validate_grid_params(w: usize, h: usize, cell: [f32; 2], elev_min: f32, elev_max: f32) -> io::Result<()> {
    if !(2..=MAX_GRID_DIM).contains(&w) || !(2..=MAX_GRID_DIM).contains(&h) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Invalid stream grid size {w}x{h}.")));
    }
    if !cell[0].is_finite() || !cell[1].is_finite() || cell[0] <= 0.0 || cell[1] <= 0.0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Invalid stream cell size {cell:?}.")));
    }
    if !elev_min.is_finite() || !elev_max.is_finite() || elev_max <= elev_min {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Invalid elevation range [{elev_min}, {elev_max}].")));
    }
    Ok(())
}

/// Validates and writes the client handshake.
pub fn write_client_hello<W: Write>(w: &mut W) -> io::Result<()> {
    let mut buf = [0u8; CLIENT_HELLO_LEN];
    buf[0..8].copy_from_slice(CLIENT_MAGIC);
    buf[8..10].copy_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    w.write_all(&buf)
}

/// Reads and verifies the client handshake; immediately rejects HTTP requests or wrong magic.
pub fn read_client_hello<R: Read>(r: &mut R) -> io::Result<()> {
    let mut buf = [0u8; CLIENT_HELLO_LEN];
    r.read_exact(&mut buf)?;
    if &buf[0..8] != CLIENT_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Client did not send a valid AR Sandbox TC 3D client header."));
    }
    let version = u16::from_le_bytes([buf[8], buf[9]]);
    if version != PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported 3D client protocol version {version} (expected {PROTOCOL_VERSION})."),
        ));
    }
    Ok(())
}

/// Writes a framed message `[kind: u8][len: u32 LE][payload]`.
pub fn write_message<W: Write>(w: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Stream message exceeds maximum allowed payload size."));
    }
    let mut hdr = [0u8; ENVELOPE_LEN];
    hdr[0] = kind;
    hdr[1..5].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    w.write_all(&hdr)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    Ok(())
}

/// Reads a framed message into `buf`, enforcing `MAX_PAYLOAD_BYTES`.
pub fn read_message<R: Read>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<u8> {
    let mut hdr = [0u8; ENVELOPE_LEN];
    r.read_exact(&mut hdr)?;
    let kind = hdr[0];
    let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
    if len > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Stream message payload too large ({len} bytes > {MAX_PAYLOAD_BYTES})."),
        ));
    }
    buf.resize(len, 0);
    if len > 0 {
        r.read_exact(buf)?;
    }
    Ok(kind)
}

/// Quantization bounds for mapping float elevations to `u16` (`0..=65535`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuantRange {
    pub min: f32,
    pub max: f32,
}

impl QuantRange {
    /// Creates a range with a 5% safety margin on both ends, matching Kreylos's `RemoteServer.cpp`.
    pub fn with_margin(min: f32, max: f32) -> Self {
        let (lo, hi) = if max > min { (min, max) } else { (min - 1.0, min + 1.0) };
        let safety = (hi - lo) * 0.05;
        QuantRange { min: lo - safety, max: hi + safety }
    }

    pub fn step(self) -> f32 {
        (self.max - self.min) / 65535.0
    }

    /// Expands this range if any finite value falls outside `[min, max]`, returning `true` if changed.
    pub fn expand_to_fit(&mut self, data_min: f32, data_max: f32) -> bool {
        if !data_min.is_finite() || !data_max.is_finite() {
            return false;
        }
        let mut changed = false;
        let span = (self.max - self.min).max(1.0);
        if data_min < self.min {
            self.min = data_min - span * 0.1;
            changed = true;
        }
        if data_max > self.max {
            self.max = data_max + span * 0.1;
            changed = true;
        }
        changed
    }
}

/// Live visual look parameters synced from the sandbox to remote 3D viewers.
#[derive(Clone, Debug, PartialEq)]
pub struct LookState {
    pub use_contour_lines: bool,
    pub contour_spacing: f32,
    pub water_opacity: f32,
    pub water_color: [f32; 3],
    pub water_reflection_color: [f32; 3],
    pub color_min: f32,
    pub color_max: f32,
    /// 256-entry RGB8 lookup table mirroring the server's active `ColorMap`.
    pub lut_rgb: Vec<u8>,
}

impl Default for LookState {
    fn default() -> Self {
        let mut lut_rgb = vec![0u8; 256 * 3];
        for i in 0..256 {
            let t = i as f32 / 255.0;
            // Sensible bathymetric fallback gradient if no server look arrived yet.
            let (r, g, b) = if t < 0.3 {
                (0.05, 0.25 + t, 0.55 + t)
            } else if t < 0.55 {
                let u = (t - 0.3) / 0.25;
                (0.2 + 0.4 * u, 0.55 + 0.2 * u, 0.25 * (1.0 - u) + 0.15)
            } else {
                let u = (t - 0.55) / 0.45;
                (0.6 + 0.3 * u, 0.65 - 0.15 * u, 0.18 + 0.62 * u * u)
            };
            lut_rgb[i * 3] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            lut_rgb[i * 3 + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            lut_rgb[i * 3 + 2] = (b.clamp(0.0, 1.0) * 255.0) as u8;
        }
        LookState {
            use_contour_lines: true,
            contour_spacing: 2.0,
            water_opacity: 2.0,
            water_color: [0.0, 0.0, 1.0],
            water_reflection_color: [1.0, 1.0, 1.0],
            color_min: -10.0,
            color_max: 25.0,
            lut_rgb,
        }
    }
}

impl LookState {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(LOOK_STATE_LEN);
        out.push(u8::from(self.use_contour_lines));
        out.extend_from_slice(&self.contour_spacing.to_le_bytes());
        out.extend_from_slice(&self.water_opacity.to_le_bytes());
        for c in self.water_color {
            out.extend_from_slice(&c.to_le_bytes());
        }
        for c in self.water_reflection_color {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&self.color_min.to_le_bytes());
        out.extend_from_slice(&self.color_max.to_le_bytes());
        if self.lut_rgb.len() == 256 * 3 {
            out.extend_from_slice(&self.lut_rgb);
        } else {
            let mut lut = vec![0u8; 256 * 3];
            let n = self.lut_rgb.len().min(lut.len());
            lut[..n].copy_from_slice(&self.lut_rgb[..n]);
            out.extend_from_slice(&lut);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != LOOK_STATE_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Bad LookState length {}.", bytes.len())));
        }
        let f = |off: usize| f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        let use_contour_lines = bytes[0] != 0;
        let contour_spacing = f(1);
        let water_opacity = f(5);
        let water_color = [f(9), f(13), f(17)];
        let water_reflection_color = [f(21), f(25), f(29)];
        let color_min = f(33);
        let color_max = f(37);
        if !contour_spacing.is_finite() || contour_spacing <= 0.0 || !water_opacity.is_finite() || water_opacity < 0.0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid LookState numeric fields."));
        }
        if !color_min.is_finite() || !color_max.is_finite() || color_max <= color_min {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid LookState color range."));
        }
        let lut_rgb = bytes[41..LOOK_STATE_LEN].to_vec();
        Ok(LookState { use_contour_lines, contour_spacing, water_opacity, water_color, water_reflection_color, color_min, color_max, lut_rgb })
    }
}

/// Reported camera pose of a connected 3D viewer in grid coordinates (`x, y` in cm, `z` elevation in cm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewerPose {
    pub id: u32,
    pub pos: [f32; 3],
    pub dir: [f32; 3],
}

pub fn encode_viewer_pose(pos: [f32; 3], dir: [f32; 3]) -> [u8; 24] {
    let mut b = [0u8; 24];
    for i in 0..3 {
        b[i * 4..i * 4 + 4].copy_from_slice(&pos[i].to_le_bytes());
        b[12 + i * 4..16 + i * 4].copy_from_slice(&dir[i].to_le_bytes());
    }
    b
}

pub fn decode_viewer_pose(bytes: &[u8]) -> io::Result<([f32; 3], [f32; 3])> {
    if bytes.len() != 24 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Bad ViewerPose length {}.", bytes.len())));
    }
    let f = |off: usize| f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
    let pos = [f(0), f(4), f(8)];
    let dir = [f(12), f(16), f(20)];
    if !pos.iter().chain(&dir).all(|v| v.is_finite()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Non-finite ViewerPose coordinates."));
    }
    Ok((pos, dir))
}

pub fn encode_viewer_list(viewers: &[ViewerPose]) -> Vec<u8> {
    let n = viewers.len().min(MAX_VIEWERS);
    let mut out = Vec::with_capacity(2 + n * 28);
    out.extend_from_slice(&(n as u16).to_le_bytes());
    for v in &viewers[..n] {
        out.extend_from_slice(&v.id.to_le_bytes());
        out.extend_from_slice(&encode_viewer_pose(v.pos, v.dir));
    }
    out
}

pub fn decode_viewer_list(bytes: &[u8]) -> io::Result<Vec<ViewerPose>> {
    if bytes.len() < 2 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated ViewerList."));
    }
    let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    if count > MAX_VIEWERS || bytes.len() != 2 + count * 28 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid ViewerList payload."));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = 2 + i * 28;
        let id = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        let (pos, dir) = decode_viewer_pose(&bytes[off + 4..off + 28])?;
        out.push(ViewerPose { id, pos, dir });
    }
    Ok(out)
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
        .map_err(|e| format!("Remote listen address {s} is not a port or ip:port ({e})."))
}

/// Returns true when `arg` looks like an optional `--remote` value (port or socket address).
pub fn is_listen_arg(arg: &str) -> bool {
    !arg.starts_with('-') && (arg.parse::<u16>().is_ok() || arg.parse::<SocketAddr>().is_ok())
}

/// Normalizes a client target (`host`, `host:port`, `ip`, `[ipv6]`, `[ipv6]:port`), defaulting to `DEFAULT_PORT`.
pub fn parse_connect_addr(spec: &str) -> Result<String, String> {
    let s = spec.trim();
    if s.is_empty() {
        return Err("Give a host or host:port to connect to (for example: sandbox1 or 192.168.1.10:26000).".into());
    }
    if let Some(rest) = s.strip_prefix('[') {
        let Some((host, after)) = rest.split_once(']') else {
            return Err(format!("Bad remote address {s}."));
        };
        if host.is_empty() {
            return Err(format!("Bad remote address {s}."));
        }
        if after.is_empty() {
            return Ok(format!("[{host}]:{DEFAULT_PORT}"));
        }
        let port_str = after.strip_prefix(':').ok_or_else(|| format!("Bad remote address {s}."))?;
        let port: u16 = port_str.parse().map_err(|_| format!("Bad port in remote address {s}."))?;
        if port == 0 {
            return Err(format!("Port must be 1 to 65535 in {s}."));
        }
        return Ok(format!("[{host}]:{port}"));
    }
    if let Some((host, port_str)) = s.rsplit_once(':') {
        if !host.contains(':') {
            if host.is_empty() {
                return Err(format!("Bad remote address {s}."));
            }
            let port: u16 = port_str.parse().map_err(|_| format!("Bad port in remote address {s}."))?;
            if port == 0 {
                return Err(format!("Port must be 1 to 65535 in {s}."));
            }
            return Ok(format!("{host}:{port}"));
        }
        // Unbracketed IPv6 literal.
        return Ok(format!("[{s}]:{DEFAULT_PORT}"));
    }
    Ok(format!("{s}:{DEFAULT_PORT}"))
}

/// Grid-space bilinear interpolation and analytic ray-bathymetry intersection, ported from `RemoteClient.cpp`
/// and `SandboxClient.cpp` (`intersectLine`).
pub struct GridSnapshot {
    pub seq: u64,
    pub app_time_ms: u64,
    pub grid_size: (usize, usize),
    pub bathy_size: (usize, usize),
    pub cell_size: [f32; 2],
    pub quant: QuantRange,
    pub has_water: bool,
    pub has_snow: bool,
    /// Vertex-centered `(grid_w - 1) * (grid_h - 1)` elevations in cm.
    pub bathymetry: Vec<f32>,
    /// Cell-centered `grid_w * grid_h` water surface elevations in cm.
    pub water_level: Vec<f32>,
    /// Cell-centered `grid_w * grid_h` snow thicknesses in cm.
    pub snow_height: Vec<f32>,
}

impl GridSnapshot {
    pub fn empty(grid_size: (usize, usize), cell_size: [f32; 2], quant: QuantRange) -> Self {
        let bathy_size = (grid_size.0 - 1, grid_size.1 - 1);
        GridSnapshot {
            seq: 0,
            app_time_ms: 0,
            grid_size,
            bathy_size,
            cell_size,
            quant,
            has_water: false,
            has_snow: false,
            bathymetry: vec![quant.min; bathy_size.0 * bathy_size.1],
            water_level: vec![quant.min; grid_size.0 * grid_size.1],
            snow_height: vec![0.0; grid_size.0 * grid_size.1],
        }
    }

    /// Valid extents of the vertex-centered bathymetry grid: `[cellSize, bathySize * cellSize]`.
    pub fn bathymetry_domain(&self) -> ([f32; 2], [f32; 2]) {
        (
            [self.cell_size[0], self.cell_size[1]],
            [self.bathy_size.0 as f32 * self.cell_size[0], self.bathy_size.1 as f32 * self.cell_size[1]],
        )
    }

    /// Full physical extents of the cell-centered box: `[0, gridSize * cellSize]`.
    pub fn grid_extent(&self) -> [f32; 2] {
        [self.grid_size.0 as f32 * self.cell_size[0], self.grid_size.1 as f32 * self.cell_size[1]]
    }

    /// Bilinearly interpolates a grid given the coordinate offset of sample `(0, 0)` (1.0 for vertex-centered
    /// bathymetry, 0.5 for cell-centered water/snow).
    fn sample_grid(data: &[f32], (w, h): (usize, usize), cell: [f32; 2], origin: f32, x: f32, y: f32) -> f32 {
        if w < 2 || h < 2 || data.len() != w * h {
            return data.first().copied().unwrap_or(0.0);
        }
        let max_gx = (w - 2) as f32;
        let max_gy = (h - 2) as f32;
        let fx = x / cell[0] - origin;
        let gx = fx.floor().clamp(0.0, max_gx) as usize;
        let dx = (fx - gx as f32).clamp(0.0, 1.0);
        let fy = y / cell[1] - origin;
        let gy = fy.floor().clamp(0.0, max_gy) as usize;
        let dy = (fy - gy as f32).clamp(0.0, 1.0);
        let row0 = gy * w + gx;
        let row1 = row0 + w;
        let b0 = data[row0] * (1.0 - dx) + data[row0 + 1] * dx;
        let b1 = data[row1] * (1.0 - dx) + data[row1 + 1] * dx;
        b0 * (1.0 - dy) + b1 * dy
    }

    pub fn calc_bathymetry(&self, x: f32, y: f32) -> f32 {
        Self::sample_grid(&self.bathymetry, self.bathy_size, self.cell_size, 1.0, x, y)
    }

    pub fn calc_water_level(&self, x: f32, y: f32) -> f32 {
        Self::sample_grid(&self.water_level, self.grid_size, self.cell_size, 0.5, x, y)
    }

    pub fn calc_snow_height(&self, x: f32, y: f32) -> f32 {
        Self::sample_grid(&self.snow_height, self.grid_size, self.cell_size, 0.5, x, y)
    }

    /// Analytic ray/segment intersection against the bilinear bathymetry surface (`SandboxClient::intersectLine`).
    /// Returns parameter `t` in `[0, 1]` along `p0 -> p1`, or `1.0` if there is no intersection.
    pub fn intersect_line(&self, p0: [f64; 3], p1: [f64; 3]) -> f64 {
        let (bw, bh) = self.bathy_size;
        if bw < 2 || bh < 2 || self.bathymetry.len() != bw * bh {
            return 1.0;
        }
        let cx = self.cell_size[0] as f64;
        let cy = self.cell_size[1] as f64;
        let gp0 = [p0[0] / cx - 1.0, p0[1] / cy - 1.0, p0[2]];
        let gp1 = [p1[0] / cx - 1.0, p1[1] / cy - 1.0, p1[2]];
        let gd = [gp1[0] - gp0[0], gp1[1] - gp0[1], gp1[2] - gp0[2]];

        let mut l0 = 0.0f64;
        let mut l1 = 1.0f64;
        for i in 0..2 {
            let max_b = ([bw, bh][i] - 1) as f64;
            if gp0[i] < 0.0 {
                if gp1[i] > 0.0 {
                    l0 = l0.max(-gp0[i] / gd[i]);
                } else {
                    return 1.0;
                }
            } else if gp1[i] < 0.0 {
                if gp0[i] > 0.0 {
                    l1 = l1.min(-gp0[i] / gd[i]);
                } else {
                    return 1.0;
                }
            }
            if gp0[i] > max_b {
                if gp1[i] < max_b {
                    l0 = l0.max((max_b - gp0[i]) / gd[i]);
                } else {
                    return 1.0;
                }
            } else if gp1[i] > max_b {
                if gp0[i] < max_b {
                    l1 = l1.min((max_b - gp0[i]) / gd[i]);
                } else {
                    return 1.0;
                }
            }
        }
        if l0 >= l1 {
            return 1.0;
        }

        let start = [gp0[0] + gd[0] * l0, gp0[1] + gd[1] * l0];
        let mut cp = [
            (start[0].floor() as isize).clamp(0, (bw - 2) as isize) as usize,
            (start[1].floor() as isize).clamp(0, (bh - 2) as isize) as usize,
        ];
        let mut cl0 = l0;
        let max_steps = bw + bh + 4;
        for _ in 0..max_steps {
            if cl0 >= l1 {
                break;
            }
            let mut cl1 = l1;
            let mut exit: Option<usize> = None;
            for i in 0..2 {
                let el = if gp0[i] < gp1[i] {
                    ((cp[i] + 1) as f64 - gp0[i]) / gd[i]
                } else if gp0[i] > gp1[i] {
                    (cp[i] as f64 - gp0[i]) / gd[i]
                } else {
                    cl1
                };
                if cl1 > el {
                    cl1 = el;
                    exit = Some(i);
                }
            }

            let idx = cp[1] * bw + cp[0];
            let c0 = self.bathymetry[idx] as f64;
            let c1 = self.bathymetry[idx + 1] as f64;
            let c2 = self.bathymetry[idx + bw] as f64;
            let c3 = self.bathymetry[idx + bw + 1] as f64;
            let (cx0, cx1) = (cp[0] as f64, (cp[0] + 1) as f64);
            let (cy0, cy1) = (cp[1] as f64, (cp[1] + 1) as f64);
            let fxy = c0 - c1 + c3 - c2;
            let fx = (c1 - c0) * cy1 - (c3 - c2) * cy0;
            let fy = (c2 - c0) * cx1 - (c3 - c1) * cx0;
            let f = (c0 * cx1 - c1 * cx0) * cy1 - (c2 * cx1 - c3 * cx0) * cy0;
            let a = fxy * gd[0] * gd[1];
            let bc0 = fxy * gp0[1] + fx;
            let bc1 = fxy * gp0[0] + fy;
            let b = bc0 * gd[0] + bc1 * gd[1] - gd[2];
            let c = bc0 * gp0[0] + bc1 * gp0[1] - gp0[2] - fxy * gp0[0] * gp0[1] + f;

            let mut il = cl1;
            if a.abs() > 1e-18 {
                let det = b * b - 4.0 * a * c;
                if det >= 0.0 {
                    let s = det.sqrt();
                    let (t1, t2) = if b >= 0.0 {
                        ((-b - s) / (2.0 * a), (2.0 * c) / (-b - s))
                    } else {
                        ((2.0 * c) / (-b + s), (-b + s) / (2.0 * a))
                    };
                    let (lo, hi) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };
                    il = if lo >= cl0 { lo } else { hi };
                }
            } else if b.abs() > 1e-18 {
                il = -c / b;
            }
            if il >= cl0 && il < cl1 {
                return il;
            }
            match exit {
                Some(axis) => {
                    let max_idx = [bw, bh][axis] - 2;
                    if gd[axis] < 0.0 {
                        if cp[axis] == 0 {
                            break;
                        }
                        cp[axis] -= 1;
                    } else {
                        if cp[axis] >= max_idx {
                            break;
                        }
                        cp[axis] += 1;
                    }
                }
                None => break,
            }
            cl0 = cl1;
        }
        1.0
    }
}
