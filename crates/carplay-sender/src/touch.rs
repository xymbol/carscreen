//! Turning the head unit's HID touch reports into down, move and up events
//! in display pixels, and delivering them to a log or a uinput device.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

use anyhow::{Context, Result, bail};
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Phase::Down => "down",
            Phase::Move => "move",
            Phase::Up => "up",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchEvent {
    pub phase: Phase,
    /// The contact's index in the report (its collection order).
    pub slot: usize,
    pub x: u32,
    pub y: u32,
}

/// Scales a raw value in `min..=max` to `0..=pixels - 1`, rounded to nearest
/// and clamped to the display.
pub fn scale(value: i64, min: i64, max: i64, pixels: u32) -> u32 {
    if max <= min || pixels == 0 {
        return 0;
    }
    let span = (max - min) as f64;
    let px = ((value - min) as f64 * f64::from(pixels - 1) / span).round();
    px.clamp(0.0, f64::from(pixels - 1)) as u32
}

/// A HID device from `/info`, with the size of the display it belongs to.
#[derive(Debug, Clone)]
pub struct HidDevice {
    pub uuid: String,
    pub name: String,
    pub descriptor: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Tracks contacts across reports for every device.
#[derive(Default)]
pub struct Tracker {
    down: HashMap<(String, usize), (u32, u32)>,
}

impl Tracker {
    /// Decodes one report from `device` into events.
    pub fn report(&mut self, device: &HidDevice, report: &[u8]) -> Result<Vec<TouchEvent>> {
        let touches = airplay::hid_touches(&device.descriptor, report)?;
        let mut events = Vec::new();
        for (slot, touch) in touches.iter().enumerate() {
            let x = scale(touch.x, touch.x_min, touch.x_max, device.width);
            let y = scale(touch.y, touch.y_min, touch.y_max, device.height);
            let key = (device.uuid.clone(), slot);
            let was = self.down.get(&key).copied();
            let phase = match (was, touch.tip) {
                (None, true) => Phase::Down,
                (Some(previous), true) if previous != (x, y) => Phase::Move,
                (Some(_), true) => continue,
                (Some(_), false) => Phase::Up,
                (None, false) => continue,
            };
            if touch.tip {
                self.down.insert(key, (x, y));
            } else {
                self.down.remove(&key);
            }
            events.push(TouchEvent { phase, slot, x, y });
        }
        Ok(events)
    }
}

/// Where touch events go.
pub enum Sink {
    Log,
    Uinput(Uinput),
}

impl Sink {
    pub fn deliver(&mut self, device: &HidDevice, event: TouchEvent) {
        info!(
            device = %device.name,
            "touch {} slot {} at ({}, {}) on {}x{}",
            event.phase, event.slot, event.x, event.y, device.width, device.height
        );
        if let Sink::Uinput(uinput) = self
            && let Err(e) = uinput.event(event)
        {
            warn!("uinput: {e:#}");
        }
    }
}

const UI_SET_EVBIT: u64 = 0x4004_5564;
const UI_SET_KEYBIT: u64 = 0x4004_5565;
const UI_SET_ABSBIT: u64 = 0x4004_5567;
const UI_SET_PROPBIT: u64 = 0x4004_556E;
const UI_DEV_SETUP: u64 = 0x405C_5503;
const UI_ABS_SETUP: u64 = 0x401C_5504;
const UI_DEV_CREATE: u64 = 0x5501;
const UI_DEV_DESTROY: u64 = 0x5502;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_TOUCH: u16 = 0x14A;
const INPUT_PROP_DIRECT: i32 = 1;
const BUS_VIRTUAL: u16 = 0x06;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2F;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const SLOTS: usize = 10;
pub const DEVICE_NAME: &str = "carscreen-touch";

/// A uinput multitouch screen named `carscreen-touch`.
pub struct Uinput {
    file: File,
    ids: HashMap<usize, i32>,
    next_id: i32,
}

fn ioctl_int(file: &File, request: u64, value: i32) -> Result<()> {
    // SAFETY: these uinput requests take an int argument by value.
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, value) };
    if rc < 0 {
        bail!("ioctl {request:#x}: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

fn ioctl_ptr(file: &File, request: u64, data: &[u8]) -> Result<()> {
    // SAFETY: `data` is laid out as the struct the request reads, and its
    // size matches the size encoded in the request number.
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, data.as_ptr()) };
    if rc < 0 {
        bail!("ioctl {request:#x}: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

impl Uinput {
    pub fn create(width: u32, height: u32) -> Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")
            .context("opening /dev/uinput")?;
        for ev in [EV_SYN, EV_KEY, EV_ABS] {
            ioctl_int(&file, UI_SET_EVBIT, i32::from(ev))?;
        }
        ioctl_int(&file, UI_SET_KEYBIT, i32::from(BTN_TOUCH))?;
        ioctl_int(&file, UI_SET_PROPBIT, INPUT_PROP_DIRECT)?;
        let w = width.saturating_sub(1) as i32;
        let h = height.saturating_sub(1) as i32;
        for (code, maximum) in [
            (ABS_X, w),
            (ABS_Y, h),
            (ABS_MT_SLOT, SLOTS as i32 - 1),
            (ABS_MT_POSITION_X, w),
            (ABS_MT_POSITION_Y, h),
            (ABS_MT_TRACKING_ID, 65535),
        ] {
            ioctl_int(&file, UI_SET_ABSBIT, i32::from(code))?;
            // struct uinput_abs_setup: u16 code, 2 bytes padding, then
            // input_absinfo: value, minimum, maximum, fuzz, flat, resolution.
            let mut setup = Vec::with_capacity(28);
            setup.extend_from_slice(&code.to_ne_bytes());
            setup.extend_from_slice(&[0, 0]);
            for v in [0i32, 0, maximum, 0, 0, 0] {
                setup.extend_from_slice(&v.to_ne_bytes());
            }
            ioctl_ptr(&file, UI_ABS_SETUP, &setup)?;
        }
        // struct uinput_setup: input_id (bustype, vendor, product, version),
        // char name[80], u32 ff_effects_max.
        let mut setup = Vec::with_capacity(92);
        for v in [BUS_VIRTUAL, 0x1209, 0x0CA7, 1] {
            setup.extend_from_slice(&v.to_ne_bytes());
        }
        let mut name = [0u8; 80];
        name[..DEVICE_NAME.len()].copy_from_slice(DEVICE_NAME.as_bytes());
        setup.extend_from_slice(&name);
        setup.extend_from_slice(&0u32.to_ne_bytes());
        ioctl_ptr(&file, UI_DEV_SETUP, &setup)?;
        ioctl_int(&file, UI_DEV_CREATE, 0)?;
        info!("uinput: created {DEVICE_NAME} at {width}x{height}");
        Ok(Self {
            file,
            ids: HashMap::new(),
            next_id: 1,
        })
    }

    fn emit(&mut self, events: &[(u16, u16, i32)]) -> Result<()> {
        let mut data = Vec::with_capacity((events.len() + 1) * 24);
        for &(kind, code, value) in events.iter().chain([&(EV_SYN, 0, 0)]) {
            data.extend_from_slice(&[0u8; 16]);
            data.extend_from_slice(&kind.to_ne_bytes());
            data.extend_from_slice(&code.to_ne_bytes());
            data.extend_from_slice(&value.to_ne_bytes());
        }
        self.file.write_all(&data)?;
        Ok(())
    }

    pub fn event(&mut self, event: TouchEvent) -> Result<()> {
        if event.slot >= SLOTS {
            debug!(slot = event.slot, "uinput: slot out of range, ignored");
            return Ok(());
        }
        let slot = event.slot as i32;
        let (x, y) = (event.x as i32, event.y as i32);
        match event.phase {
            Phase::Down => {
                let id = self.next_id;
                self.next_id = self.next_id % 65535 + 1;
                let first = self.ids.is_empty();
                self.ids.insert(event.slot, id);
                let mut events = vec![
                    (EV_ABS, ABS_MT_SLOT, slot),
                    (EV_ABS, ABS_MT_TRACKING_ID, id),
                    (EV_ABS, ABS_MT_POSITION_X, x),
                    (EV_ABS, ABS_MT_POSITION_Y, y),
                    (EV_ABS, ABS_X, x),
                    (EV_ABS, ABS_Y, y),
                ];
                if first {
                    events.push((EV_KEY, BTN_TOUCH, 1));
                }
                self.emit(&events)
            }
            Phase::Move if self.ids.contains_key(&event.slot) => self.emit(&[
                (EV_ABS, ABS_MT_SLOT, slot),
                (EV_ABS, ABS_MT_POSITION_X, x),
                (EV_ABS, ABS_MT_POSITION_Y, y),
                (EV_ABS, ABS_X, x),
                (EV_ABS, ABS_Y, y),
            ]),
            Phase::Up if self.ids.remove(&event.slot).is_some() => {
                let mut events = vec![
                    (EV_ABS, ABS_MT_SLOT, slot),
                    (EV_ABS, ABS_MT_TRACKING_ID, -1),
                ];
                if self.ids.is_empty() {
                    events.push((EV_KEY, BTN_TOUCH, 0));
                }
                self.emit(&events)
            }
            _ => Ok(()),
        }
    }
}

impl Drop for Uinput {
    fn drop(&mut self) {
        let _ = ioctl_int(&self.file, UI_DEV_DESTROY, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_to_pixels() {
        assert_eq!(scale(0, 0, 32767, 800), 0);
        assert_eq!(scale(32767, 0, 32767, 800), 799);
        assert_eq!(scale(8192, 0, 32767, 800), 200);
        assert_eq!(scale(16384, 0, 32767, 480), 240);
    }

    /// One contact: report id 1, tip switch bit, 7 bits padding, X and Y as
    /// 16-bit values from 0 to 1000.
    fn device() -> HidDevice {
        let descriptor = vec![
            0x05, 0x0d, 0x09, 0x04, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x22, 0xa1, 0x02, 0x09, 0x42,
            0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x95, 0x07, 0x81, 0x03,
            0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x16, 0x00, 0x00, 0x26, 0xe8, 0x03, 0x75, 0x10,
            0x95, 0x02, 0x81, 0x02, 0xc0, 0xc0,
        ];
        HidDevice {
            uuid: "touch".into(),
            name: "test".into(),
            descriptor,
            width: 801,
            height: 481,
        }
    }

    fn report(tip: bool, x: u16, y: u16) -> Vec<u8> {
        let mut r = vec![1, u8::from(tip)];
        r.extend_from_slice(&x.to_le_bytes());
        r.extend_from_slice(&y.to_le_bytes());
        r
    }

    #[test]
    fn down_move_up() {
        let device = device();
        let mut tracker = Tracker::default();
        let phases: Vec<_> = [
            report(true, 250, 500),
            report(true, 250, 500),
            report(true, 500, 500),
            report(false, 500, 500),
            report(false, 500, 500),
        ]
        .iter()
        .flat_map(|r| tracker.report(&device, r).unwrap())
        .map(|e| (e.phase, e.x, e.y))
        .collect();
        assert_eq!(
            phases,
            vec![
                (Phase::Down, 200, 240),
                (Phase::Move, 400, 240),
                (Phase::Up, 400, 240)
            ]
        );
    }
}
