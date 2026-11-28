//! The three top buttons (active low, all can wake the chip from deep sleep).

/// Green button: a stored photo not seen yet, or a new batch once all were
/// seen (and Wi-Fi when needed).
pub const GREEN_GPIO: u32 = 3;
/// Side buttons: browse the stored photos without Wi-Fi. Read on the device
/// with the screen facing you: the right button (next; held 10 s: settings
/// on the home Wi-Fi) is GPIO4, the left one (previous) GPIO5.
pub const PREVIOUS_GPIO: u32 = 5;
pub const NEXT_GPIO: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Update,
    Next,
    Previous,
}

impl Press {
    /// Stored form (0 = no press).
    pub fn code(self) -> u8 {
        match self {
            Press::Update => 1,
            Press::Next => 2,
            Press::Previous => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Press> {
        [Press::Update, Press::Next, Press::Previous].into_iter().find(|p| p.code() == code)
    }
}

/// Every button with its pin, green first.
pub const ALL: [(Press, u32); 3] = [(Press::Update, GREEN_GPIO), (Press::Next, NEXT_GPIO), (Press::Previous, PREVIOUS_GPIO)];

/// New presses while the device is awake, from the buttons' levels (in `ALL`
/// order) polled again and again.
pub struct NewPresses {
    down: [bool; 3],
}

impl NewPresses {
    /// Buttons already down now (e.g. the one that woke the device) are not new presses.
    pub fn new(down: [bool; 3]) -> NewPresses {
        NewPresses { down }
    }

    /// The button that went down since the last poll, if any.
    pub fn poll(&mut self, down: [bool; 3]) -> Option<Press> {
        let new = (0..3).find(|&i| down[i] && !self.down[i]).map(|i| ALL[i].0);
        self.down = down;
        new
    }
}

/// A button held this long: its hold, at once (still held) — green or
/// right: settings mode; left: the boxes on or off.
pub const HOLD_MS: u64 = 10_000;

/// What a button did. Every button acts on release; the one thing that
/// happens while a button is down is a `Hold` (green or right, 10 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// Pressed and let go (before the hold time).
    Press(Press),
    /// Held `HOLD_MS`.
    Hold(Press),
}

/// Presses and holds from the buttons' levels (in `ALL` order), polled
/// again and again with a millisecond clock.
pub struct Holds {
    /// Since when each button is down.
    since: [Option<u64>; 3],
    /// Its gesture already came (a hold): its release does nothing.
    done: [bool; 3],
}

impl Holds {
    /// Buttons down now count as pressed now (the press that woke the chip).
    pub fn new(down: [bool; 3], now_ms: u64) -> Holds {
        Holds { since: down.map(|d| d.then_some(now_ms)), done: [false; 3] }
    }

    /// Buttons down now give nothing, not even when let go (the button
    /// that opened settings mode, still held when the listener starts).
    pub fn ignoring(down: [bool; 3]) -> Holds {
        Holds { since: down.map(|d| d.then_some(0)), done: down }
    }

    /// How long button `i` (in `ALL` order) has been down, while its
    /// gesture has not come yet.
    pub fn held_ms(&self, i: usize, now_ms: u64) -> Option<u64> {
        let since = self.since.get(i).copied().flatten()?;
        (!self.done[i]).then(|| now_ms.saturating_sub(since))
    }

    /// The gesture since the last poll, if any.
    pub fn poll(&mut self, down: [bool; 3], now_ms: u64) -> Option<Gesture> {
        // one gesture per poll; a second button's change waits for the next one
        for (i, &is_down) in down.iter().enumerate() {
            let p = ALL[i].0;
            match (is_down, self.since[i]) {
                (true, None) => self.since[i] = Some(now_ms),
                (true, Some(t)) if !self.done[i] => {
                    let held = now_ms.saturating_sub(t);
                    if held < HOLD_MS {
                        continue;
                    }
                    let gesture = Gesture::Hold(p);
                    self.done[i] = true;
                    return Some(gesture);
                }
                (true, Some(_)) => {}
                (false, Some(_)) => {
                    self.since[i] = None;
                    if !std::mem::take(&mut self.done[i]) {
                        return Some(Gesture::Press(p));
                    }
                }
                (false, None) => {}
            }
        }
        None
    }
}

/// A line typed on the device's serial console (for testing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `green`, `next` / `right`, `previous` / `left`: a press;
    /// `hold green`, `hold next` / `hold right`: a 10-s hold.
    Gesture(Gesture),
    /// `version`: print the firmware's version.
    Version,
    /// `wifi`: print the radio's state (mode, network, channel, power).
    Wifi,
}

/// The command a serial line asks for, if any.
pub fn parse_command(line: &str) -> Option<Command> {
    let button = |w: &str| match w {
        "green" | "update" => Some(Press::Update),
        "next" | "right" => Some(Press::Next),
        "previous" | "prev" | "left" => Some(Press::Previous),
        _ => None,
    };
    let line = line.trim().to_ascii_lowercase();
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        ["version"] => Some(Command::Version),
        ["wifi"] => Some(Command::Wifi),
        [b] => button(b).map(|p| Command::Gesture(Gesture::Press(p))),
        ["hold", b] => button(b).map(|p| Command::Gesture(Gesture::Hold(p))),
        _ => None,
    }
}

/// A sound while a button is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldSound {
    /// The button went down (`beep::PRESS`).
    Down,
    /// Held 5, 6, 7, 8, 9 s (`beep::TICK`).
    Tick,
    /// Held 10 s: its feature starts (`beep::LONG`, 3 s).
    Long,
}

/// The sounds of one held button: a beep when it goes down, one tick per
/// second from 5 s, a long beep at 10 s, then quiet until it is let go.
#[derive(Debug, Default)]
pub struct HoldSounds {
    down: bool,
    /// The last whole second that ticked (0: none yet).
    ticked: u64,
    long: bool,
}

impl HoldSounds {
    pub fn new() -> HoldSounds {
        HoldSounds::default()
    }

    /// The sound now, from how long the button is down (`None`: up).
    pub fn poll(&mut self, held_ms: Option<u64>) -> Option<HoldSound> {
        let Some(ms) = held_ms else {
            *self = HoldSounds::default();
            return None;
        };
        if !self.down {
            self.down = true;
            return Some(HoldSound::Down);
        }
        let secs = ms / 1000;
        if ms >= HOLD_MS {
            return (!std::mem::replace(&mut self.long, true)).then_some(HoldSound::Long);
        }
        if secs >= 5 && secs > self.ticked {
            self.ticked = secs;
            return Some(HoldSound::Tick);
        }
        None
    }
}

/// Which button woke the chip, from the ext1 wake-up GPIO mask.
pub fn press_from_pins(mask: u64) -> Option<Press> {
    let pressed = |gpio: u32| mask & (1 << gpio) != 0;
    if pressed(GREEN_GPIO) {
        Some(Press::Update)
    } else if pressed(NEXT_GPIO) {
        Some(Press::Next)
    } else if pressed(PREVIOUS_GPIO) {
        Some(Press::Previous)
    } else {
        None
    }
}

/// Slot to show when browsing `count` stored photos from `current`, wrapping around.
pub fn browse(current: u8, count: u8, press: Press) -> Option<u8> {
    if count == 0 {
        return None;
    }
    let current = if current < count { current } else { count - 1 };
    match press {
        Press::Next => Some((current + 1) % count),
        Press::Previous => Some((current + count - 1) % count),
        Press::Update => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_pin_tells_the_button() {
        // read on the owner's device (screen facing you): right is GPIO4
        assert_eq!(press_from_pins(1 << 4), Some(Press::Next), "the right button");
        assert_eq!(press_from_pins(1 << 5), Some(Press::Previous), "the left button");
        assert_eq!(press_from_pins(1 << GREEN_GPIO), Some(Press::Update));
        assert_eq!(press_from_pins(1 << NEXT_GPIO), Some(Press::Next));
        assert_eq!(press_from_pins(1 << PREVIOUS_GPIO), Some(Press::Previous));
        assert_eq!(press_from_pins(0), None);
        // two at once: the green button wins
        assert_eq!(press_from_pins(1 << GREEN_GPIO | 1 << NEXT_GPIO), Some(Press::Update));
    }

    #[test]
    fn only_a_button_going_down_is_a_new_press() {
        let mut p = NewPresses::new([true, false, false]);
        assert_eq!(p.poll([true, false, false]), None, "the press that woke the device is not new");
        assert_eq!(p.poll([false, false, false]), None, "letting go is no press");
        assert_eq!(p.poll([false, true, false]), Some(Press::Next));
        assert_eq!(p.poll([false, true, false]), None, "held, not pressed again");
        assert_eq!(p.poll([true, true, true]), Some(Press::Update));
        assert_eq!(p.poll([false, false, false]), None);
        assert_eq!(p.poll([false, false, true]), Some(Press::Previous));
    }

    #[test]
    fn press_codes_round_trip() {
        for p in [Press::Update, Press::Next, Press::Previous] {
            assert_ne!(p.code(), 0);
            assert_eq!(Press::from_code(p.code()), Some(p));
        }
        assert_eq!(Press::from_code(0), None);
    }

    #[test]
    fn browsing_wraps_around_the_stored_photos() {
        assert_eq!(browse(3, 10, Press::Next), Some(4));
        assert_eq!(browse(9, 10, Press::Next), Some(0));
        assert_eq!(browse(3, 10, Press::Previous), Some(2));
        assert_eq!(browse(0, 10, Press::Previous), Some(9));
        assert_eq!(browse(0, 0, Press::Next), None, "nothing stored");
        assert_eq!(browse(15, 10, Press::Next), Some(0), "stale index after a smaller batch");
        assert_eq!(browse(4, 10, Press::Update), None, "not a browse button");
    }

    /// Levels in `ALL` order: green, next (right), previous (left).
    const NONE: [bool; 3] = [false, false, false];
    const GREEN: [bool; 3] = [true, false, false];
    const RIGHT: [bool; 3] = [false, true, false];
    const LEFT: [bool; 3] = [false, false, true];

    #[test]
    fn a_press_counts_on_release() {
        let mut h = Holds::new(NONE, 0);
        assert_eq!(h.poll(RIGHT, 100), None, "nothing while down");
        assert_eq!(h.poll(RIGHT, 3000), None);
        assert_eq!(h.poll(NONE, 3020), Some(Gesture::Press(Press::Next)));
        assert_eq!(h.poll(NONE, 3040), None, "once");
        assert_eq!(h.poll(GREEN, 4000), None);
        assert_eq!(h.poll(NONE, 4000 + HOLD_MS - 1), Some(Gesture::Press(Press::Update)), "just short of the hold");
    }

    #[test]
    fn green_or_right_held_10_s_is_a_hold_at_once() {
        for (levels, p) in [(GREEN, Press::Update), (RIGHT, Press::Next)] {
            let mut h = Holds::new(NONE, 0);
            assert_eq!(h.poll(levels, 1000), None);
            assert_eq!(h.poll(levels, 1000 + HOLD_MS - 1), None);
            assert_eq!(h.poll(levels, 1000 + HOLD_MS), Some(Gesture::Hold(p)), "still down");
        }
        assert_eq!(HOLD_MS, 10_000);
    }

    #[test]
    fn the_release_after_a_hold_does_nothing() {
        let mut h = Holds::new(NONE, 0);
        h.poll(GREEN, 0);
        assert_eq!(h.poll(GREEN, HOLD_MS), Some(Gesture::Hold(Press::Update)));
        assert_eq!(h.poll(GREEN, HOLD_MS + 5000), None, "not again");
        assert_eq!(h.poll(NONE, HOLD_MS + 6000), None, "the release does nothing");
        assert_eq!(h.poll(GREEN, HOLD_MS + 7000), None);
        assert_eq!(h.poll(NONE, HOLD_MS + 7100), Some(Gesture::Press(Press::Update)), "the next press is a press again");
    }

    #[test]
    fn left_held_10_s_is_a_hold_too() {
        let mut h = Holds::new(NONE, 0);
        h.poll(LEFT, 0);
        assert_eq!(h.poll(LEFT, HOLD_MS - 1), None);
        assert_eq!(h.poll(LEFT, HOLD_MS), Some(Gesture::Hold(Press::Previous)), "the boxes on/off");
        assert_eq!(h.poll(NONE, HOLD_MS + 500), None, "the release after it does nothing");
    }

    #[test]
    fn the_waking_button_is_pressed_from_the_start() {
        let mut h = Holds::new(GREEN, 500);
        assert_eq!(h.poll(GREEN, 600), None);
        assert_eq!(h.poll(NONE, 700), Some(Gesture::Press(Press::Update)));
        let mut h = Holds::new(RIGHT, 500);
        assert_eq!(h.poll(RIGHT, 500 + HOLD_MS), Some(Gesture::Hold(Press::Next)));
    }

    #[test]
    fn a_button_down_at_the_start_is_ignored_until_let_go() {
        let mut h = Holds::ignoring(GREEN);
        assert_eq!(h.poll(GREEN, 0), None);
        assert_eq!(h.poll(GREEN, HOLD_MS * 2), None, "no hold either");
        assert_eq!(h.poll(NONE, HOLD_MS * 2 + 10), None, "its release does nothing");
        h.poll(GREEN, HOLD_MS * 3);
        assert_eq!(h.poll(NONE, HOLD_MS * 3 + 100), Some(Gesture::Press(Press::Update)), "the next press counts");
        let mut h = Holds::ignoring(NONE);
        h.poll(RIGHT, 0);
        assert_eq!(h.poll(RIGHT, HOLD_MS), Some(Gesture::Hold(Press::Next)));
    }

    #[test]
    fn serial_commands_name_a_press_or_a_hold() {
        assert_eq!(parse_command("green"), Some(Command::Gesture(Gesture::Press(Press::Update))));
        assert_eq!(parse_command(" Next\r"), Some(Command::Gesture(Gesture::Press(Press::Next))));
        assert_eq!(parse_command("right"), Some(Command::Gesture(Gesture::Press(Press::Next))));
        assert_eq!(parse_command("left"), Some(Command::Gesture(Gesture::Press(Press::Previous))));
        assert_eq!(parse_command("previous"), Some(Command::Gesture(Gesture::Press(Press::Previous))));
        assert_eq!(parse_command("hold green"), Some(Command::Gesture(Gesture::Hold(Press::Update))));
        assert_eq!(parse_command("hold  right"), Some(Command::Gesture(Gesture::Hold(Press::Next))));
        assert_eq!(parse_command("hold left"), Some(Command::Gesture(Gesture::Hold(Press::Previous))));
        assert_eq!(parse_command("version"), Some(Command::Version));
        assert_eq!(parse_command("wifi"), Some(Command::Wifi));
        assert_eq!(parse_command(""), None);
        assert_eq!(parse_command("blue"), None);
    }

    #[test]
    fn a_held_button_beeps_at_once_ticks_from_5_s_and_beeps_long_at_10_s() {
        let mut s = HoldSounds::new();
        assert_eq!(s.poll(None), None, "nothing down");
        assert_eq!(s.poll(Some(0)), Some(HoldSound::Down), "a beep when pressed");
        assert_eq!(s.poll(Some(100)), None);
        assert_eq!(s.poll(Some(4999)), None, "quiet until 5 s");
        let mut ticks = 0;
        for ms in (5000..10_000).step_by(100) {
            match s.poll(Some(ms)) {
                Some(HoldSound::Tick) => ticks += 1,
                None => {}
                other => panic!("{other:?} at {ms}"),
            }
        }
        assert_eq!(ticks, 5, "one per second: 5, 6, 7, 8, 9 s");
        assert_eq!(s.poll(Some(10_000)), Some(HoldSound::Long), "the feature starts");
        assert_eq!(s.poll(Some(15_000)), None, "then quiet");
        assert_eq!(s.poll(None), None, "let go");
        assert_eq!(s.poll(Some(0)), Some(HoldSound::Down), "the next press beeps again");
    }

    #[test]
    fn a_hold_knows_how_long_each_button_is_down() {
        let mut h = Holds::new(NONE, 0);
        h.poll(GREEN, 1000);
        assert_eq!(h.held_ms(0, 4000), Some(3000));
        assert_eq!(h.held_ms(1, 4000), None, "right is up");
        h.poll(GREEN, 1000 + HOLD_MS);
        assert_eq!(h.held_ms(0, 1000 + HOLD_MS + 5), None, "its hold came: done");
    }

    #[test]
    fn two_buttons_let_go_together_both_count() {
        let mut h = Holds::new(NONE, 0);
        h.poll([true, true, false], 0);
        let a = h.poll(NONE, 100);
        let b = h.poll(NONE, 120);
        assert_eq!((a, b), (Some(Gesture::Press(Press::Update)), Some(Gesture::Press(Press::Next))));
    }
}
