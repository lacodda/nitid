//! Writing a settings file that is not only ours.
//!
//! The files are lists of `key = value` lines, meant to be read and repaired by
//! hand (ADR 0022), and a viewer that is open is not the only one to write
//! them: a person edits one, a second viewer closes, an older or a newer
//! version runs. Written whole from what one process holds, everything that
//! happened in between is lost.
//!
//! So only the lines this process changed are written. Which those are is seen
//! by comparing what it would have written when it read the file with what it
//! would write now; every other line stays as it stands in the file, whatever
//! it says and whoever wrote it - comments, keys of another version, and
//! values this one does not understand (ADR 0064).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use anyhow::Result;

/// Bring the file at `path` from `before` to `now`, both the settings as this
/// version writes them.
///
/// `always` holds the lines of a file with nothing set: a key among them that
/// the file has no line for is added, so that whoever opens it sees what there
/// is to set.
pub fn update(path: &Path, always: &str, before: &str, now: &str) -> Result<()> {
    let there = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        // Not text, or not to be read at the moment. Whatever it is, writing
        // over it would be the end of it.
        Err(error) => return Err(error.into()),
    };
    let text = merged(&there, always, before, now);
    if text == there {
        return Ok(());
    }
    crate::whole::replace(path, text.as_bytes())
}

fn merged(there: &str, always: &str, before: &str, now: &str) -> String {
    if there.trim().is_empty() {
        return now.to_string();
    }
    let (always, before, now_by_key) = (by_key(always), by_key(before), by_key(now));
    let unchanged = |key: &str| before.get(key) == now_by_key.get(key);

    let mut out = String::new();
    let mut settled = BTreeSet::new();
    for line in there.trim_start_matches('\u{feff}').lines() {
        match setting(line) {
            Some((key, _)) if !unchanged(key) => {
                // Written once, where it first stood: of two lines with one
                // key the last is the one that counts, and would undo this.
                if settled.insert(key)
                    && let Some(value) = now_by_key.get(key)
                {
                    out.push_str(&format!("{key} = {value}\n"));
                }
            }
            seen => {
                settled.extend(seen.map(|(key, _)| key));
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for (key, value) in now.lines().filter_map(setting) {
        // A line taken out by hand while the viewer was open stays out, if it
        // is one a file can be without.
        if !settled.contains(key) && (!unchanged(key) || always.contains_key(key)) {
            out.push_str(&format!("{key} = {value}\n"));
        }
    }
    out
}

/// The key and the value of a line, if it sets anything.
pub fn setting(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

fn by_key(text: &str) -> BTreeMap<&str, &str> {
    text.lines().filter_map(setting).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALWAYS: &str = "# settings\nwheel = zoom\nunits = percent\n";

    /// The lines somebody else is answerable for stay to the letter.
    #[test]
    fn only_the_lines_that_changed_are_written() {
        let there = "# mine, do not touch\n\nwheel=step\n  units = furlongs\nlater_setting = 7\nnot a setting\n";
        // This version reads `furlongs` as its default, and then the wheel is
        // changed in the dialog.
        let before = "# settings\nwheel = step\nunits = percent\n";
        let now = "# settings\nwheel = zoom\nunits = percent\n";
        assert_eq!(
            merged(there, ALWAYS, before, now),
            "# mine, do not touch\n\nwheel = zoom\n  units = furlongs\nlater_setting = 7\nnot a setting\n"
        );
        // Nothing changed here, whatever changed there.
        assert_eq!(merged(there, ALWAYS, before, before), there);
    }

    /// Two viewers are open, and each has changed something of its own.
    #[test]
    fn the_last_viewer_to_close_does_not_undo_the_first() {
        let read = "wheel = zoom\nunits = percent\n";
        let first = merged(read, ALWAYS, read, "wheel = step\nunits = percent\n");
        let second = merged(&first, ALWAYS, read, "wheel = zoom\nunits = channels\n");
        assert_eq!(second, "wheel = step\nunits = channels\n");
    }

    #[test]
    fn a_setting_that_was_cleared_is_gone_and_one_taken_out_by_hand_stays_out() {
        let read = "wheel = zoom\nunits = percent\nfolder_1 = C:\\keep\nfolder_2 = C:\\maybe\n";
        // The first is cleared in the dialog, the second is gone from the file.
        let there = "wheel = zoom\nunits = percent\nfolder_1 = C:\\keep\n";
        let now = "wheel = zoom\nunits = percent\nfolder_2 = C:\\maybe\n";
        assert_eq!(merged(there, ALWAYS, read, now), "wheel = zoom\nunits = percent\n");
    }

    /// A version that has more to set shows it in a file from before.
    #[test]
    fn a_key_the_file_has_no_line_for_is_added() {
        let there = "# kept\nwheel = step\n";
        let read = "# settings\nwheel = step\nunits = percent\n";
        assert_eq!(merged(there, ALWAYS, read, read), "# kept\nwheel = step\nunits = percent\n");
        assert_eq!(merged("", ALWAYS, ALWAYS, ALWAYS), ALWAYS);
    }

    /// Of a key written twice the last counts, so a change has to reach both.
    #[test]
    fn a_key_that_stands_twice_is_changed_once_and_for_all() {
        let there = "wheel = zoom\nunits = percent\nwheel = step\n";
        let before = "wheel = step\nunits = percent\n";
        let now = "wheel = drag\nunits = percent\n";
        assert_eq!(merged(there, ALWAYS, before, now), "wheel = drag\nunits = percent\n");
    }

    /// The mark some editors put at the start is not a part of the first key.
    #[test]
    fn a_byte_order_mark_is_not_a_part_of_the_first_key() {
        let there = "\u{feff}wheel = step\nunits = percent\n";
        let before = "wheel = step\nunits = percent\n";
        assert_eq!(
            merged(there, ALWAYS, before, "wheel = zoom\nunits = percent\n"),
            "wheel = zoom\nunits = percent\n"
        );
    }

    #[test]
    fn a_file_that_is_not_text_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.conf");
        fs::write(&path, [0xFF, 0xFE, b'w', 0]).unwrap();
        assert!(update(&path, ALWAYS, ALWAYS, "wheel = step\n").is_err());
        assert_eq!(fs::read(&path).unwrap(), [0xFF, 0xFE, b'w', 0]);

        // And one that is, is replaced with nothing left beside it.
        fs::write(&path, "wheel = zoom\n").unwrap();
        update(&path, ALWAYS, ALWAYS, "wheel = step\nunits = percent\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "wheel = step\nunits = percent\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
