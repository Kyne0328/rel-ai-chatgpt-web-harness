//! The released Settings → Preferences Appearance card. This static recipe
//! is compiled into the browser assets; it never reads or persists a setting.

use std::fmt::Write;

pub const SCHEMA: u8 = 1;
pub const MAX_BYTES: usize = 2_048;
pub const HELP: &str = "Applies to the dashboard and Rel.AI Pulse. Setup and recovery windows follow your system appearance.";

const OPTIONS: [(&str, &str); 3] = [
    ("system", "Follow system appearance"),
    ("dark", "Dark theme"),
    ("light", "Light theme"),
];

#[derive(Clone, Copy)]
enum Move {
    Previous,
    Next,
    First,
    Last,
}

impl Move {
    fn from(self, current: usize) -> usize {
        match self {
            Self::Previous => (current + OPTIONS.len() - 1) % OPTIONS.len(),
            Self::Next => (current + 1) % OPTIONS.len(),
            Self::First => 0,
            Self::Last => OPTIONS.len() - 1,
        }
    }
}

const KEYS: [(&str, Move); 6] = [
    ("ArrowLeft", Move::Previous),
    ("ArrowUp", Move::Previous),
    ("ArrowRight", Move::Next),
    ("ArrowDown", Move::Next),
    ("Home", Move::First),
    ("End", Move::Last),
];

/// The original Card, field, accessible native radio buttons and key moves.
/// All strings here are release-owned static labels; no runtime values enter
/// the recipe. Choices refer only to existing local theme actions and icons.
pub fn recipe() -> String {
    let mut out = format!(
        r#"{{"schemaVersion":{SCHEMA},"card":{{"className":"card","heading":"Appearance","headingClass":"card-head","bodyClass":"card-body settings-panel-body","fieldClass":"settings-field","label":"Theme","helpClass":"settings-help","help":"{HELP}"}},"radio":{{"className":"theme-switch","optionClass":"theme-switch-option","options":["#
    );
    for (index, (value, label)) in OPTIONS.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, r#"["{value}","{label}","{value}"]"#).unwrap();
    }
    out.push_str(r#"],"keys":["#);
    for (index, (key, movement)) in KEYS.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let [a, b, c] = [0, 1, 2].map(|current| movement.from(current));
        write!(out, r#"["{key}",[{a},{b},{c}]]"#).unwrap();
    }
    out.push_str("]}}");
    assert!(out.len() <= MAX_BYTES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_is_static_bounded_and_preserves_released_key_moves() {
        assert_eq!(OPTIONS.map(|(value, _)| value), ["system", "dark", "light"]);
        assert_eq!([0, 1, 2].map(|i| Move::Previous.from(i)), [2, 0, 1]);
        assert_eq!([0, 1, 2].map(|i| Move::Next.from(i)), [1, 2, 0]);
        assert_eq!([0, 1, 2].map(|i| Move::First.from(i)), [0, 0, 0]);
        assert_eq!([0, 1, 2].map(|i| Move::Last.from(i)), [2, 2, 2]);
        let generated = recipe();
        assert!(generated.len() < 1_024);
        assert!(generated.contains(HELP));
        assert!(generated.contains(r#"["ArrowLeft",[2,0,1]]"#));
        assert!(generated.contains(r#"["End",[2,2,2]]"#));
        assert!(!generated.contains("onclick"));
        assert!(!generated.contains("localStorage"));
    }
}
