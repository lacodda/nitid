//! Whether nitid is in the background, and why not.
//!
//! One set of facts, read three times: `nitid status` prints it, *Settings >
//! Updates* says it in a sentence, and a viewer that has just opened decides by
//! it whether to bring the resident back. The last two must not disagree - a
//! page that says the next picture brings it back, and a picture that does not.

use super::record::{End, Record};
use crate::install::SignIn;

/// How long an install or an update may take between telling the resident to go
/// and starting it again. Within it, a viewer that started another would start
/// it from the very files being replaced.
const BEING_REPLACED: u64 = 120;

/// Everything that decides it.
#[derive(Clone, Debug)]
pub struct Facts {
    pub running: bool,
    /// Whether this is the installed copy: no other stays in the background.
    pub installed: bool,
    pub sign_in: SignIn,
    pub record: Record,
    pub now: u64,
}

/// Why it is not running, when it is not.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Away {
    NotInstalled,
    /// A person sent it away.
    Quit(u64),
    /// Windows' own switch for what starts at sign-in is off.
    SwitchedOff,
    /// Its sign-in entry was taken out.
    NoEntry,
    /// It never ran, or ran before it left word of itself.
    NoWord,
    /// An install or an update has it stopped right now.
    BeingReplaced,
    /// An install or an update stopped it, and did not start it again.
    Told(u64),
    /// It went with the last session and has not come back with this one.
    Session,
    /// It was running and is not: killed, or crashed.
    Vanished,
}

impl Facts {
    pub fn read() -> Self {
        Self {
            running: super::running(),
            installed: crate::install::is_installed_copy(),
            sign_in: crate::install::sign_in(),
            record: Record::load(),
            now: crate::update::now(),
        }
    }

    fn away(&self) -> Option<Away> {
        if self.running {
            return None;
        }
        if !self.installed {
            return Some(Away::NotInstalled);
        }
        // Someone's choice first, whichever way they made it.
        if let Some((when, End::Quit)) = self.record.ended {
            return Some(Away::Quit(when));
        }
        match self.sign_in {
            SignIn::Starts => {}
            SignIn::SwitchedOff => return Some(Away::SwitchedOff),
            SignIn::NoEntry => return Some(Away::NoEntry),
        }
        Some(match self.record.ended {
            Some((when, End::Told)) if self.now.saturating_sub(when) < BEING_REPLACED => Away::BeingReplaced,
            Some((when, End::Told | End::Quit)) => Away::Told(when),
            Some((_, End::Session)) => Away::Session,
            None if self.record.started.is_none() => Away::NoWord,
            None => Away::Vanished,
        })
    }

    /// Whether a viewer should bring it back.
    ///
    /// Only what nobody chose. Without word of it there is no telling a crash
    /// from a *Quit* made before the resident left word, and that is
    /// left alone until the next sign-in.
    pub fn comes_back(&self) -> bool {
        matches!(self.away(), Some(Away::Told(_) | Away::Session | Away::Vanished))
    }

    /// The state of things, in a sentence or two.
    pub fn sentence(&self) -> String {
        let ago = |when: u64| crate::update::ago(self.now.saturating_sub(when));
        let Some(away) = self.away() else {
            return match &self.record.deaf {
                Some(why) => format!("nitid is in the background and cannot hear the space bar: {why}."),
                None => "nitid is in the background, and Space in Explorer shows the picture.".to_string(),
            };
        };
        let why = match &away {
            Away::NotInstalled => return "This copy of nitid is not the installed one, and only that one stays in the background.".to_string(),
            Away::Quit(when) => format!(
                "it was told to quit from its icon {}. It is back when you next sign in, or at once with `nitid install`",
                ago(*when)
            ),
            Away::SwitchedOff => "Settings > Apps > Startup has it switched off".to_string(),
            Away::NoEntry => "its entry among what starts at sign-in was taken out. `nitid install` puts it back".to_string(),
            Away::NoWord => "it starts when you next sign in, or at once with `nitid install`".to_string(),
            Away::BeingReplaced => "it is being installed again".to_string(),
            Away::Told(when) => format!("an install or an update stopped it {} and did not start it again", ago(*when)),
            Away::Session => "it has not started since you signed in".to_string(),
            Away::Vanished => "it stopped without a word".to_string(),
        };
        let back = if self.comes_back() {
            " The next picture you open brings it back."
        } else {
            ""
        };
        format!("nitid is not in the background, so Space in Explorer does nothing: {why}.{back}")
    }

    /// What `nitid status` prints.
    pub fn report(&self, updates: &str) -> String {
        let ago = |when: u64| crate::update::ago(self.now.saturating_sub(when));
        let mut out = self.sentence();
        if self.running
            && let Some(started) = self.record.started
        {
            out.push_str(&format!(" It started {}", ago(started)));
            match self.record.version.as_deref() {
                Some(version) if version != env!("CARGO_PKG_VERSION") => out.push_str(&format!(", and is v{version}.")),
                _ => out.push('.'),
            }
        }
        out.push('\n');
        out.push_str(updates);
        out.push('\n');
        if self.record.looks.is_empty() {
            out.push_str("\nSpace has not been pressed in Explorer yet, that nitid heard.");
            return out;
        }
        out.push_str("\nThe last presses of Space in Explorer:");
        let when: Vec<String> = self.record.looks.iter().map(|(when, _)| ago(*when)).collect();
        let wide = when.iter().map(String::len).max().unwrap_or(0);
        for (when, (_, outcome)) in when.iter().zip(&self.record.looks).rev() {
            out.push_str(&format!("\n  {when:wide$}  {outcome}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn facts(ended: Option<(u64, End)>) -> Facts {
        Facts {
            running: false,
            installed: true,
            sign_in: SignIn::Starts,
            record: Record {
                started: Some(NOW - 90_000),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
                ended,
                ..Record::default()
            },
            now: NOW,
        }
    }

    /// A viewer brings back what stopped by itself and nothing a person
    /// stopped: *Quit* on the icon, the switch in Windows' settings, an entry
    /// taken out.
    #[test]
    fn a_choice_is_not_undone() {
        assert!(facts(None).comes_back(), "a resident that crashed stays gone");
        assert!(facts(Some((NOW - 80_000, End::Session))).comes_back());
        assert!(facts(Some((NOW - 80_000, End::Told))).comes_back());

        assert!(!facts(Some((NOW - 80_000, End::Quit))).comes_back(), "Quit was undone by opening a picture");
        for sign_in in [SignIn::SwitchedOff, SignIn::NoEntry] {
            assert!(!Facts { sign_in, ..facts(None) }.comes_back(), "{sign_in:?} was undone by opening a picture");
        }
    }

    #[test]
    fn nothing_is_started_where_it_does_not_belong() {
        assert!(!Facts { running: true, ..facts(None) }.comes_back());
        assert!(
            !Facts {
                installed: false,
                ..facts(None)
            }
            .comes_back(),
            "a build run from anywhere stayed behind"
        );
        assert!(!facts(Some((NOW - 5, End::Told))).comes_back(), "it was started from files being replaced");
        let never = Facts {
            record: Record::default(),
            ..facts(None)
        };
        assert!(!never.comes_back(), "a Quit from before the resident left word was undone");
    }

    /// What is said about its coming back is what a viewer does.
    #[test]
    fn the_sentence_and_the_viewer_agree() {
        let mut all = vec![
            Facts { running: true, ..facts(None) },
            Facts {
                installed: false,
                ..facts(None)
            },
            Facts {
                record: Record::default(),
                ..facts(None)
            },
        ];
        for ended in [
            None,
            Some((NOW - 5, End::Told)),
            Some((NOW - 900, End::Told)),
            Some((NOW - 900, End::Quit)),
            Some((NOW - 900, End::Session)),
        ] {
            for sign_in in [SignIn::Starts, SignIn::SwitchedOff, SignIn::NoEntry] {
                all.push(Facts { sign_in, ..facts(ended) });
            }
        }
        let mut said = std::collections::HashSet::new();
        for facts in &all {
            let sentence = facts.sentence();
            assert_eq!(sentence.contains("brings it back"), facts.comes_back(), "{sentence}");
            assert_eq!(sentence.contains("does nothing"), !facts.running && facts.installed, "{sentence}");
            said.insert(sentence);
        }
        assert!(said.len() >= 9, "two states are told apart by nothing: {said:#?}");
    }

    #[test]
    fn a_report_says_what_became_of_each_press_latest_first() {
        let mut facts = Facts { running: true, ..facts(None) };
        assert!(facts.report("Up to date.").contains("has not been pressed"));
        facts.record.looked(NOW - 7200, "shown".to_string());
        facts.record.looked(NOW - 60, "no file was selected".to_string());
        assert_eq!(
            facts.report("Up to date."),
            "nitid is in the background, and Space in Explorer shows the picture. It started 1 day ago.\n\
             Up to date.\n\n\
             The last presses of Space in Explorer:\n  1 minute ago  no file was selected\n  2 hours ago   shown"
        );
        facts.record.deaf = Some("Windows refused".to_string());
        assert!(facts.sentence().contains("cannot hear the space bar: Windows refused"), "{}", facts.sentence());
    }
}
