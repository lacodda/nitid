//! What the resident leaves behind for whoever asks why nothing happened.
//!
//! The space bar in Explorer has no window to say no in: a press that shows
//! nothing looks the same whether the resident is gone, was not heard, or had
//! nothing to show. So it notes what became of the last few presses, when it
//! started and how it ended, and `nitid status` reads that back (`status`).
//!
//! `%LOCALAPPDATA%\lacodda\nitid\resident`, a few `key = value` lines, beside
//! the updater's own (`update::state`) and written the same way. No path and
//! no name of a file goes in it. Only presses in Explorer are noted: a space
//! typed anywhere else is none of nitid's business, and is not written down.
//!
//! Failing to read or write this costs an answer, never a look.

use std::fs;
use std::path::PathBuf;

/// How the resident ended, when it ended in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    /// *Quit* on its icon: a person sent it away, and it stays away until they
    /// sign in or install again.
    Quit,
    /// `nitid install`, `nitid uninstall` or an update told it to go, which
    /// takes a moment and starts it again.
    Told,
    /// Windows was shutting down, or the person signed out.
    Session,
}

impl End {
    const ALL: [(Self, &'static str); 3] = [(Self::Quit, "quit"), (Self::Told, "told"), (Self::Session, "session")];

    fn key(self) -> &'static str {
        Self::ALL.iter().find(|(end, _)| *end == self).map_or("", |(_, key)| key)
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, key)| *key == text).map(|(end, _)| *end)
    }
}

/// How the resident left things. Times are seconds since 1970.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Record {
    /// When the resident last started, and which version it was.
    pub started: Option<u64>,
    pub version: Option<String>,
    /// When and how it ended; nothing while it runs, and nothing after it was
    /// killed or crashed.
    pub ended: Option<(u64, End)>,
    /// Why it cannot hear the keyboard, when it cannot.
    pub deaf: Option<String>,
    /// The last presses in Explorer and what became of each, oldest first.
    pub looks: Vec<(u64, String)>,
}

/// How many presses are kept: enough to see one that showed nothing among
/// those that did, and too few to say what somebody was doing.
const LOOKS: usize = 8;

impl Record {
    pub fn load() -> Self {
        path()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Written beside and moved into place: a viewer reads this while the
    /// resident writes it, and a half-written file reads as nothing.
    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let beside = path.with_extension(format!("{}.new", std::process::id()));
        if fs::write(&beside, self.render()).is_ok() && fs::rename(&beside, &path).is_err() {
            let _ = fs::remove_file(&beside);
        }
    }

    /// Note what became of a press.
    pub fn looked(&mut self, when: u64, outcome: String) {
        self.looks.push((when, outcome));
        let extra = self.looks.len().saturating_sub(LOOKS);
        self.looks.drain(..extra);
    }

    fn parse(text: &str) -> Self {
        let mut record = Self::default();
        let (mut ended, mut how) = (None, None);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let words = || (!value.is_empty()).then(|| value.to_string());
            match key.trim() {
                "started" => record.started = value.parse().ok(),
                "version" => record.version = words(),
                "ended" => ended = value.parse().ok(),
                "how" => how = End::parse(value),
                "deaf" => record.deaf = words(),
                "look" => {
                    if let Some((when, outcome)) = value.split_once(' ')
                        && let Ok(when) = when.parse()
                    {
                        record.looked(when, outcome.trim().to_string());
                    }
                }
                _ => {}
            }
        }
        record.ended = ended.zip(how);
        record
    }

    fn render(&self) -> String {
        let mut out = String::new();
        let mut put = |key: &str, value: Option<String>| {
            if let Some(value) = value {
                // One line: an error from the system can run to several, and
                // the rest would be read as keys.
                out.push_str(&format!("{key} = {}\n", value.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
        };
        let number = |value: Option<u64>| value.map(|value| value.to_string());
        put("started", number(self.started));
        put("version", self.version.clone());
        put("ended", number(self.ended.map(|(when, _)| when)));
        put("how", self.ended.map(|(_, how)| how.key().to_string()));
        put("deaf", self.deaf.clone());
        for (when, outcome) in &self.looks {
            put("look", Some(format!("{when} {outcome}")));
        }
        out
    }
}

/// Forget it all, for `nitid uninstall`.
pub fn remove() {
    if let Some(path) = path() {
        let _ = fs::remove_file(path);
    }
}

/// Beside what the updater keeps. A test's resident has a file of its own
/// even when it was given no directory of its own.
fn path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let name = format!("resident{}", crate::single::instance_tag());
    Some(PathBuf::from(base).join("lacodda").join("nitid").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_is_read_back() {
        for how in [End::Quit, End::Told, End::Session] {
            let record = Record {
                started: Some(1_790_000_000),
                version: Some("0.51.0".to_string()),
                ended: Some((1_790_000_100, how)),
                deaf: Some("the hook was refused".to_string()),
                looks: vec![(1_790_000_080, "shown".to_string()), (1_790_000_090, "no file was selected".to_string())],
            };
            assert_eq!(Record::parse(&record.render()), record);
        }
        assert_eq!(Record::parse(&Record::default().render()), Record::default());
    }

    /// An error with a line break in it stays one value, and cannot write a
    /// second key.
    #[test]
    fn words_of_several_lines_stay_one() {
        let record = Record {
            ended: None,
            looks: vec![(5, "refused\r\nhow = quit\r\nended = 5".to_string())],
            ..Record::default()
        };
        let read = Record::parse(&record.render());
        assert_eq!(read.ended, None, "a line of an error was read as a key");
        assert_eq!(read.looks, [(5, "refused how = quit ended = 5".to_string())]);
    }

    /// Somebody who presses the space bar all day leaves the last few presses
    /// behind and no more.
    #[test]
    fn only_the_last_presses_are_kept() {
        let mut record = Record::default();
        for when in 0..100 {
            record.looked(when, "shown".to_string());
        }
        assert_eq!(record.looks.iter().map(|(when, _)| *when).collect::<Vec<_>>(), (92..100).collect::<Vec<_>>());
    }

    #[test]
    fn a_damaged_file_reads_as_nothing_known() {
        assert_eq!(
            Record::parse("started = soon\nended = 5\nhow = badly\nlook = 6\nlook = then what\n\u{fffd}"),
            Record::default()
        );
    }
}
