//! Which presses of a key are the window's own.
//!
//! A key can be down before the window has the keyboard: the space bar that
//! asked Explorer for a look is still under the finger when the look comes up,
//! and so is the Enter that opened a file. winit reports such a key as pressed
//! the moment the window is in front - a press it makes up, so that a game
//! knows what is held - and Windows then repeats the key at the window for as
//! long as it stays down. Taken for commands, they undo what the key had just
//! asked for: a look ended by the press that began it is a window that flashes
//! and is gone.
//!
//! So a press counts when it began here. One that began elsewhere is not the
//! window's until the key has been let go and pressed again.

use std::collections::HashMap;

use winit::keyboard::PhysicalKey;

/// The keys that are down, and whether each was pressed here.
#[derive(Debug, Default)]
pub struct Held {
    keys: HashMap<PhysicalKey, bool>,
}

impl Held {
    /// Whether a press is the window's to act on.
    ///
    /// `made_up` is winit's synthetic press, and `repeat` a key that was down
    /// already when Windows sent it.
    pub fn press(&mut self, key: PhysicalKey, made_up: bool, repeat: bool) -> bool {
        if made_up {
            self.keys.insert(key, false);
            return false;
        }
        // A key still down keeps the answer it was given: a held arrow walks
        // on, and a held space bar from Explorer goes on meaning nothing.
        *self.keys.entry(key).or_insert(!repeat)
    }

    pub fn release(&mut self, key: PhysicalKey) {
        self.keys.remove(&key);
    }

    /// The keyboard has gone to another window, which is told of the releases
    /// from here on.
    pub fn forget(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests {
    use winit::keyboard::KeyCode;

    use super::*;

    const SPACE: PhysicalKey = PhysicalKey::Code(KeyCode::Space);
    const RIGHT: PhysicalKey = PhysicalKey::Code(KeyCode::ArrowRight);

    /// The space bar that asked for a look is still down when the window
    /// comes up: neither the press winit makes up nor the repeats after it end
    /// the look, and the next press does.
    #[test]
    fn a_key_held_from_before_is_nobodys_until_it_is_let_go() {
        let mut held = Held::default();
        assert!(!held.press(SPACE, true, false), "the press winit made up was acted on");
        assert!(!held.press(SPACE, false, true), "a repeat of a press from before was acted on");
        // Whatever Windows says of the first repeat a new window is sent.
        assert!(!held.press(SPACE, false, false), "a key that was never let go was taken for a new press");
        held.release(SPACE);
        assert!(held.press(SPACE, false, false), "the space bar pressed again did nothing");
    }

    /// The same, had winit said nothing of the key: a repeat with no press
    /// before it began somewhere else.
    #[test]
    fn a_repeat_of_a_press_the_window_never_saw_is_not_its_own() {
        let mut held = Held::default();
        assert!(!held.press(SPACE, false, true));
        assert!(!held.press(SPACE, false, true));
        held.release(SPACE);
        assert!(held.press(SPACE, false, false));
    }

    /// An arrow held down in the window walks the folder, press after press.
    #[test]
    fn a_key_held_in_the_window_repeats() {
        let mut held = Held::default();
        assert!(held.press(RIGHT, false, false));
        assert!(held.press(RIGHT, false, true));
        assert!(held.press(RIGHT, false, true));
    }

    /// The release of a key goes to whichever window has the keyboard by then,
    /// so what was down here is forgotten with it: the next press is new.
    #[test]
    fn a_press_after_the_keyboard_came_back_is_new() {
        let mut held = Held::default();
        assert!(!held.press(SPACE, true, false));
        held.forget();
        assert!(held.press(SPACE, false, false));
    }
}
