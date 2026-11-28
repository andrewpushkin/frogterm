//! The serial console (UART0, the reTerminal's USB-serial port), for
//! testing and set-up: typed button presses (`green`, `next`, `previous`,
//! `hold green`, `hold next`, `version`; see `buttons::parse_command`) and
//! the settings file (`make settings`, see `settings_upload`).
//!
//! While the device is awake a typed button acts as the real one (its level
//! is held down for a moment, or 10.5 s for a hold). The chip hears nothing
//! in deep sleep, so the host resets it (a power-on) and types within
//! `BOOT_WINDOW` of the start: a button there is the one that woke the
//! device, a settings file is checked and stored before the wake reads its
//! settings (`tools/console.py`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use esp_idf_svc::sys;
use frogterm_core::buttons::{self, parse_command, Command, Gesture};
use frogterm_core::settings_upload::{Event, Upload};

/// After a power-on, a command typed this soon counts for this wake.
pub const BOOT_WINDOW: Duration = Duration::from_secs(3);
/// A settings file that has begun may take this long to arrive.
const UPLOAD_TIME: Duration = Duration::from_secs(15);
/// How long a typed press holds the button down.
const PRESS_MS: u32 = 150;
/// A typed hold: past the 10-s mark.
const HOLD_MS: u32 = buttons::HOLD_MS as u32 + 500;
const UART: sys::uart_port_t = 0;
/// Longer lines are cut (a settings data line is ~110 characters).
const MAX_LINE: usize = 160;

/// Until when (milliseconds since boot, wrapping) each button (in
/// `buttons::ALL` order) is held down by a command.
static DOWN_UNTIL: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
/// Commands go to `boot` instead of the buttons.
static IN_BOOT_WINDOW: AtomicBool = AtomicBool::new(false);
static BOOT: Mutex<Option<Sender<BootEvent>>> = Mutex::new(None);

/// What came within the boot window.
pub enum BootEvent {
    Gesture(Gesture),
    UploadStarted,
    Settings(String),
    /// A settings file that cannot be used (the reason is logged).
    Refused,
}

/// What was typed right after a power-on.
#[derive(Default)]
pub struct Boot {
    /// The button that counts as the one that woke the device.
    pub gesture: Option<Gesture>,
    /// A settings file to check and store (`make settings`).
    pub settings: Option<String>,
}

fn now_ms() -> u32 {
    crate::sleep::ms() as u32
}

/// The buttons a command holds down now.
pub fn simulated() -> [bool; 3] {
    let now = now_ms();
    DOWN_UNTIL.each_ref().map(|t| (t.load(Ordering::Relaxed).wrapping_sub(now) as i32) > 0)
}

/// Starts reading the console. With `boot_window`, the receiver gets what
/// comes within `BOOT_WINDOW` (see `boot`).
pub fn start(boot_window: bool) -> Option<Receiver<BootEvent>> {
    // SAFETY: plain ESP-IDF calls on UART0, the console; the log then goes
    // through the same driver
    let installed = unsafe {
        sys::uart_driver_install(UART, 1024, 0, 0, std::ptr::null_mut(), 0) == sys::ESP_OK && {
            sys::uart_vfs_dev_use_driver(UART as i32);
            true
        }
    };
    if !installed {
        log::warn!("serial console: no UART driver, commands off");
        return None;
    }
    let rx = boot_window.then(|| {
        let (tx, rx) = mpsc::channel();
        *BOOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        IN_BOOT_WINDOW.store(true, Ordering::Relaxed);
        rx
    });
    let spawned = std::thread::Builder::new().name("serial".into()).stack_size(6144).spawn(read_lines);
    if let Err(e) = spawned {
        log::warn!("serial console: {e}");
        return None;
    }
    rx
}

/// What is typed within `BOOT_WINDOW` (longer while a settings file
/// arrives); afterwards typed buttons act on the buttons.
pub fn boot(rx: Option<Receiver<BootEvent>>) -> Boot {
    let mut boot = Boot::default();
    let Some(rx) = rx else { return boot };
    log::info!("serial: type a button within {} s (green, next, previous, hold green, hold next)", BOOT_WINDOW.as_secs());
    let mut until = Instant::now() + BOOT_WINDOW;
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(BootEvent::UploadStarted) => {
                until = Instant::now() + UPLOAD_TIME;
                continue;
            }
            Ok(BootEvent::Gesture(g)) => boot.gesture = Some(g),
            Ok(BootEvent::Settings(text)) => boot.settings = Some(text),
            Ok(BootEvent::Refused) | Err(_) => {}
        }
        break;
    }
    IN_BOOT_WINDOW.store(false, Ordering::Relaxed);
    BOOT.lock().unwrap_or_else(|e| e.into_inner()).take();
    boot
}

fn to_boot(event: BootEvent) {
    if let Some(tx) = BOOT.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(event);
    }
}

fn read_lines() {
    let mut line = Vec::new();
    let mut buf = [0u8; 128];
    let mut upload = Upload::new();
    loop {
        // SAFETY: reads into our buffer, waiting at most 100 ms
        let n = unsafe { sys::uart_read_bytes(UART, buf.as_mut_ptr().cast(), buf.len() as u32, 100) };
        for &b in buf.iter().take(n.max(0) as usize) {
            match b {
                b'\n' | b'\r' => {
                    if !line.is_empty() {
                        act(&String::from_utf8_lossy(&line), &mut upload);
                        line.clear();
                    }
                }
                _ if line.len() < MAX_LINE => line.push(b),
                _ => {}
            }
        }
    }
}

fn act(line: &str, upload: &mut Upload) {
    let in_window = IN_BOOT_WINDOW.load(Ordering::Relaxed);
    if let Some(event) = upload.line(line) {
        match event {
            _ if !in_window => log::warn!("serial: settings are taken only right after a reset (make settings)"),
            Event::Started => to_boot(BootEvent::UploadStarted),
            Event::Data => {}
            Event::Done(Ok(text)) => to_boot(BootEvent::Settings(text)),
            Event::Done(Err(why)) => {
                log::warn!("serial: settings refused: {why}; the stored ones stay");
                to_boot(BootEvent::Refused);
            }
        }
        return;
    }
    match parse_command(line) {
        Some(Command::Version) => log::info!("serial: frogterm {}", crate::ota::version()),
        Some(Command::Gesture(g)) if in_window => to_boot(BootEvent::Gesture(g)),
        Some(Command::Gesture(g)) => {
            let (Gesture::Press(p) | Gesture::Hold(p)) = g;
            let ms = if matches!(g, Gesture::Hold(_)) { HOLD_MS } else { PRESS_MS };
            if let Some(i) = buttons::ALL.iter().position(|(q, _)| *q == p) {
                log::info!("serial: {g:?}");
                DOWN_UNTIL[i].store(now_ms().wrapping_add(ms), Ordering::Relaxed);
            }
        }
        None => log::warn!("serial: unknown command {line:?} (green, next, previous, hold green, hold next, version)"),
    }
}
