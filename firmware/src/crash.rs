//! The last panic's message, kept in RTC memory across the restart the panic
//! causes (`panic_abort`: a panic in any thread restarts the chip), so the
//! wakes after it can log what happened: the serial console is rarely
//! listening when it does.

use std::fmt::Write as _;
use std::ptr::addr_of_mut;

const MAGIC: u32 = 0x5041_4e43; // "PANC"
const LEN: usize = 300;

#[repr(C)]
struct Saved {
    magic: u32,
    /// Wakes since the panic (logged with it).
    wakes: u32,
    len: u32,
    text: [u8; LEN],
}

/// RTC slow memory, not cleared by a restart or deep sleep (lost on power-off).
#[link_section = ".rtc_noinit"]
static mut SAVED: Saved = Saved { magic: 0, wakes: 0, len: 0, text: [0; LEN] };

/// Text into the fixed buffer, cut at its end (no allocation: the panic may be
/// an out-of-memory one).
struct Buf<'a> {
    text: &'a mut [u8; LEN],
    len: usize,
}

impl std::fmt::Write for Buf<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for &b in s.as_bytes() {
            if self.len < LEN {
                self.text[self.len] = b;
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
        // SAFETY: only this hook writes, and a panic ends the program
        let saved = unsafe { &mut *addr_of_mut!(SAVED) };
        let mut buf = Buf { text: &mut saved.text, len: 0 };
        let thread = std::thread::current();
        let _ = write!(buf, "thread {:?}: {info}", thread.name().unwrap_or("?"));
        let len = buf.len;
        saved.len = len as u32;
        saved.wakes = 0;
        saved.magic = MAGIC;
        default(info);
    }));
}

/// The last panic's message and how many wakes ago it was, while RTC memory
/// still holds it (it is counted at each call: call once per wake).
pub fn last() -> Option<(u32, String)> {
    // SAFETY: read and counted once per wake, before any thread starts
    let saved = unsafe { &mut *addr_of_mut!(SAVED) };
    if saved.magic != MAGIC || saved.len as usize > LEN {
        return None;
    }
    let text = String::from_utf8_lossy(&saved.text[..saved.len as usize]).into_owned();
    let wakes = saved.wakes;
    saved.wakes = saved.wakes.saturating_add(1);
    Some((wakes, text))
}
