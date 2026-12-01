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
}

impl Display for Property {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Property::File => write!(f, "file"),
            Property::Priority => write!(f, "priority"),
            Property::Tag => write!(f, "tag"),
            Property::CreationDate => write!(f, "creation_date"),
            Property::CompletionDate => write!(f, "completion_date"),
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
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct PropertyFilter {
    property: Property,
    relation: Relation,
    pub value: String,
}

impl Filter for PropertyFilter {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        match self.property {
            Property::File => match todo.location.file_path.clone() {
                Some(file_path) => match self.relation {
                    Relation::Equal => file_path.to_string_lossy() == self.value,
                    Relation::NotEqual => file_path.to_string_lossy() != self.value,
                    Relation::Greater => file_path.to_string_lossy().as_ref() > self.value.as_str(),
                    Relation::GreaterEqual => {
                        file_path.to_string_lossy().as_ref() >= self.value.as_str()
                    }
                    Relation::Less => file_path.to_string_lossy().as_ref() < self.value.as_str(),
                    Relation::LessEqual => {
                        file_path.to_string_lossy().as_ref() <= self.value.as_str()
                    }
                },
                None => false,
            },
            Property::Priority => {
                let priority = todo.priority.unwrap_or('Z');
                let value = self.value.chars().next().unwrap();
                match self.relation {
                    Relation::Equal => priority == value,
                    Relation::NotEqual => priority != value,
                    // These are reversed because char 'A' is actually < char 'B' etc. I guess it's
                    // done based on their ASCII values...
                    Relation::Greater => priority < value,
                    Relation::GreaterEqual => priority <= value,
                    Relation::Less => priority > value,
                    Relation::LessEqual => priority >= value,
                }
            }
            Property::Tag => match self.relation {
                Relation::Equal => todo.has_tag(&self.value),
                Relation::NotEqual => !todo.has_tag(&self.value),
                _ => false,
            },
            Property::CreationDate => {
                let date = match self.value.parse::<chrono::NaiveDate>() {
                    Ok(date) => date,
                    Err(e) => {
                        eprintln!("Error parsing date: {}", e);
                        return false;
                    }
                };
                let datetime = chrono::DateTime::from_naive_utc_and_offset(
                    chrono::NaiveDateTime::new(
                        date,
                        chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
                    ),
                    chrono::Utc,
                );
                match self.relation {
                    Relation::Equal => todo.creation_date == Some(datetime),
                    Relation::NotEqual => todo.creation_date != Some(datetime),
                    Relation::Greater => todo.creation_date > Some(datetime),
                    Relation::GreaterEqual => todo.creation_date >= Some(datetime),
                    Relation::Less => todo.creation_date < Some(datetime),
                    Relation::LessEqual => todo.creation_date <= Some(datetime),
                }
            }
            Property::CompletionDate => {
                let date = self.value.parse::<chrono::NaiveDate>().unwrap();
                let datetime = chrono::DateTime::from_naive_utc_and_offset(
                    chrono::NaiveDateTime::new(
                        date,
                        chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
                    ),
                    chrono::Utc,
                );
                match self.relation {
                    Relation::Equal => todo.completion_date == Some(datetime),
                    Relation::NotEqual => todo.completion_date != Some(datetime),
                    Relation::Greater => todo.completion_date > Some(datetime),
                    Relation::GreaterEqual => todo.completion_date >= Some(datetime),
                    Relation::Less => todo.completion_date < Some(datetime),
                    Relation::LessEqual => todo.completion_date <= Some(datetime),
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

/// Case-insensitive substring match against the todo title.
#[derive(Debug, Clone)]
pub struct TitleFilter {
    pub needle: String,
}

impl Filter for TitleFilter {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        todo.title
            .to_lowercase()
            .contains(&self.needle.to_lowercase())
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for TitleFilter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "title~{}", self.needle)
    }
}

/// Matches todos whose repo-relative file path starts with `prefix`.
///
/// Leading `./` components are stripped from the todo's path before
/// comparing, so a prefix of `src/auth` matches `./src/auth/login.rs`.
#[derive(Debug, Clone)]
pub struct PathPrefixFilter {
    pub prefix: String,
}

impl Filter for PathPrefixFilter {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        todo.location
            .file_path
            .as_ref()
            .map(|p| {
                crate::todo::normalize_ref_path(p)
                    .to_string_lossy()
                    .starts_with(&self.prefix)
            })
            .unwrap_or(false)
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for PathPrefixFilter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "path~{}", self.prefix)
    }
}

/// Matches todos whose metadata maps `key` to a value equal to `value`.
#[derive(Debug, Clone)]
pub struct MetadataFilter {
    pub key: String,
    pub value: String,
}

impl Filter for MetadataFilter {
    fn filter(&self, todo: &crate::todo::Todo) -> bool {
        todo.metadata
            .get(&self.key)
            .map(|values| values.iter().any(|v| v == &self.value))
            .unwrap_or(false)
    }

    fn box_clone(&self) -> Box<dyn Filter> {
        Box::new(self.clone())
    }
}

impl Display for MetadataFilter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.key, self.value)
    }
}

/// Filter constructors for the positional-filter shorthand on
/// `tdz todo list` (see `tdz todo list --help`).
pub mod positional {
    use super::*;

    pub fn tag(tag: &str) -> Box<dyn Filter> {
        Box::new(PropertyFilter {
            property: Property::Tag,
            relation: Relation::Equal,
            value: tag.to_string(),
        })
    }

    pub fn metadata(key: &str, value: &str) -> Box<dyn Filter> {
        Box::new(MetadataFilter {
            key: key.to_string(),
            value: value.to_string(),
        })
    }

    pub fn path_prefix(prefix: &str) -> Box<dyn Filter> {
        Box::new(PathPrefixFilter {
            prefix: prefix.to_string(),
        })
    }

    pub fn title(needle: &str) -> Box<dyn Filter> {
        Box::new(TitleFilter {
            needle: needle.to_string(),
        })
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
    fn test_title_filter_case_insensitive() {
        let filter = positional::title("LOGIN");
        assert!(filter.filter(&todo_with("Fix the login bug", None, &[])));
        assert!(!filter.filter(&todo_with("Rework billing schema", None, &[])));
    }

    #[test]
    fn test_path_prefix_filter_strips_leading_dot_slash() {
        let filter = positional::path_prefix("src/auth");
        assert!(filter.filter(&todo_with("t", Some("./src/auth/login.rs"), &[])));
        assert!(!filter.filter(&todo_with("t", Some("./src/billing/mod.rs"), &[])));
    }

    #[test]
    fn test_path_prefix_filter_no_path() {
        let filter = positional::path_prefix("src");
        assert!(!filter.filter(&todo_with("t", None, &[])));
    }

    #[test]
    fn test_metadata_filter_matches_any_value() {
        let filter = positional::metadata("assignee", "john");
        assert!(filter.filter(&todo_with("t", None, &[("assignee", "john")])));
        assert!(filter.filter(&todo_with(
            "t",
            None,
            &[("assignee", "mary"), ("assignee", "john")]
        )));
        assert!(!filter.filter(&todo_with("t", None, &[("assignee", "mary")])));
        assert!(!filter.filter(&todo_with("t", None, &[("owner", "john")])));
    }

    #[test]
    fn test_positional_tag_filter() {
        let filter = positional::tag("billing");
        let mut todo = todo_with("t", None, &[]);
        assert!(!filter.filter(&todo));
        todo.tags.push("billing".to_string());
        assert!(filter.filter(&todo));
        assert_eq!(format!("{}", filter), "tag=billing");
    }
}
