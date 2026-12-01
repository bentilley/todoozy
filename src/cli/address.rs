//! CLI-side resolution policy for todo addresses.
//!
//! Decides what each *kind of command* does with ambiguity.

use todoozy::todo::address::{classify_ref_matches, Address, RefResolution};
use todoozy::todo::Todo;

fn describe(todo: &Todo) -> String {
    format!("{} ({})", todo.display_ref(16), todo.location)
}

/// Policy for read-only commands (`get`, `trace`): a full-ref collision degrades to the first match
/// plus a warning; prefix ambiguity is an error listing candidates.
pub fn resolve_for_read(
    addr: &Address,
    matches: Vec<Todo>,
) -> Result<Option<(Todo, Option<String>)>, String> {
    match addr {
        Address::Ref(_) => match classify_ref_matches(matches) {
            RefResolution::None => Ok(None),
            RefResolution::One(todo) => Ok(Some((todo, None))),
            RefResolution::Collision(mut todos) => {
                let rest: Vec<String> = todos[1..]
                    .iter()
                    .map(|t| t.location.to_string())
                    .collect();
                let warning = format!(
                    "ref {} matches {} todos (same title); showing first (also at: {})",
                    todos[0].display_ref(16),
                    todos.len(),
                    rest.join(", ")
                );
                Ok(Some((todos.swap_remove(0), Some(warning))))
            }
            RefResolution::Ambiguous(todos) => Err(format!(
                "ref prefix '{}' is ambiguous between:\n  {}",
                addr,
                todos.iter().map(describe).collect::<Vec<_>>().join("\n  ")
            )),
        },
        // path:line and tag groups can't collide meaningfully; take the first.
        _ => Ok(matches.into_iter().next().map(|t| (t, None))),
    }
}

/// Policy for mutating / precise commands (`edit`, `remove`): full-ref collisions and prefix
/// ambiguity both refuse, suggesting `path:line` addressing.
pub fn resolve_for_mutation(addr: &Address, matches: Vec<Todo>) -> Result<Option<Todo>, String> {
    match addr {
        Address::TagGroup(_) => Err(format!(
            "'{}' is a tag group; address a single member by ref or path:line",
            addr
        )),
        Address::Ref(_) => match classify_ref_matches(matches) {
            RefResolution::None => Ok(None),
            RefResolution::One(todo) => Ok(Some(todo)),
            RefResolution::Collision(todos) => Err(format!(
                "ref {} matches {} todos (same title); address one by path:line instead:\n  {}",
                todos[0].display_ref(16),
                todos.len(),
                todos
                    .iter()
                    .map(|t| t.location.to_string())
                    .collect::<Vec<_>>()
                    .join("\n  ")
            )),
            RefResolution::Ambiguous(todos) => Err(format!(
                "ref prefix '{}' is ambiguous between:\n  {}",
                addr,
                todos.iter().map(describe).collect::<Vec<_>>().join("\n  ")
            )),
        },
        Address::PathLine(..) => Ok(matches.into_iter().next()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use todoozy::todo::{Location, TodoInfoBuilder};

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
    fn test_resolve_for_read_collision_warns() {
        let (todo, warning) =
            resolve_for_read(&Address::Ref("whatever".to_string()), colliding_pair())
                .unwrap()
                .unwrap();
        assert_eq!(todo.location.start_line_num, 10);
        assert!(warning.unwrap().contains("2 todos"));
    }

    #[test]
    fn test_resolve_for_mutation_collision_refuses() {
        let err = resolve_for_mutation(&Address::Ref("whatever".to_string()), colliding_pair())
            .unwrap_err();
        assert!(err.contains("path:line"));
        assert!(err.contains("src/a.rs:10"));
        assert!(err.contains("src/a.rs:20"));
    }

    #[test]
    fn test_resolve_for_mutation_group_refuses() {
        let err = resolve_for_mutation(&Address::TagGroup("x".to_string()), colliding_pair())
            .unwrap_err();
        assert!(err.contains("tag group"));
    }
}
