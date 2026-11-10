//! Mistakes in game code reported once: a wrong name passed every frame (an
//! Animator parameter, an input action, a mixer parameter, a UI callback)
//! is one error in the Console, not one per frame. The Rhai API stops the
//! script with the same message; Rust game code gets it at the call, once.

use std::collections::HashSet;
use std::sync::Mutex;

use bevy::prelude::*;

/// The messages already reported. Behind a lock so `&self` readers (an
/// `InputActions::pressed`, a `SystemParam`'s getter) can report too.
#[derive(Default, Debug)]
pub struct ReportOnce(Mutex<HashSet<String>>);

impl ReportOnce {
    /// Log `message` as an error unless the same message was logged before.
    /// Returns whether it was new.
    pub fn error(&self, message: impl Into<String>) -> bool {
        let message = message.into();
        let new = self.first_time(&message);
        if new {
            error!("{message}");
        }
        new
    }

    /// Note `message`; true the first time.
    fn first_time(&self, message: &str) -> bool {
        // A poisoned lock only means another thread panicked while noting a
        // message: the set itself is still usable.
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if seen.contains(message) {
            return false;
        }
        seen.insert(message.to_string());
        true
    }

    /// The messages reported so far (tests, diagnostics).
    pub fn reported(&self) -> Vec<String> {
        let seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<String> = seen.iter().cloned().collect();
        out.sort();
        out
    }
}

impl Clone for ReportOnce {
    fn clone(&self) -> Self {
        let seen = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone();
        Self(Mutex::new(seen))
    }
}

/// An object for messages: `'Hero'` (its name) or `entity 12v3`.
pub fn object_label(entity: Entity, name: Option<&Name>) -> String {
    match name {
        Some(n) => format!("'{}'", n.as_str()),
        None => format!("entity {entity}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_reported_once() {
        let r = ReportOnce::default();
        assert!(r.error("no parameter 'Sped'"));
        assert!(!r.error("no parameter 'Sped'"), "the same mistake again: quiet");
        assert!(r.error(String::from("no parameter 'Jmp'")), "another name: reported");
        let copy = r.clone();
        assert!(!copy.error("no parameter 'Jmp'"), "a copy remembers");
        assert_eq!(r.reported(), ["no parameter 'Jmp'", "no parameter 'Sped'"]);
    }

    #[test]
    fn objects_are_named_or_numbered() {
        let e = Entity::from_raw_u32(7).unwrap();
        assert_eq!(object_label(e, Some(&Name::new("Hero"))), "'Hero'");
        assert!(object_label(e, None).starts_with("entity "));
    }
}
