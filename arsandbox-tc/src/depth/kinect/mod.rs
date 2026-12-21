// AR Sandbox TC: Kinect v1 depth source, calibration and diagnosis.
// Copyright (C) 2026 the AR Sandbox TC authors. Ported in part from Kreylos's Kinect package
// (Kinect/Camera.cpp, Kinect/FrameSource.cpp and KinectUtil.cpp, kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! Live depth frames and camera diagnosis for the Kinect v1.

pub mod assemble;
pub mod calib;
pub mod intrinsics;
pub mod unpack;
mod usb;

use super::{DepthSource, Intrinsics, LensDistortion, PixelCorrection, RawFrame, INVALID_DEPTH};
use crate::log;
use assemble::Push;
use calib::depth_projection;
use intrinsics::{find_file, parse_depth_correction, read_intrinsics, search_dirs, write_intrinsics};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use unpack::{decode_depth_frame, DEPTH_H, DEPTH_W};
use usb::{CameraInfo, Context, OpenError, KINECT_WINDOWS, VENDOR};

#[cfg(any(windows, test))]
const WINUSB_HINT: &str = "The Kinect camera is not set to the WinUSB driver. In Device Manager: Update driver, Browse my computer, Let me pick, Universal Serial Bus devices, WinUsb Device.";
const STEP: Duration = Duration::from_millis(100);
/// A camera that sends no picture this long while its transfers still complete is stuck: it is opened again.
const STALL: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum KinectError {
    NotFound,
    CannotOpen(String),
    Other(String),
}

impl fmt::Display for KinectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str(
                "No Kinect found. Connect the Kinect to a USB port and to its power supply, then try again.",
            ),
            #[cfg(windows)]
            Self::CannotOpen(_) => f.write_str(WINUSB_HINT),
            #[cfg(not(windows))]
            Self::CannotOpen(detail) => write!(
                f,
                "The Kinect was found but cannot be opened: {detail}. Check that your user may access USB devices, as the package's udev rule allows, and that no other program is using the Kinect.",
            ),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for KinectError {}

pub struct KinectSource {
    index: usize,
    smooth_depth: bool,
    camera: CameraInfo,
    serial: String,
    intrinsics: Intrinsics,
    correction: Option<Vec<PixelCorrection>>,
    context: Option<Context>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl KinectSource {
    pub fn open(index: usize, smooth_depth: bool) -> Result<KinectSource, KinectError> {
        Self::open_with_info(index, smooth_depth, &mut None)
    }

    fn open_with_info(index: usize, smooth_depth: bool, info: &mut Option<CameraInfo>)
        -> Result<KinectSource, KinectError>
    {
        let mut context = Context::new()
            .map_err(|err| KinectError::Other(format!("Could not initialize libusb ({err}).")))?;
        let camera = context.open_camera(index)
            .map_err(|err| match err {
                OpenError::List(err) => KinectError::Other(format!("Could not list USB devices ({err}).")),
                OpenError::Open(err, camera) => {
                    *info = Some(camera);
                    KinectError::CannotOpen(err)
                }
            })?
            .ok_or(KinectError::NotFound)?;
        *info = Some(camera);
        let serial = context.serial()
            .map_err(|err| KinectError::Other(format!("Could not read the Kinect's serial number ({err}).")))?;
        if serial.is_empty() {
            log::warn("The Kinect has no serial number for its intrinsics or depth correction files.");
        }
        let dirs = search_dirs();
        let intrinsics = load_intrinsics(&mut context, &serial, &dirs)?;
        let correction = load_correction(&serial, &dirs);
        Ok(KinectSource {
            index,
            smooth_depth,
            camera,
            serial,
            intrinsics,
            correction,
            context: Some(context),
            stop: Arc::new(AtomicBool::new(false)),
            dropped: Arc::new(AtomicU64::new(0)),
            worker: None,
        })
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

fn load_intrinsics(context: &mut Context, serial: &str, dirs: &[PathBuf]) -> Result<Intrinsics, KinectError> {
    let filename = (!serial.is_empty()).then(|| format!("IntrinsicParameters-{serial}.dat"));
    let saved = filename.as_deref().and_then(|name| find_file(name, dirs)).and_then(|path| {
        match read_intrinsics(&path) {
            Ok(projection) => Some(projection),
            Err(err) => {
                log::warn(&format!("Could not read Kinect intrinsics from {} ({err}).", path.display()));
                None
            }
        }
    });
    let depth_projection = match saved {
        Some(projection) => projection,
        None => {
            let calibration = context.calibration().map_err(|err| {
                KinectError::Other(format!("Could not read the Kinect's factory calibration ({}).", err.trim_end_matches('.')))
            })?;
            let projection = depth_projection(&calibration);
            // Kept in a file and used from it on every start: a reply that gives no numbers must not be.
            if !projection.iter().flatten().all(|v| v.is_finite()) {
                return Err(KinectError::Other("The Kinect's factory calibration cannot be used: it gives no depth projection.".into()));
            }
            if let Some(filename) = filename {
                let path = crate::platform::settings_dir().join(filename);
                if let Err(err) = write_intrinsics(&path, &projection) {
                    log::warn(&format!("Could not save Kinect intrinsics to {} ({err}).", path.display()));
                }
            }
            projection
        }
    };
    Ok(Intrinsics { depth_projection, depth_lens_distortion: LensDistortion::default() })
}

fn load_correction(serial: &str, dirs: &[PathBuf]) -> Option<Vec<PixelCorrection>> {
    if serial.is_empty() {
        return None;
    }
    let path = find_file(&format!("DepthCorrection-{serial}.dat"), dirs)?;
    match fs::read(&path).and_then(|bytes| parse_depth_correction(&bytes)) {
        Ok(correction) if !correction.is_valid() => None,
        Ok(correction) => Some(correction.per_pixel(DEPTH_W, DEPTH_H)),
        Err(err) => {
            log::warn(&format!("Could not read Kinect depth correction from {} ({err}).", path.display()));
            None
        }
    }
}

impl DepthSource for KinectSource {
    fn size(&self) -> (usize, usize) {
        (DEPTH_W, DEPTH_H)
    }

    fn intrinsics(&self) -> Intrinsics {
        self.intrinsics.clone()
    }

    fn pixel_correction(&self) -> Option<Vec<PixelCorrection>> {
        self.correction.clone()
    }

    fn describe(&self) -> String {
        let model = if self.camera.pid == KINECT_WINDOWS {
            "Kinect for Windows model 1517"
        } else if self.camera.bcd > 0x010b {
            "Kinect for Xbox 360 model 1473"
        } else {
            "Kinect for Xbox 360 model 1414"
        };
        let serial = if self.serial.is_empty() { "(none)" } else { &self.serial };
        format!("{model}, serial {serial}, bcdDevice 0x{:04x}", self.camera.bcd)
    }

    fn start(&mut self, mut sink: Box<dyn FnMut(RawFrame) + Send>) {
        let Some(mut context) = self.context.take() else { return };
        let serial = self.serial.clone();
        let index = self.index;
        let smooth = self.smooth_depth;
        let stop = Arc::clone(&self.stop);
        let dropped = Arc::clone(&self.dropped);
        let started = Instant::now();
        self.worker = Some(thread::spawn(move || {
            let mut first = true;
            while !stop.load(Ordering::Relaxed) {
                if !first {
                    for _ in 0..20 {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(STEP);
                    }
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if !matches!(context.open_camera(index), Ok(Some(_))) {
                        continue;
                    }
                    if !matches!(context.serial(), Ok(current) if current == serial) {
                        context.close_camera(false);
                        continue;
                    }
                }
                if let Err(err) = context.start(smooth, &stop) {
                    if first && !stop.load(Ordering::Relaxed) {
                        log::warn(&format!("Could not start Kinect depth streaming ({err})."));
                    }
                    context.close_camera(false);
                    first = false;
                    continue;
                }
                if !first {
                    log::info("The Kinect is back. Streaming again.");
                }
                first = false;
                let mut last_frame = Instant::now();
                let mut frames = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    let lost = context.poll(&mut frames);
                    for push in frames.drain(..) {
                        let data = match push {
                            Push::Nothing => continue,
                            Push::Frame(bytes) => {
                                let decoded = decode_depth_frame(&bytes);
                                context.recycle_frame(bytes);
                                decoded
                            }
                            Push::Dropped => None,
                        };
                        if let Some(data) = data {
                            last_frame = Instant::now();
                            sink(RawFrame {
                                width: DEPTH_W,
                                height: DEPTH_H,
                                time: started.elapsed().as_secs_f64(),
                                data,
                            });
                        } else {
                            dropped.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let stalled = last_frame.elapsed() > STALL;
                    if lost || stalled {
                        context.close_camera(false);
                        log::warn(if stalled {
                            "The Kinect sent no picture for 5 seconds. Opening it again every two seconds."
                        } else {
                            "The Kinect was unplugged or stopped answering. Trying again every two seconds."
                        });
                        break;
                    }
                }
            }
            context.close_camera(true);
        }));
    }

    fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
        }
    }
}

impl Drop for KinectSource {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "linux")]
fn pci_address(address: &str) -> bool {
    address.len() == 12 && address.bytes().enumerate().all(|(i, byte)| match i {
        4 | 7 => byte == b':',
        10 => byte == b'.',
        _ => byte.is_ascii_hexdigit(),
    })
}

#[cfg(target_os = "linux")]
fn controller(camera: CameraInfo) -> Option<String> {
    let bus = fs::canonicalize(format!("/sys/bus/usb/devices/usb{}", camera.bus)).ok()?;
    let address = bus.iter().rev().filter_map(|part| part.to_str()).find(|part| pci_address(part))?;
    let device_path = Path::new("/sys/bus/pci/devices").join(address);
    let vendor = fs::read_to_string(device_path.join("vendor")).ok()?;
    let device = fs::read_to_string(device_path.join("device")).ok()?;
    let driver = fs::read_link(device_path.join("driver")).ok()?;
    Some(format!(
        "{address} vendor={} device={} driver={}",
        vendor.trim(), device.trim(), driver.file_name()?.to_str()?,
    ))
}

#[cfg(not(target_os = "linux"))]
fn controller(_: CameraInfo) -> Option<String> {
    None
}

fn verdict(frames: u64, valid_share: f64) -> i32 {
    if frames >= 1 && valid_share >= 0.3 { 0 } else { 1 }
}

fn valid_pixels(data: &[u16]) -> usize {
    data.iter().filter(|&&depth| depth != INVALID_DEPTH).count()
}

fn valid_share(data: &[u16]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    valid_pixels(data) as f64 / data.len() as f64
}

fn write_pgm(path: &Path, width: usize, height: usize, data: &[u16]) -> io::Result<()> {
    let mut file = BufWriter::with_capacity(64 * 1024, File::create(path)?);
    writeln!(file, "P5\n{width} {height}\n{INVALID_DEPTH}")?;
    const CHUNK: usize = 4096;
    let mut buf = [0u8; CHUNK * 2];
    let mut chunks = data.chunks_exact(CHUNK);
    for chunk in &mut chunks {
        for (dst, &value) in buf.chunks_exact_mut(2).zip(chunk) {
            dst.copy_from_slice(&value.to_be_bytes());
        }
        file.write_all(&buf)?;
    }
    let rem = chunks.remainder();
    for (dst, &value) in buf.chunks_exact_mut(2).zip(rem) {
        dst.copy_from_slice(&value.to_be_bytes());
    }
    file.write_all(&buf[..rem.len() * 2])?;
    file.flush()
}

fn result_line(
    libusb: &str, camera: Option<(u16, u16, &str)>, frames: u64, fps: f64, dropped: u64, valid_share: f64,
) -> String {
    let (device, bcd, serial) = match camera {
        Some((pid, bcd, serial)) => (
            format!("{VENDOR:04x}:{pid:04x}"),
            format!("{bcd:04x}"),
            if serial.is_empty() { "-" } else { serial },
        ),
        None => ("-".into(), "-".into(), "-"),
    };
    format!(
        "RESULT frames={frames} fps={fps:.1} dropped={dropped} valid_share={valid_share:.3} libusb={libusb} device={device} bcd={bcd} serial={serial}"
    )
}

pub fn diagnose(seconds: u32, out_dir: &Path) -> i32 {
    let libusb = usb::version();
    println!("libusb {libusb}");
    let mut camera = None;
    let opened = KinectSource::open_with_info(0, true, &mut camera);
    println!("controller {}", camera.and_then(controller).as_deref().unwrap_or("unknown"));
    let mut source = match opened {
        Ok(source) => source,
        Err(err) => {
            eprintln!("{err}");
            let camera = camera.map(|info| (info.pid, info.bcd, ""));
            println!("{}", result_line(&libusb, camera, 0, 0.0, 0, 0.0));
            return match err {
                KinectError::NotFound => 2,
                KinectError::CannotOpen(_) => 3,
                KinectError::Other(_) => 1,
            };
        }
    };
    println!("{}", source.describe());

    let frames = Arc::new(Mutex::new((0u64, None)));
    let captured = Arc::clone(&frames);
    let started = Instant::now();
    source.start(Box::new(move |frame| {
        let mut captured = captured.lock().unwrap();
        captured.0 += 1;
        captured.1 = Some(frame);
    }));
    let duration = Duration::from_secs(u64::from(seconds));
    while let Some(remaining) = duration.checked_sub(started.elapsed()) {
        thread::sleep(remaining.min(STEP));
    }
    source.stop();
    let elapsed = started.elapsed().as_secs_f64();

    let (count, last) = std::mem::take(&mut *frames.lock().unwrap());
    let fps = if elapsed > 0.0 { count as f64 / elapsed } else { 0.0 };
    let share = last.as_ref().map_or(0.0, |frame| valid_share(&frame.data));
    let mut code = verdict(count, share);
    let path = out_dir.join("depth-frame.pgm");
    let written = last.as_ref().map_or(Ok(()), |frame| {
        fs::create_dir_all(out_dir).and_then(|_| write_pgm(&path, frame.width, frame.height, &frame.data))
    });
    if let Err(err) = written {
        eprintln!("Could not write the last Kinect depth frame to {} ({err}).", path.display());
        code = 1;
    } else if count == 0 {
        eprintln!("The Kinect was opened but sent no depth frames in {seconds} seconds. Check its power supply and its USB cable.");
    } else if code != 0 {
        let percent = last.as_ref().filter(|frame| !frame.data.is_empty())
            .map_or(0, |frame| valid_pixels(&frame.data) * 100 / frame.data.len());
        eprintln!("Only {percent} per cent of the last depth frame has a depth reading. Point the Kinect at the sand box and check that its lens is not covered.");
    }
    let camera = Some((source.camera.pid, source.camera.bcd, source.serial.as_str()));
    println!("{}", result_line(&libusb, camera, count, fps, source.dropped_frames(), share));
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnosis_error_text() {
        assert!(KinectError::NotFound.to_string().contains("No Kinect found"));
        assert_eq!(WINUSB_HINT, "The Kinect camera is not set to the WinUSB driver. In Device Manager: Update driver, Browse my computer, Let me pick, Universal Serial Bus devices, WinUsb Device.");
        #[cfg(windows)]
        assert_eq!(KinectError::CannotOpen("access denied".into()).to_string(), WINUSB_HINT);
    }

    #[test]
    fn result_line_format() {
        assert_eq!(
            result_line("1.0.27", None, 0, 0.0, 0, 0.0),
            "RESULT frames=0 fps=0.0 dropped=0 valid_share=0.000 libusb=1.0.27 device=- bcd=- serial=-",
        );
        assert_eq!(
            result_line("1.0.27", Some((0x02ae, 0x0109, "A00366A18104044A")), 3, 29.95, 1, 0.5125),
            "RESULT frames=3 fps=29.9 dropped=1 valid_share=0.512 libusb=1.0.27 device=045e:02ae bcd=0109 serial=A00366A18104044A",
        );
        assert_eq!(
            result_line("1.0.27", Some((0x02ae, 0x0109, "")), 0, 0.0, 0, 0.0),
            "RESULT frames=0 fps=0.0 dropped=0 valid_share=0.000 libusb=1.0.27 device=045e:02ae bcd=0109 serial=-",
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pci_address_matches_sysfs_components() {
        assert!(pci_address("0000:00:14.0"));
        assert!(pci_address("00ab:cd:ef.1"));
        for other in ["pci0000:00", "0000:00:14:0", "0000:0g:14.0", "0000:00:14.00", "usb1"] {
            assert!(!pci_address(other));
        }
    }

    #[test]
    fn diagnosis_verdict() {
        assert_eq!(verdict(1, 0.3), 0);
        assert_eq!(verdict(1, 0.29), 1);
        assert_eq!(verdict(0, 1.0), 1);
    }

    #[test]
    fn diagnosis_valid_share() {
        assert_eq!(valid_share(&[INVALID_DEPTH, 0, INVALID_DEPTH, 7]), 0.5);
        assert_eq!(valid_share(&[INVALID_DEPTH; 2]), 0.0);
        assert_eq!(valid_share(&[]), 0.0);
    }

    #[test]
    fn pgm_header_and_big_endian_samples() {
        let path = std::env::temp_dir().join(format!("arsandbox-tc-kinect-pgm-{}", std::process::id()));
        let small_header = b"P5\n2 1\n2047\n";
        write_pgm(&path, 2, 1, &[0x0102, INVALID_DEPTH]).unwrap();
        let small = fs::read(&path).unwrap();
        write_pgm(&path, DEPTH_W, DEPTH_H, &vec![INVALID_DEPTH; DEPTH_W * DEPTH_H]).unwrap();
        let full = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();

        assert_eq!(&small[..small_header.len()], small_header);
        assert_eq!(small.len(), small_header.len() + 2 * 2);
        assert_eq!(&small[small_header.len()..small_header.len() + 2], &[0x01, 0x02]);
        let full_header = b"P5\n640 480\n2047\n";
        assert_eq!(&full[..full_header.len()], full_header);
        assert_eq!(full.len(), full_header.len() + 2 * DEPTH_W * DEPTH_H);
    }
}
