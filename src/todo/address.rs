//! Todo addressing: how users and tools point at todos.
//!
//! An [`Address`] can be parsed from user input (CLI args, UI filters) and resolved against
//! a snapshot of todos. Collisions are surfaced, and callers can decide how they'd like to handle.

use std::path::PathBuf;

use super::Todo;

/// How to point at a todo (or group of todos).
#[derive(Debug, Clone, PartialEq)]
pub enum Address {
    /// Hex prefix of a todo's ref.
    Ref(String),
    /// `path:line` — the todo starting at that line in that file.
    PathLine(PathBuf, usize),
    /// `+name` — all todos carrying that tag (a group).
    TagGroup(String),
}

impl std::str::FromStr for Address {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // +name -> tag group
        if let Some(tag) = s.strip_prefix('+') {
            if tag.is_empty() {
                return Err("empty tag after '+'".into());
            }
            return Ok(Address::TagGroup(tag.to_string()));
        }

        // path:line — line is the trailing run of digits after the last ':'
        if let Some((path, line)) = s.rsplit_once(':') {
            if !path.is_empty() && !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) {
                let line: usize = line
                    .parse()
                    .map_err(|_| format!("invalid line number in '{}'", s))?;
                return Ok(Address::PathLine(PathBuf::from(path), line));
            }
        }

        // hex ref prefix
        let lower = s.to_ascii_lowercase();
        if !lower.is_empty() && lower.len() <= 16 && lower.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(Address::Ref(lower));
        }

        Err(format!(
            "invalid address '{}', expected a ref prefix, path:line, or +tag",
            s
        ))
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Address::Ref(prefix) => write!(f, "{}", prefix),
            Address::PathLine(path, line) => write!(f, "{}:{}", path.display(), line),
            Address::TagGroup(tag) => write!(f, "+{}", tag),
        }
    }
}

/// Classification of a set of matches for a ref prefix, driving the collision policy.
pub enum RefResolution {
    None,
    One(Todo),
    /// Multiple todos share the full ref (identical titles in one file).
    Collision(Vec<Todo>),
    /// The prefix matches todos with different full refs.
    Ambiguous(Vec<Todo>),
}

pub fn classify_ref_matches(matches: Vec<Todo>) -> RefResolution {
    match matches.len() {
        0 => RefResolution::None,
        1 => RefResolution::One(matches.into_iter().next().unwrap()),
        _ => {
            let full = matches[0].display_ref(16);
            if matches.iter().all(|t| t.display_ref(16) == full) {
                RefResolution::Collision(matches)
            } else {
                RefResolution::Ambiguous(matches)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::{Location, TodoInfoBuilder};

    #[test]
    fn test_address_from_str() {
        assert_eq!("a3b8cf".parse(), Ok(Address::Ref("a3b8cf".to_string())));
        assert_eq!(
            "A3B8CF".parse(),
            Ok(Address::Ref("a3b8cf".to_string())),
            "refs are case-insensitive"
        );
        assert_eq!(
            "src/main.rs:42".parse(),
            Ok(Address::PathLine(PathBuf::from("src/main.rs"), 42))
        );
        assert_eq!(
            "./src/main.rs:42".parse(),
            Ok(Address::PathLine(PathBuf::from("./src/main.rs"), 42))
        );
        assert_eq!(
            "+billing".parse(),
            Ok(Address::TagGroup("billing".to_string()))
        );
        assert!("+".parse::<Address>().is_err());
        assert!("xyz".parse::<Address>().is_err());
        assert!("src/main.rs".parse::<Address>().is_err(), "no line number");
        assert!("src/main.rs:abc".parse::<Address>().is_err());
        assert!("f".repeat(17).parse::<Address>().is_err(), "over-long ref");
    }

    fn colliding_pair() -> Vec<Todo> {
        let make = |line| {
            Todo::new(
                TodoInfoBuilder::default()
                    .title("same title".to_string())
                    .build()
                    .unwrap(),
                Location::new(Some("src/a.rs".to_string()), line, line),
            )
        };
        vec![make(10), make(20)]
    }

    #[test]
    fn test_classify_collision_vs_ambiguous() {
        match classify_ref_matches(colliding_pair()) {
            RefResolution::Collision(todos) => assert_eq!(todos.len(), 2),
            _ => panic!("identical titles in one file should collide"),
        }

        // A match set spanning different full refs means the prefix was
        // ambiguous.
        let mut different = colliding_pair();
        different[1].title = "different title".to_string();
        match classify_ref_matches(different) {
            RefResolution::Ambiguous(todos) => assert_eq!(todos.len(), 2),
            _ => panic!("distinct full refs should classify as ambiguous"),
        }
    }
}
