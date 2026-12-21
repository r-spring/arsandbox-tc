// AR Sandbox TC: raw USB transport for the Kinect v1 depth camera.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp (kinect-5.1-fe8d8e0) and
// USB/Device.cpp (Vrui vrui-14.1-f51dc26), GPL 2 or later.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::assemble::{FrameAssembler, Push, DEPTH_FLAG_BASE, DEPTH_PACKET_BYTES};
use super::calib::{parse_calibration, Calibration};
use super::unpack::RAW_FRAME_BYTES;
use crate::log;
use libusb1_sys::constants::*;
use libusb1_sys::*;
use std::cell::UnsafeCell;
use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ptr::{null, null_mut};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const VENDOR: u16 = 0x045e;
const KINECT_XBOX: u16 = 0x02ae;
pub(super) const KINECT_WINDOWS: u16 = 0x02bf;
const DEPTH_ENDPOINT: u8 = 0x82;
const PACKET_BYTES: usize = DEPTH_PACKET_BYTES;
const PACKETS_PER_TRANSFER: usize = 16;
const TRANSFERS: usize = 32;
const TRANSFER_BYTES: usize = PACKET_BYTES * PACKETS_PER_TRANSFER;
const REPLY_BYTES: usize = 512;
const REPLY_WAIT: Duration = Duration::from_secs(2);
const POLL_DELAY: Duration = Duration::from_millis(1);
const EVENT_WAIT: Duration = Duration::from_millis(100);
const DRAIN_WAIT: Duration = Duration::from_secs(2);

pub(super) fn version() -> String {
    // SAFETY: libusb_get_version returns a pointer to static version data.
    let version = unsafe { &*libusb_get_version() };
    format!("{}.{}.{}", version.major, version.minor, version.micro)
}

fn error_name(code: i32) -> String {
    // SAFETY: libusb_error_name returns a static NUL-terminated string for any error code.
    unsafe { CStr::from_ptr(libusb_error_name(code)) }.to_string_lossy().into_owned()
}

fn check(code: i32) -> Result<i32, String> {
    if code < 0 {
        Err(error_name(code))
    } else {
        Ok(code)
    }
}

#[derive(Clone, Copy)]
pub(super) struct CameraInfo {
    pub(super) pid: u16,
    pub(super) bcd: u16,
    #[cfg(target_os = "linux")]
    pub(super) bus: u8,
}

impl CameraInfo {
    fn newer(self) -> bool {
        self.pid == KINECT_WINDOWS || self.bcd > 0x010b
    }
}

pub(super) enum OpenError {
    List(String),
    Open(String, CameraInfo),
}

pub(super) struct Context {
    raw: *mut libusb_context,
    camera: Option<Camera>,
    stream: Option<Stream>,
}

// SAFETY: The context, handle and buffers move together and all libusb calls and callbacks use one thread at a time.
unsafe impl Send for Context {}

impl Context {
    pub(super) fn new() -> Result<Self, String> {
        let mut raw = null_mut();
        // SAFETY: raw is a writable out-pointer, owned by the context on success.
        check(unsafe { libusb_init(&mut raw) })?;
        Ok(Self { raw, camera: None, stream: None })
    }

    fn candidates(&self) -> Result<Vec<Candidate>, String> {
        let list = DeviceList::new(self.raw)?;
        Ok(list.devices().filter_map(|device| {
            let desc = descriptor(device).ok()?;
            if desc.idVendor != VENDOR || !matches!(desc.idProduct, KINECT_XBOX | KINECT_WINDOWS) {
                return None;
            }
            // SAFETY: The list holds the device alive until the candidate takes its own reference.
            let device = unsafe { libusb_ref_device(device) };
            let info = CameraInfo {
                pid: desc.idProduct,
                bcd: desc.bcdDevice,
                #[cfg(target_os = "linux")]
                // SAFETY: The candidate holds a live device reference.
                bus: unsafe { libusb_get_bus_number(device) },
            };
            Some(Candidate { device, info, serial_index: desc.iSerialNumber })
        }).collect())
    }

    pub(super) fn open_camera(&mut self, index: usize) -> Result<Option<CameraInfo>, OpenError> {
        assert!(self.camera.is_none());
        let candidates = self.candidates().map_err(OpenError::List)?;
        let Some(candidate) = candidates.get(index) else {
            return Ok(None);
        };
        let info = candidate.info;
        let camera = Camera::open(candidate).map_err(|error| OpenError::Open(error, info))?;
        self.camera = Some(camera);
        Ok(Some(info))
    }

    pub(super) fn serial(&self) -> Result<String, String> {
        self.camera.as_ref().unwrap().serial(self.raw)
    }

    pub(super) fn calibration(&mut self) -> Result<Calibration, String> {
        self.camera.as_mut().unwrap().calibration()
    }

    pub(super) fn start(&mut self, smooth: bool, stop: &AtomicBool) -> Result<(), String> {
        assert!(self.stream.is_none());
        let camera = self.camera.as_mut().unwrap();
        let windows_camera = camera.info.pid == KINECT_WINDOWS;
        if windows_camera {
            camera.set_alternate()?;
        }
        camera.wake(stop);
        let commands = depth_stream_commands(smooth, windows_camera);
        for &(command, value) in &commands[..2] {
            if !camera.command(command, value, Some(stop)) {
                return Err("Failed to disable cameras".into());
            }
        }

        let mut stream = Stream::new(self.raw);
        let submitted = stream.submit_all(camera.handle.0);
        self.stream = Some(stream);
        if let Err(error) = submitted {
            self.close_camera(true);
            return Err(format!("Failed to submit depth transfers ({error})"));
        }
        for &(command, value) in &commands[2..] {
            if !camera.command(command, value, Some(stop)) {
                self.close_camera(true);
                return Err("Failed to initialize streaming mode".into());
            }
        }
        Ok(())
    }

    pub(super) fn poll(&mut self, ready: &mut Vec<Push>) -> bool {
        let result = handle_events(self.raw, EVENT_WAIT);
        let stream = self.stream.as_mut().unwrap();
        let state = stream.state();
        if result < 0 && result != LIBUSB_ERROR_INTERRUPTED {
            state.lost = true;
        }
        ready.clear();
        std::mem::swap(ready, &mut state.ready);
        state.lost || state.pending.is_empty()
    }

    pub(super) fn recycle_frame(&mut self, buf: Vec<u8>) {
        if let Some(stream) = self.stream.as_mut() {
            stream.state().assembler.recycle(buf);
        }
    }

    pub(super) fn close_camera(&mut self, graceful: bool) {
        if let Some(mut stream) = self.stream.take() {
            stream.state().stopping = true;
            if graceful {
                let camera = self.camera.as_mut().unwrap();
                camera.command(0x0005, 0, None);
                camera.command(0x0006, 0, None);
            }
            drop(stream);
        }
        self.camera = None;
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        self.close_camera(true);
        // SAFETY: All transfers and handles are closed before releasing the owned context.
        unsafe { libusb_exit(self.raw) };
    }
}

struct DeviceList {
    raw: *const *mut libusb_device,
    count: usize,
}

impl DeviceList {
    fn new(context: *mut libusb_context) -> Result<Self, String> {
        let mut raw = null();
        // SAFETY: context is live and raw is a writable out-pointer for a referenced device list.
        let count = unsafe { libusb_get_device_list(context, &mut raw) };
        if count < 0 {
            return Err(error_name(count as i32));
        }
        Ok(Self { raw, count: count as usize })
    }

    fn devices(&self) -> impl Iterator<Item = *mut libusb_device> + '_ {
        (0..self.count).map(|index| {
            // SAFETY: Libusb owns a live pointer at each entry within the returned count.
            unsafe { *self.raw.add(index) }
        })
    }
}

impl Drop for DeviceList {
    fn drop(&mut self) {
        // SAFETY: The list and its device references are owned and have not been released.
        unsafe { libusb_free_device_list(self.raw, 1) };
    }
}

fn descriptor(device: *mut libusb_device) -> Result<libusb_device_descriptor, String> {
    let mut desc = MaybeUninit::uninit();
    // SAFETY: The device is referenced and desc is writable.
    check(unsafe { libusb_get_device_descriptor(device, desc.as_mut_ptr()) })?;
    // SAFETY: A successful libusb_get_device_descriptor initialized desc.
    Ok(unsafe { desc.assume_init() })
}

struct Candidate {
    device: *mut libusb_device,
    info: CameraInfo,
    serial_index: u8,
}

impl Drop for Candidate {
    fn drop(&mut self) {
        // SAFETY: The candidate owns one reference to this device.
        unsafe { libusb_unref_device(self.device) };
    }
}

struct Handle(*mut libusb_device_handle);

impl Handle {
    fn open(device: *mut libusb_device) -> Result<Self, String> {
        let mut handle = null_mut();
        // SAFETY: The device is referenced and handle is a writable out-pointer.
        check(unsafe { libusb_open(device, &mut handle) })?;
        Ok(Self(handle))
    }

    fn serial(&self, index: u8) -> Result<String, String> {
        if index == 0 {
            return Ok(String::new());
        }
        let mut bytes = [0; 256];
        // SAFETY: The handle is open and the output buffer can hold the requested length.
        let len = check(unsafe {
            libusb_get_string_descriptor_ascii(self.0, index, bytes.as_mut_ptr(), bytes.len() as i32)
        })? as usize;
        let len = len.min(bytes.len());
        Ok(String::from_utf8_lossy(&bytes[..len]).into_owned())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: The handle is open and has no submitted transfers.
        unsafe { libusb_close(self.0) };
    }
}

struct Camera {
    handle: Handle,
    info: CameraInfo,
    serial_index: u8,
    seq: u16,
    detached_driver: bool,
    claimed: bool,
    alternate: bool,
}

impl Camera {
    fn open(candidate: &Candidate) -> Result<Self, String> {
        let mut camera = Self {
            handle: Handle::open(candidate.device)?,
            info: candidate.info,
            serial_index: candidate.serial_index,
            seq: 0x2000,
            detached_driver: false,
            claimed: false,
            alternate: false,
        };
        let handle = camera.handle.0;
        // SAFETY: The handle is open; this checks the interface before claiming it.
        let active = unsafe { libusb_kernel_driver_active(handle, 0) };
        #[cfg(windows)]
        let active = if active == LIBUSB_ERROR_NOT_SUPPORTED { 0 } else { active };
        if check(active)? > 0 {
            // SAFETY: Interface 0 is attached to a kernel driver and the handle is open.
            check(unsafe { libusb_detach_kernel_driver(handle, 0) })?;
            camera.detached_driver = true;
        }
        // SAFETY: The handle is open and this camera is the only owner of its claim.
        check(unsafe { libusb_claim_interface(handle, 0) })?;
        camera.claimed = true;
        Ok(camera)
    }

    fn serial(&self, context: *mut libusb_context) -> Result<String, String> {
        if !self.info.newer() {
            return self.handle.serial(self.serial_index);
        }
        let list = DeviceList::new(context)?;
        // SAFETY: The camera handle keeps its device alive and list keeps all enumerated devices alive.
        let hub = unsafe { libusb_get_parent(libusb_get_device(self.handle.0)) };
        if hub.is_null() {
            return Ok(String::new());
        }
        let audio_pid = if self.info.pid == KINECT_WINDOWS { 0x02be } else { 0x02ad };
        for device in list.devices() {
            let Ok(desc) = descriptor(device) else { continue };
            if desc.idVendor != VENDOR || desc.idProduct != audio_pid {
                continue;
            }
            // SAFETY: The audio candidate is referenced by the device list.
            if unsafe { libusb_get_parent(device) } == hub {
                if desc.iSerialNumber == 0 {
                    return Ok(String::new());
                }
                // Only a convenience: without access to the audio device, the camera runs without its serial number.
                return Ok(Handle::open(device).and_then(|h| h.serial(desc.iSerialNumber)).unwrap_or_else(|e| {
                    log::warn(&format!("Could not read the serial number from the Kinect's audio device ({e})."));
                    String::new()
                }));
            }
        }
        Ok(String::new())
    }

    fn set_alternate(&mut self) -> Result<(), String> {
        // SAFETY: Interface 0 is claimed and no transfers are submitted yet.
        check(unsafe { libusb_set_interface_alt_setting(self.handle.0, 0, 1) })?;
        self.alternate = true;
        Ok(())
    }

    fn message(&mut self, msg_type: u16, data: &[u16], reply_len: usize, stop: Option<&AtomicBool>)
        -> Result<Vec<u8>, String>
    {
        if stopped(stop) {
            return Err("stream stopped".into());
        }
        if reply_len >= REPLY_BYTES {
            return Err("expected response too long".into());
        }
        let seq = self.seq;
        self.seq = seq.wrapping_add(1);
        let mut request = message_bytes(msg_type, data, seq);
        // SAFETY: The camera is open and request has the specified initialized length.
        let sent = check(unsafe {
            libusb_control_transfer(
                self.handle.0, 0x40, 0, 0, 0, request.as_mut_ptr(), request.len() as u16, REPLY_WAIT.as_millis() as u32,
            )
        })? as usize;
        if sent != request.len() {
            return Err("short control write".into());
        }

        let deadline = Instant::now() + REPLY_WAIT;
        let mut buffer = [0; REPLY_BYTES];
        loop {
            thread::sleep(POLL_DELAY);
            if stopped(stop) {
                return Err("stream stopped".into());
            }
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Err("no reply".into());
            }
            let timeout = wait.as_millis().max(1) as u32;
            // SAFETY: The camera is open and buffer can hold the full reply, including a spurious 512-byte reply.
            let received = unsafe {
                libusb_control_transfer(self.handle.0, 0xc0, 0, 0, 0, buffer.as_mut_ptr(), REPLY_BYTES as u16, timeout)
            };
            if received == LIBUSB_ERROR_TIMEOUT {
                return Err("no reply".into());
            }
            let len = check(received)? as usize;
            if len == 0 || len == REPLY_BYTES {
                continue;
            }
            let reply = &buffer[..len];
            if !reply_matches(reply, msg_type, seq) {
                return Err(format!("protocol error in message 0x{msg_type:04x}"));
            }
            return Ok(reply.to_vec());
        }
    }

    fn command(&mut self, command: u16, value: u16, stop: Option<&AtomicBool>) -> bool {
        self.message(0x0003, &[command, value], 10, stop).is_ok_and(|reply| command_succeeded(&reply))
    }

    fn wake(&mut self, stop: &AtomicBool) {
        let mut failed = Vec::new();
        for _ in 0..5 {
            let result = self.message(0x0000, &[], 128, Some(stop))
                .and_then(|_| self.message(0x0005, &[], 128, Some(stop)));
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if let Err(error) = result {
                failed.push(error);
                thread::sleep(Duration::from_millis(100));
            }
        }
        // One line per try to wake it: a camera that never answers is tried again every few seconds, for days.
        if let Some(last) = failed.last() {
            log::warn(&format!("Could not wake the Kinect camera {} of 5 times ({last}).", failed.len()));
        }
    }

    fn calibration(&mut self) -> Result<Calibration, String> {
        let request_len = [126, 16, 12, if self.info.newer() { 342 } else { 330 }];
        let mut replies = Vec::with_capacity(request_len.len());
        for (subset, (opcode, len)) in [0x0040, 0x0041, 0x0000, 0x0000].into_iter().zip(request_len).enumerate() {
            let reply = if subset < 3 {
                self.message(0x0016, &[opcode, 0x0000, 0x0001, 30, 0x0000], len, None)?
            } else {
                self.message(0x0004, &[0x0000], len, None)?
            };
            if reply.len() != len {
                return Err(format!("wrong length for calibration subset {subset} (expected {len}, got {})", reply.len()));
            }
            replies.push(reply);
        }
        parse_calibration(&replies[2], &replies[3])
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let handle = self.handle.0;
        // SAFETY: Transfers have drained and the handle remains open until after interface cleanup.
        unsafe {
            if self.alternate {
                libusb_set_interface_alt_setting(handle, 0, 0);
            }
            if self.claimed {
                libusb_release_interface(handle, 0);
            }
            if self.detached_driver {
                libusb_attach_kernel_driver(handle, 0);
            }
        }
    }
}

fn stopped(stop: Option<&AtomicBool>) -> bool {
    stop.is_some_and(|stop| stop.load(Ordering::Relaxed))
}

fn message_bytes(msg_type: u16, data: &[u16], seq: u16) -> Vec<u8> {
    assert!(data.len() <= 252, "Kinect messages carry at most 252 words");
    [0x4d47, data.len() as u16, msg_type, seq].into_iter()
        .chain(data.iter().copied())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn reply_matches(reply: &[u8], msg_type: u16, seq: u16) -> bool {
    reply.len() >= 8 && reply[..2] == [0x52, 0x42] && reply[4..6] == msg_type.to_le_bytes()
        && reply[6..8] == seq.to_le_bytes()
}

fn command_succeeded(reply: &[u8]) -> bool {
    reply.len() == 10 && reply[2..4] == [1, 0] && reply[8..10] == [0, 0]
}

fn packet_slices<'a>(
    buffer: &'a [u8],
    actual_lengths: &'a [usize],
    packet_bytes: usize,
) -> impl Iterator<Item = &'a [u8]> {
    actual_lengths.iter().enumerate().map(move |(index, &length)| {
        let start = index.saturating_mul(packet_bytes).min(buffer.len());
        let end = start.saturating_add(length.min(packet_bytes)).min(buffer.len());
        &buffer[start..end]
    })
}

fn depth_stream_commands(smooth: bool, kinect_for_windows: bool) -> Vec<(u16, u16)> {
    let mut commands = vec![
        (0x0005, 0x0000),
        (0x0006, 0x0000),
        (0x000c, 0x0000),
        (0x000d, 0x0001),
        (0x000e, 30),
        (0x0012, 0x0003),
        (0x0013, 0x0001),
        (0x0014, 30),
        (0x0015, 30),
        (0x0016, u16::from(smooth)),
        (0x0018, 0x0000),
        (0x0002, 0x0000),
        (0x0105, 0x0000),
        (0x0024, 0x0001),
        (0x002d, 0x0001),
        (0x0006, 0x0002),
        (0x0017, 0x0000),
        (0x0015, 30),
    ];
    if kinect_for_windows {
        commands.push((0x02ef, 0x0190));
    }
    commands
}

fn handle_events(context: *mut libusb_context, wait: Duration) -> i32 {
    fn timeval_type<T>(_: unsafe extern "system" fn(*mut libusb_context, *const T) -> i32) -> MaybeUninit<T> {
        MaybeUninit::zeroed()
    }
    // SAFETY: The binding's platform-specific timeval consists of two integer fields.
    let mut timeout = unsafe { timeval_type(libusb_handle_events_timeout).assume_init() };
    timeout.tv_sec = wait.as_secs() as _;
    timeout.tv_usec = wait.subsec_micros() as _;
    // SAFETY: The context is live and callbacks run on this thread with no outstanding borrow of their state.
    unsafe { libusb_handle_events_timeout(context, &timeout) }
}

struct Transfer {
    raw: *mut libusb_transfer,
    _buffer: Box<UnsafeCell<[u8; TRANSFER_BYTES]>>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        // SAFETY: This transfer failed submission or has finished its final callback.
        unsafe { libusb_free_transfer(self.raw) };
    }
}

struct StreamState {
    assembler: FrameAssembler,
    ready: Vec<Push>,
    pending: Vec<*mut libusb_transfer>,
    stopping: bool,
    lost: bool,
}

struct Stream {
    context: *mut libusb_context,
    state: *mut StreamState,
    transfers: Vec<Transfer>,
}

impl Stream {
    fn new(context: *mut libusb_context) -> Self {
        let state = StreamState {
            assembler: FrameAssembler::new(DEPTH_FLAG_BASE, RAW_FRAME_BYTES),
            ready: Vec::new(),
            pending: Vec::with_capacity(TRANSFERS),
            stopping: false,
            lost: false,
        };
        Self { context, state: Box::into_raw(Box::new(state)), transfers: Vec::with_capacity(TRANSFERS) }
    }

    fn state(&mut self) -> &mut StreamState {
        // SAFETY: Worker accesses the shared allocation only outside libusb's event dispatch.
        unsafe { &mut *self.state }
    }

    fn submit_all(&mut self, handle: *mut libusb_device_handle) -> Result<(), String> {
        for _ in 0..TRANSFERS {
            let buffer = Box::new(UnsafeCell::new([0; TRANSFER_BYTES]));
            let buffer_ptr = buffer.get().cast();
            // SAFETY: Libusb allocates a transfer with room for the requested packet descriptors.
            let raw = unsafe { libusb_alloc_transfer(PACKETS_PER_TRANSFER as i32) };
            if raw.is_null() {
                return Err(error_name(LIBUSB_ERROR_NO_MEM));
            }
            let transfer = Transfer { raw, _buffer: buffer };
            // SAFETY: The transfer, camera handle, buffer, callback state and descriptors outlive the submission.
            unsafe {
                libusb_fill_iso_transfer(
                    raw, handle, DEPTH_ENDPOINT, buffer_ptr, TRANSFER_BYTES as i32,
                    PACKETS_PER_TRANSFER as i32, transfer_callback, self.state.cast(), 0,
                );
                libusb_set_iso_packet_lengths(raw, PACKET_BYTES as u32);
                check(libusb_submit_transfer(raw))?;
            }
            self.state().pending.push(raw);
            self.transfers.push(transfer);
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let deadline = Instant::now() + DRAIN_WAIT;
        let state = self.state();
        state.stopping = true;
        for &transfer in &state.pending {
            // SAFETY: The transfer has a submission awaiting completion; cancellation only queues a callback.
            unsafe { libusb_cancel_transfer(transfer) };
        }
        // Only a completion callback releases libusb's use of a submitted transfer and its buffer.
        while !self.state().pending.is_empty() {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                // Leak the state and transfers because libusb may still write into them.
                std::mem::forget(std::mem::take(&mut self.transfers));
                log::warn("The Kinect stream could not be stopped cleanly and was left behind.");
                return;
            }
            handle_events(self.context, wait.min(EVENT_WAIT));
        }
        // SAFETY: All submitted transfers have finished their last callback, and the stream owns the allocation.
        drop(unsafe { Box::from_raw(self.state) });
    }
}

extern "system" fn transfer_callback(transfer: *mut libusb_transfer) {
    // SAFETY: Libusb is returning this transfer and its live callback state on the owning thread.
    let (status, state) = unsafe { ((*transfer).status, &mut *(*transfer).user_data.cast::<StreamState>()) };
    match status {
        LIBUSB_TRANSFER_COMPLETED if !state.stopping && !state.lost => {
            // SAFETY: A completed transfer has exclusive access to its buffer and all 16 descriptors until resubmitted.
            let (buffer, lengths) = unsafe {
                let buffer = slice::from_raw_parts((*transfer).buffer, TRANSFER_BYTES);
                let descriptors = std::ptr::addr_of!((*transfer).iso_packet_desc).cast::<libusb_iso_packet_descriptor>();
                let lengths: [usize; PACKETS_PER_TRANSFER] = std::array::from_fn(|index| {
                    let packet = &*descriptors.add(index);
                    if packet.status == LIBUSB_TRANSFER_COMPLETED { packet.actual_length as usize } else { 0 }
                });
                (buffer, lengths)
            };
            for packet in packet_slices(buffer, &lengths, PACKET_BYTES) {
                let result = state.assembler.push(packet);
                if !matches!(result, Push::Nothing) {
                    state.ready.push(result);
                }
            }
            // SAFETY: The previous submission has completed and no references to its buffer remain in use.
            if unsafe { libusb_submit_transfer(transfer) } == 0 {
                return;
            }
            state.lost = true;
        }
        LIBUSB_TRANSFER_COMPLETED | LIBUSB_TRANSFER_CANCELLED => (),
        _ => state.lost = true,
    }
    state.pending.retain(|&pending| pending != transfer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_bytes_are_little_endian() {
        assert_eq!(message_bytes(0x0016, &[0x0040, 0x1234], 0x2000),
                   [0x47, 0x4d, 2, 0, 0x16, 0, 0, 0x20, 0x40, 0, 0x34, 0x12]);
        assert_eq!(message_bytes(0, &[0; 252], 0xffff).len(), 512);
    }

    #[test]
    #[should_panic(expected = "at most 252 words")]
    fn message_bytes_reject_excess_words() {
        message_bytes(0, &[0; 253], 0);
    }

    #[test]
    fn reply_matches_magic_type_and_sequence() {
        let reply = [0x52, 0x42, 1, 0, 0x16, 0, 0, 0x20, 0, 0];
        assert!(reply_matches(&reply, 0x0016, 0x2000));
        assert!(reply_matches(&reply[..8], 0x0016, 0x2000));
        assert!(!reply_matches(&reply[..7], 0x0016, 0x2000));
        assert!(!reply_matches(&reply, 0x1600, 0x2000));
        assert!(!reply_matches(&reply, 0x0016, 0x2001));
        let mut bad_magic = reply;
        bad_magic[0] = 0;
        assert!(!reply_matches(&bad_magic, 0x0016, 0x2000));
    }

    #[test]
    fn command_succeeds_only_for_the_exact_reply() {
        let reply = [0x52, 0x42, 1, 0, 3, 0, 0, 0x20, 0, 0];
        assert!(command_succeeded(&reply));
        assert!(!command_succeeded(&reply[..9]));
        let mut bad = reply;
        bad[3] = 1;
        assert!(!command_succeeded(&bad));
        bad = reply;
        bad[9] = 1;
        assert!(!command_succeeded(&bad));
    }

    #[test]
    fn packet_slices_use_the_fixed_stride_and_clamp_to_the_buffer() {
        let buffer = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let got: Vec<_> = packet_slices(&buffer, &[2, 0, 4, 1], 4).collect();
        assert_eq!(got, vec![&buffer[..2], &buffer[4..4], &buffer[8..11], &buffer[11..11]]);
    }

    #[test]
    fn depth_stream_commands_match_both_camera_sequences() {
        assert_eq!(depth_stream_commands(true, false), [
            (0x0005, 0), (0x0006, 0), (0x000c, 0), (0x000d, 1), (0x000e, 30),
            (0x0012, 3), (0x0013, 1), (0x0014, 30), (0x0015, 30), (0x0016, 1),
            (0x0018, 0), (0x0002, 0), (0x0105, 0), (0x0024, 1), (0x002d, 1),
            (0x0006, 2), (0x0017, 0), (0x0015, 30),
        ]);
        assert_eq!(depth_stream_commands(false, true), [
            (0x0005, 0), (0x0006, 0), (0x000c, 0), (0x000d, 1), (0x000e, 30),
            (0x0012, 3), (0x0013, 1), (0x0014, 30), (0x0015, 30), (0x0016, 0),
            (0x0018, 0), (0x0002, 0), (0x0105, 0), (0x0024, 1), (0x002d, 1),
            (0x0006, 2), (0x0017, 0), (0x0015, 30), (0x02ef, 0x0190),
        ]);
    }
}
