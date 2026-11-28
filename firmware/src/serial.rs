//! The serial console (UART0, the reTerminal's USB-serial port), for
//! testing and set-up: typed button presses (`green`, `next`, `previous`,
//! `hold green`, `hold next`, `version`; see `buttons::parse_command`) and
//! the settings file (`make settings`, see `settings_upload`).
//!
//! While the device is awake a typed button acts as the real one (its level
//! is held down for a moment, or 10.5 s for a hold); a settings file is
//! checked and stored (it counts from the next wake), and the device does
//! not go to sleep while one is coming. The chip hears nothing in deep
//! sleep: every wake says "serial: ready" at once, and the host waits for it
//! (`tools/console.py`). For tests the host may also reset the chip (a
//! power-on) and type a button within `BOOT_WINDOW`: it is then the one that
//! woke the device.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use esp_idf_svc::nvs::EspDefaultNvsPartition;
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
/// A settings file is coming: no deep sleep yet.
static UPLOADING: AtomicBool = AtomicBool::new(false);
/// Where a settings file is stored, once the wake has opened NVS; a file
/// that came before waits here.
static NVS: Mutex<Option<EspDefaultNvsPartition>> = Mutex::new(None);
static WAITING: Mutex<Option<String>> = Mutex::new(None);
static BOOT: Mutex<Option<Sender<BootEvent>>> = Mutex::new(None);

/// A button typed within the boot window.
pub struct BootEvent(Gesture);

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
    // internal RAM for its stack: it may store settings (flash)
    if let Err(e) = crate::spawn_with_internal_stack("serial", 8 * 1024, read_lines) {
        log::warn!("serial console: {e}");
        return None;
    }
    log::info!("serial: ready");
    rx
}

/// NVS is open: a settings file can be stored (one that came already is
/// stored now, before the wake reads the settings).
pub fn set_nvs(part: &EspDefaultNvsPartition) {
    *NVS.lock().unwrap_or_else(|e| e.into_inner()) = Some(part.clone());
    if let Some(text) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        crate::settings::store_typed(part, &text);
    }
}

/// Before deep sleep: a settings file that is coming may finish (at most 20 s).
pub fn let_upload_finish() {
    let until = Instant::now() + UPLOAD_TIME;
    if UPLOADING.load(Ordering::Relaxed) {
        log::info!("serial: waiting for the settings file before sleeping");
    }
    while UPLOADING.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn store(text: String) {
    match NVS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(part) => crate::settings::store_typed(part, &text),
        None => *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(text),
    }
}

/// The button typed within `BOOT_WINDOW`, if any; afterwards typed buttons
/// act on the buttons.
pub fn boot(rx: Option<Receiver<BootEvent>>) -> Option<Gesture> {
    let rx = rx?;
    log::info!("serial: type a button within {} s (green, next, previous, hold green, hold next)", BOOT_WINDOW.as_secs());
    let got = rx.recv_timeout(BOOT_WINDOW).ok().map(|BootEvent(g)| g);
    IN_BOOT_WINDOW.store(false, Ordering::Relaxed);
    BOOT.lock().unwrap_or_else(|e| e.into_inner()).take();
    got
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
            Event::Started => UPLOADING.store(true, Ordering::Relaxed),
            Event::Data => {}
            Event::Done(Ok(text)) => {
                store(text);
                UPLOADING.store(false, Ordering::Relaxed);
            }
            Event::Done(Err(why)) => {
                log::warn!("serial: settings refused: {why}; the stored ones stay");
                UPLOADING.store(false, Ordering::Relaxed);
            }
        }
        return;
    }
    if let Some(rest) = line.trim().strip_prefix("wifi ") {
        let args: Vec<&str> = rest.split_whitespace().collect();
        crate::portal::radio_command(&args);
        return;
    }
    match parse_command(line) {
        Some(Command::Version) => log::info!("serial: frogterm {}", crate::ota::version()),
        Some(Command::Wifi) => crate::portal::log_radio(),
        Some(Command::Gesture(g)) if in_window => to_boot(BootEvent(g)),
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
