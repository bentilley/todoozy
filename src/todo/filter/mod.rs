use core::fmt::{self, Display};
use serde::{Deserialize, Serialize};
use std::str::FromStr;

mod error;
mod parser;

pub use error::{Error, Result};

pub trait Filter: Display + std::fmt::Debug {
    fn filter(&self, todo: &crate::todo::Todo) -> bool;
    fn box_clone(&self) -> Box<dyn Filter>;
}

impl Clone for Box<dyn Filter> {
    fn clone(&self) -> Box<dyn Filter> {
        self.box_clone()
    }
}

impl Serialize for Box<dyn Filter> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        self.to_string().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Box<dyn Filter> {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Box<dyn Filter>, D::Error>
    where
        D: serde::de::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, PartialEq, Clone)]
enum Property {
    File,
    Priority,
    Tag,
    CreationDate,
    CompletionDate,
    Title,
    Path,             // normalised path relative to repo root, without leading `./`
    Metadata(String), // payload is metadata key
}

impl Display for Property {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Property::File => write!(f, "file"),
            Property::Priority => write!(f, "priority"),
            Property::Tag => write!(f, "tag"),
            Property::CreationDate => write!(f, "creation_date"),
            Property::CompletionDate => write!(f, "completion_date"),
            Property::Title => write!(f, "title"),
            Property::Path => write!(f, "path"),
            Property::Metadata(key) => write!(f, "metadata:{}", key),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
enum Relation {
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Contains,
    Prefix,
}

impl Display for Relation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Relation::Equal => write!(f, "="),
            Relation::NotEqual => write!(f, "!="),
            Relation::Greater => write!(f, ">"),
            Relation::GreaterEqual => write!(f, ">="),
            Relation::Less => write!(f, "<"),
            Relation::LessEqual => write!(f, "<="),
            Relation::Contains => write!(f, "~"),
            Relation::Prefix => write!(f, "^="),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct PropertyFilter {
    property: Property,
    relation: Relation,
    pub value: String,
}

/// Parse a `YYYY-MM-DD` filter value into a UTC datetime at midnight.
fn parse_date(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let date = value.parse::<chrono::NaiveDate>().ok()?;
    Some(chrono::DateTime::from_naive_utc_and_offset(
        chrono::NaiveDateTime::new(date, chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap()),
        chrono::Utc,
    ))
}

impl Filter for PropertyFilter {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        match self.property {
            Property::File => {
                let Some(file_path) = todo.location.file_path.as_ref() else {
                    return false;
                };
                let path = file_path.to_string_lossy();
                match self.relation {
                    Relation::Equal => path == self.value,
                    Relation::NotEqual => path != self.value,
                    Relation::Greater => path.as_ref() > self.value.as_str(),
                    Relation::GreaterEqual => path.as_ref() >= self.value.as_str(),
                    Relation::Less => path.as_ref() < self.value.as_str(),
                    Relation::LessEqual => path.as_ref() <= self.value.as_str(),
                    Relation::Contains => path.to_lowercase().contains(&self.value.to_lowercase()),
                    Relation::Prefix => path.starts_with(&self.value),
                }
            }
            Property::Priority => {
                let priority = todo.priority.unwrap_or('Z');
                let Some(value) = self.value.chars().next() else {
                    return false;
                };
                match self.relation {
                    Relation::Equal => priority == value,
                    Relation::NotEqual => priority != value,
                    // These are reversed because char 'A' is actually < char 'B' etc. I guess it's
                    // done based on their ASCII values...
                    Relation::Greater => priority < value,
                    Relation::GreaterEqual => priority <= value,
                    Relation::Less => priority > value,
                    Relation::LessEqual => priority >= value,
                    Relation::Contains | Relation::Prefix => false,
                }
            }
            Property::Tag => match self.relation {
                Relation::Equal => todo.has_tag(&self.value),
                Relation::NotEqual => !todo.has_tag(&self.value),
                Relation::Contains => todo
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&self.value.to_lowercase())),
                Relation::Prefix => todo.tags.iter().any(|tag| tag.starts_with(&self.value)),
                _ => false,
            },
            Property::CreationDate => {
                let Some(datetime) = parse_date(&self.value) else {
                    return false;
                };
                match self.relation {
                    Relation::Equal => todo.creation_date == Some(datetime),
                    Relation::NotEqual => todo.creation_date != Some(datetime),
                    Relation::Greater => todo.creation_date > Some(datetime),
                    Relation::GreaterEqual => todo.creation_date >= Some(datetime),
                    Relation::Less => todo.creation_date < Some(datetime),
                    Relation::LessEqual => todo.creation_date <= Some(datetime),
                    Relation::Contains | Relation::Prefix => false,
                }
            }
            Property::CompletionDate => {
                let Some(datetime) = parse_date(&self.value) else {
                    return false;
                };
                match self.relation {
                    Relation::Equal => todo.completion_date == Some(datetime),
                    Relation::NotEqual => todo.completion_date != Some(datetime),
                    Relation::Greater => todo.completion_date > Some(datetime),
                    Relation::GreaterEqual => todo.completion_date >= Some(datetime),
                    Relation::Less => todo.completion_date < Some(datetime),
                    Relation::LessEqual => todo.completion_date <= Some(datetime),
                    Relation::Contains | Relation::Prefix => false,
                }
            }
            Property::Title => {
                let title = todo.title.to_lowercase();
                let needle = self.value.to_lowercase();
                match self.relation {
                    Relation::Equal => todo.title == self.value,
                    Relation::NotEqual => todo.title != self.value,
                    Relation::Contains => title.contains(&needle),
                    Relation::Prefix => todo.title.starts_with(&self.value),
                    _ => false,
                }
            }
            Property::Path => {
                let Some(file_path) = todo.location.file_path.as_ref() else {
                    return false;
                };
                // Todo paths are repo-relative without a leading `./`.
                let path = crate::todo::normalize_ref_path(file_path)
                    .to_string_lossy()
                    .into_owned();
                match self.relation {
                    Relation::Equal => path == self.value,
                    Relation::NotEqual => path != self.value,
                    Relation::Contains => path.to_lowercase().contains(&self.value.to_lowercase()),
                    Relation::Prefix => path.starts_with(&self.value),
                    _ => false,
                }
            }
            Property::Metadata(ref key) => {
                let Some(values) = todo.metadata.get(key) else {
                    return false;
                };
                match self.relation {
                    Relation::Equal => values.iter().any(|v| v == &self.value),
                    Relation::NotEqual => !values.iter().any(|v| v == &self.value),
                    Relation::Contains => values
                        .iter()
                        .any(|v| v.to_lowercase().contains(&self.value.to_lowercase())),
                    Relation::Prefix => values.iter().any(|v| v.starts_with(&self.value)),
                    _ => false,
                }
            }
        }
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

// impl Serialize for PropertyFilter {
//     fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
//     where
//         S: serde::ser::Serializer,
//     {
//         format!("{}", self).serialize(serializer)
//     }
// }

impl Display for PropertyFilter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}{}{}", self.property, self.relation, self.value)
    }
}

#[derive(Debug, Clone)]
pub struct Disjunction {
    pub filters: Vec<Box<dyn Filter>>,
}

impl Filter for Disjunction {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        self.filters.iter().any(|clause| clause.filter(todo))
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for Disjunction {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let filters: Vec<String> = self.filters.iter().map(|f| format!("{}", f)).collect();
        if filters.len() == 1 {
            write!(f, "{}", filters[0])
        } else {
            write!(f, "({})", filters.join(" or "))
        }
    }
}

#[derive(Debug, Clone)]
pub struct Conjunction {
    pub filters: Vec<Box<dyn Filter>>,
}

impl Filter for Conjunction {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        self.filters.iter().all(|clause| clause.filter(todo))
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for Conjunction {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let filters: Vec<String> = self.filters.iter().map(|f| format!("{}", f)).collect();
        if filters.len() == 1 {
            write!(f, "{}", filters[0])
        } else {
            write!(f, "({})", filters.join(" and "))
        }
    }
}

#[derive(Debug, Clone)]
pub struct Negation {
    pub filter: Box<dyn Filter>,
}

impl Filter for Negation {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        !self.filter.filter(todo)
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for Negation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "not {}", self.filter)
    }
}

#[derive(Debug, Default, PartialEq, Clone)]
pub struct All {}

impl Filter for All {
    fn filter(&self, _todo: &crate::todo::Todo) -> bool {
        true
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for All {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "all")
    }
}

/// Filter constructors for the positional-filter shorthand on `tdz todo list`
pub mod positional {
    use super::{Filter, Property, PropertyFilter, Relation};

    /// Build a filter from a positional argument, using its token shape: `+tag`, `key:value`
    /// metadata, an existing path/prefix (or anything containing `/`), otherwise a title substring.
    pub fn parse(token: &str) -> Box<dyn Filter> {
        let path_like = token.contains('/') || std::path::Path::new(token).exists();

        if let Some(name) = token.strip_prefix('+').filter(|t| !t.is_empty()) {
            Box::new(PropertyFilter {
                property: Property::Tag,
                relation: Relation::Equal,
                value: name.to_string(),
            })
        } else if path_like {
            // Todo paths are repo-relative without a leading `./`.
            Box::new(PropertyFilter {
                property: Property::Path,
                relation: Relation::Prefix,
                value: token.strip_prefix("./").unwrap_or(token).to_string(),
            })
        } else if let Some((key, value)) = token.split_once(':') {
            if !key.is_empty() && !value.is_empty() {
                Box::new(PropertyFilter {
                    property: Property::Metadata(key.to_string()),
                    relation: Relation::Equal,
                    value: value.to_string(),
                })
            } else {
                Box::new(PropertyFilter {
                    property: Property::Title,
                    relation: Relation::Contains,
                    value: token.to_string(),
                })
            }
        } else {
            Box::new(PropertyFilter {
                property: Property::Title,
                relation: Relation::Contains,
                value: token.to_string(),
            })
        }
    }
}

impl FromStr for Box<dyn Filter> {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        self::parser::parse_expression(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::{Location, Todo, TodoInfoBuilder};

    #[test]
    fn test_serialize_json_filter() {
        let filter: Box<dyn Filter> = Box::new(PropertyFilter {
            property: Property::Priority,
            relation: Relation::Equal,
            value: "A".to_string(),
        });
        assert_eq!(serde_json::to_string(&filter).unwrap(), "\"priority=A\"");
    }

    #[test]
    fn test_deserialize_json_filter() {
        let filter: Box<dyn Filter> = serde_json::from_str("\"priority=A\"").unwrap();
        let todo_true = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('A'))
                .build()
                .unwrap(),
            Location::default(),
        );
        let todo_false = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('B'))
                .build()
                .unwrap(),
            Location::default(),
        );
        assert_eq!(filter.filter(&todo_true), true);
        assert_eq!(filter.filter(&todo_false), false);
    }

    #[test]
    fn test_display_property_filter() {
        let filter = PropertyFilter {
            property: Property::Priority,
            relation: Relation::GreaterEqual,
            value: "A".to_string(),
        };
        assert_eq!(format!("{}", filter), "priority>=A");
    }

    #[test]
    fn test_property_filter() {
        let filter = PropertyFilter {
            property: Property::Priority,
            relation: Relation::Equal,
            value: "A".to_string(),
        };
        assert_eq!(
            filter.filter(&Todo::new(
                TodoInfoBuilder::default()
                    .priority(Some('A'))
                    .build()
                    .unwrap(),
                Location::default(),
            )),
            true
        );

        let filter = PropertyFilter {
            property: Property::Priority,
            relation: Relation::Greater,
            value: "A".to_string(),
        };
        assert_eq!(
            filter.filter(&Todo::new(
                TodoInfoBuilder::default()
                    .priority(Some('B'))
                    .build()
                    .unwrap(),
                Location::default(),
            )),
            false
        );
    }

    #[test]
    fn test_display_disjunction() {
        let filter = Disjunction {
            filters: vec![
                Box::new(PropertyFilter {
                    property: Property::Priority,
                    relation: Relation::Equal,
                    value: "A".to_string(),
                }),
                Box::new(PropertyFilter {
                    property: Property::Priority,
                    relation: Relation::NotEqual,
                    value: "B".to_string(),
                }),
            ],
        };
        assert_eq!(format!("{}", filter), "(priority=A or priority!=B)");
    }

    #[test]
    fn test_display_conjunction() {
        let filter = Conjunction {
            filters: vec![
                Box::new(PropertyFilter {
                    property: Property::Priority,
                    relation: Relation::Greater,
                    value: "A".to_string(),
                }),
                Box::new(PropertyFilter {
                    property: Property::Priority,
                    relation: Relation::LessEqual,
                    value: "B".to_string(),
                }),
            ],
        };
        assert_eq!(format!("{}", filter), "(priority>A and priority<=B)");
    }

    #[test]
    fn test_display_negation() {
        let filter = Negation {
            filter: Box::new(PropertyFilter {
                property: Property::Priority,
                relation: Relation::Equal,
                value: "A".to_string(),
            }),
        };
        assert_eq!(format!("{}", filter), "not priority=A");
    }

    fn todo_with(title: &str, file: Option<&str>, metadata: &[(&str, &str)]) -> Todo {
        let mut todo = Todo::new(
            TodoInfoBuilder::default()
                .title(title.to_string())
                .build()
                .unwrap(),
            Location::new(file.map(|f| f.to_string()), 1, 1),
        );
        for (key, value) in metadata {
            todo.metadata.set(key, value);
        }
        todo
    }

    #[test]
    fn test_positional_parse_token_shapes() {
        assert_eq!(format!("{}", positional::parse("+billing")), "tag=billing");
        assert_eq!(
            format!("{}", positional::parse("src/auth")),
            "path^=src/auth"
        );
        assert_eq!(
            format!("{}", positional::parse("./src/auth")),
            "path^=src/auth"
        );
        assert_eq!(
            format!("{}", positional::parse("assignee:john")),
            "metadata:assignee=john"
        );
        assert_eq!(format!("{}", positional::parse("fixme")), "title~fixme");
        // Malformed tags/metadata fall back to title substrings.
        assert_eq!(format!("{}", positional::parse("+")), "title~+");
        assert_eq!(format!("{}", positional::parse(":value")), "title~:value");
    }

    #[test]
    fn test_parse_round_trip_new_properties() {
        for def in [
            "title~fixme",
            "path^=src/auth",
            "metadata:assignee=john",
            "metadata:assignee!=john",
            "metadata:assignee~jo",
        ] {
            let filter: Box<dyn Filter> = def.parse().unwrap();
            assert_eq!(format!("{}", filter), def);
        }
    }

    #[test]
    fn test_path_contains_and_equality() {
        let filter: Box<dyn Filter> = "path=src/auth/login.rs".parse().unwrap();
        assert!(filter.filter(&todo_with("t", Some("./src/auth/login.rs"), &[])));

        let filter: Box<dyn Filter> = "path~AUTH".parse().unwrap();
        assert!(filter.filter(&todo_with("t", Some("./src/auth/login.rs"), &[])));
        assert!(!filter.filter(&todo_with("t", Some("./src/billing/mod.rs"), &[])));

        let filter: Box<dyn Filter> = "path^=src/auth".parse().unwrap();
        assert!(filter.filter(&todo_with("t", Some("./src/auth/login.rs"), &[])));
        assert!(!filter.filter(&todo_with("t", Some("./src/billing/mod.rs"), &[])));

        // Todos without a file path never match path filters.
        let filter: Box<dyn Filter> = "path^=src".parse().unwrap();
        assert!(!filter.filter(&todo_with("t", None, &[])));
    }

    #[test]
    fn test_metadata_relations() {
        let filter: Box<dyn Filter> = "metadata:assignee=john".parse().unwrap();
        assert!(filter.filter(&todo_with("t", None, &[("assignee", "john")])));
        // A key may hold multiple values; any match counts.
        assert!(filter.filter(&todo_with(
            "t",
            None,
            &[("assignee", "mary"), ("assignee", "john")]
        )));

        let filter: Box<dyn Filter> = "metadata:assignee!=john".parse().unwrap();
        assert!(!filter.filter(&todo_with("t", None, &[("assignee", "john")])));
        assert!(filter.filter(&todo_with("t", None, &[("assignee", "mary")])));

        let filter: Box<dyn Filter> = "metadata:assignee~OHN".parse().unwrap();
        assert!(filter.filter(&todo_with("t", None, &[("assignee", "john")])));

        // Metadata keys that are missing never match.
        let filter: Box<dyn Filter> = "metadata:owner=john".parse().unwrap();
        assert!(!filter.filter(&todo_with("t", None, &[("assignee", "john")])));
    }

    #[test]
    fn test_title_prefix_and_equality() {
        let filter: Box<dyn Filter> = "title^=Fix".parse().unwrap();
        assert!(filter.filter(&todo_with("Fix the login bug", None, &[])));
        assert!(!filter.filter(&todo_with("Please fix it", None, &[])));

        let filter: Box<dyn Filter> = "title~LOGIN".parse().unwrap();
        assert!(filter.filter(&todo_with("Fix the login bug", None, &[])));
        assert!(!filter.filter(&todo_with("Rework billing schema", None, &[])));

        // NOTE: filter values cannot contain spaces (see parser), so
        // exact-match titles are limited to single tokens.
        let filter: Box<dyn Filter> = "title=fixme".parse().unwrap();
        assert!(filter.filter(&todo_with("fixme", None, &[])));
    }
}
