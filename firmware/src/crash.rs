//! The last panic's message, kept in RTC memory across the restart the panic
//! causes (`panic_abort`: a panic in any thread restarts the chip), so the
//! wakes after it can log what happened: the serial console is rarely
//! listening when it does.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed};

const MAGIC: u32 = 0x5041_4e43; // "PANC"
const LEN: usize = 300;

// RTC slow memory, not cleared by a restart or deep sleep (lost on power-off);
// atomics, so no `unsafe`, with plain loads and stores only (no
// read-modify-write instructions on this memory)
#[link_section = ".rtc_noinit"]
static SAVED_MAGIC: AtomicU32 = AtomicU32::new(0);
/// Wakes since the panic (logged with it).
#[link_section = ".rtc_noinit"]
static SAVED_WAKES: AtomicU32 = AtomicU32::new(0);
#[link_section = ".rtc_noinit"]
static SAVED_LEN: AtomicU32 = AtomicU32::new(0);
#[link_section = ".rtc_noinit"]
static SAVED_TEXT: [AtomicU8; LEN] = [const { AtomicU8::new(0) }; LEN];

/// Text into `SAVED_TEXT`, cut at its end (no allocation: the panic may be an
/// out-of-memory one).
struct Buf {
    len: usize,
}

impl std::fmt::Write for Buf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for &b in s.as_bytes() {
            if let Some(slot) = SAVED_TEXT.get(self.len) {
                slot.store(b, Relaxed);
                self.len += 1;
            }
        }
        Ok(())
    }
}

/// Saves every panic's thread, place and message before the default hook
/// prints it and the chip restarts.
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut buf = Buf { len: 0 };
        let thread = std::thread::current();
        let _ = write!(buf, "thread {:?}: {info}", thread.name().unwrap_or("?"));
        SAVED_LEN.store(buf.len as u32, Relaxed);
        SAVED_WAKES.store(0, Relaxed);
        SAVED_MAGIC.store(MAGIC, Relaxed);
        default(info);
    }));
}

/// The last panic's message and how many wakes ago it was, while RTC memory
/// still holds it (it is counted at each call: call once per wake).
pub fn last() -> Option<(u32, String)> {
    let len = SAVED_LEN.load(Relaxed) as usize;
    if SAVED_MAGIC.load(Relaxed) != MAGIC || len > LEN {
        return None;
    }
    let bytes: Vec<u8> = SAVED_TEXT[..len].iter().map(|b| b.load(Relaxed)).collect();
    let wakes = SAVED_WAKES.load(Relaxed);
    SAVED_WAKES.store(wakes.saturating_add(1), Relaxed);
    Some((wakes, String::from_utf8_lossy(&bytes).into_owned()))
}
