//! The settings file sent over the serial console (`make settings`), in
//! lines short enough for it: `settings begin`, `settings data <hex>`…,
//! `settings end <bytes>`. The device checks the text before it keeps it.

use anyhow::{bail, Result};

/// Larger settings files are refused (the settings page has the same limit).
pub const MAX_TEXT: usize = 16 * 1024;
/// Bytes per `settings data` line (96 hex digits: the line stays short).
pub const CHUNK: usize = 48;

/// What a serial line did to the upload.
#[derive(Debug, PartialEq)]
pub enum Event {
    Started,
    /// More of the file came.
    Data,
    /// The whole file, or why it is refused.
    Done(Result<String, String>),
}

/// Collects one upload.
#[derive(Default)]
pub struct Upload {
    bytes: Option<Vec<u8>>,
}

impl Upload {
    pub fn new() -> Upload {
        Upload::default()
    }

    /// `None` if `line` is not a `settings` line.
    pub fn line(&mut self, line: &str) -> Option<Event> {
        let rest = line.trim().strip_prefix("settings ")?;
        let (word, arg) = rest.split_once(' ').map_or((rest, ""), |(w, a)| (w, a.trim()));
        Some(match word {
            "begin" => {
                self.bytes = Some(Vec::new());
                Event::Started
            }
            "data" => match (self.bytes.as_mut(), unhex(arg)) {
                (None, _) => Event::Done(Err("settings data without settings begin".into())),
                (Some(_), Err(e)) => self.fail(e.to_string()),
                (Some(b), Ok(more)) if b.len() + more.len() > MAX_TEXT => {
                    let e = format!("the settings file is larger than {} KB", MAX_TEXT / 1024);
                    self.fail(e)
                }
                (Some(b), Ok(more)) => {
                    b.extend(more);
                    Event::Data
                }
            },
            "end" => {
                let Some(bytes) = self.bytes.take() else { return Some(Event::Done(Err("settings end without settings begin".into()))) };
                Event::Done(match arg.parse::<usize>() {
                    Ok(n) if n == bytes.len() => String::from_utf8(bytes).map_err(|_| "the settings file is not UTF-8 text".to_string()),
                    _ => Err(format!("the settings file was cut off ({} of {arg} bytes)", bytes.len())),
                })
            }
            _ => return None,
        })
    }

    fn fail(&mut self, why: String) -> Event {
        self.bytes = None;
        Event::Done(Err(why))
    }
}

/// The lines that send `text` (what `tools/console.py settings` writes).
pub fn lines(text: &str) -> Vec<String> {
    let mut out = vec!["settings begin".to_string()];
    for chunk in text.as_bytes().chunks(CHUNK) {
        out.push(format!("settings data {}", chunk.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    out.push(format!("settings end {}", text.len()));
    out
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        bail!("settings data: an odd number of hex digits");
    }
    (0..s.len())
        .step_by(2)
        .map(|i| match s.get(i..i + 2).map(|h| u8::from_str_radix(h, 16)) {
            Some(Ok(b)) => Ok(b),
            _ => bail!("settings data: not hex"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(text: &str) -> Vec<Event> {
        let mut u = Upload::new();
        lines(text).iter().filter_map(|l| u.line(l)).collect()
    }

    #[test]
    fn a_file_comes_through_whole() {
        let text = "# mine\ncity = \"תל אביב\"\n".repeat(20);
        let events = send(&text);
        assert_eq!(events.first(), Some(&Event::Started));
        assert_eq!(events.last(), Some(&Event::Done(Ok(text.clone()))));
        assert!(lines(&text).iter().all(|l| l.len() <= 120), "short lines");
    }

    #[test]
    fn other_lines_are_not_the_uploads() {
        let mut u = Upload::new();
        assert_eq!(u.line("green"), None);
        assert_eq!(u.line("settingsx"), None);
        assert_eq!(u.line("settings what"), None);
    }

    #[test]
    fn a_cut_or_broken_upload_is_refused() {
        let text = "city = \"Haifa\"\n".repeat(10);
        let mut l = lines(&text);
        l.remove(2);
        let mut u = Upload::new();
        let last = l.iter().filter_map(|x| u.line(x)).last().unwrap();
        assert!(matches!(last, Event::Done(Err(e)) if e.contains("cut off")));
        let mut u = Upload::new();
        u.line("settings begin");
        assert!(matches!(u.line("settings data 4g"), Some(Event::Done(Err(_)))));
        assert!(matches!(u.line("settings end 0"), Some(Event::Done(Err(e))) if e.contains("without")), "and the upload is over");
        let mut u = Upload::new();
        assert!(matches!(u.line("settings data 41"), Some(Event::Done(Err(_)))), "no begin");
        let mut u = Upload::new();
        u.line("settings begin");
        u.line("settings data ff");
        assert!(matches!(u.line("settings end 1"), Some(Event::Done(Err(e))) if e.contains("UTF-8")));
    }

    #[test]
    fn a_huge_file_is_refused() {
        let events = send(&"x".repeat(MAX_TEXT + 1));
        assert!(events.iter().any(|e| matches!(e, Event::Done(Err(e)) if e.contains("larger"))));
    }
}
