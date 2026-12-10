use super::{
    error::Result, Conjunction, Disjunction, Filter, Negation, Property, PropertyFilter, Relation,
};
use nom::{
    branch::alt,
    bytes::complete::{is_not, tag, take_while1},
    character::complete::{char, space0, space1},
    combinator::{all_consuming, cut, opt, value},
    error::{context, VerboseError},
    multi::many0,
    sequence::{delimited, tuple},
};

type IResult<'a, O> = nom::IResult<&'a str, O, VerboseError<&'a str>>;

fn property(i: &str) -> IResult<'_, Property> {
    context(
        "property (file, priority, tag, creation_date, completion_date, title, path, metadata:<key>)",
        alt((
            value(Property::File, tag("file")),
            value(Property::Priority, tag("priority")),
            value(Property::Tag, tag("tag")),
            value(Property::CreationDate, tag("creation_date")),
            value(Property::CompletionDate, tag("completion_date")),
            value(Property::Title, tag("title")),
            value(Property::Path, tag("path")),
            metadata_property,
        )),
    )(i)
}

/// Parse `metadata:<key>`; the key runs until a relation character or
/// whitespace (the relation and value are parsed by `property_filter`).
fn metadata_property(i: &str) -> IResult<'_, Property> {
    let (i, _) = tag("metadata:")(i)?;
    let (i, key) = cut(take_while1(|c: char| !"=!<>()~^ \t".contains(c)))(i)?;
    Ok((i, Property::Metadata(key.to_owned())))
}

fn relation(i: &str) -> IResult<'_, Relation> {
    context(
        "relation (=, !=, >, >=, <, <=, ~, ^=)",
        alt((
            value(Relation::Equal, tag("=")),
            value(Relation::NotEqual, tag("!=")),
            value(Relation::GreaterEqual, tag(">=")),
            value(Relation::Greater, tag(">")),
            value(Relation::LessEqual, tag("<=")),
            value(Relation::Less, tag("<")),
            value(Relation::Contains, tag("~")),
            value(Relation::Prefix, tag("^=")),
        )),
    )(i)
}

// TODO (D) Support quoted strings in filter values +parser +project
//
// Values are delimited by whitespace (see `is_not(" )")` below), so values
// containing spaces cannot be expressed, e.g. `title=fix login bug` or
// `path^=docs/my notes`. Recognize quoted values and strip the quotes.
//
// This gates filtering on multi-word metadata values: once the tdz
// tag/metadata commands land (see their TODOs in src/cli/tag/mod.rs and
// src/cli/args.rs), users can record closure reasons like
// `closed:"no longer needed"` on todo comments, but `closed~"no longer"
// is not expressible until this is done. Double-quoted values only, no
// escape handling, to match the comment word grammar (see the TODO
// "Support quoted metadata values in the comment word grammar" in
// src/todo/syntax.rs).
fn property_filter(i: &str) -> IResult<'_, PropertyFilter> {
    let (i, p) = context("property filter", property)(i)?;
    let (i, r) = cut(relation)(i)?;
    let (i, v) = cut(context("filter value", is_not(" )")))(i)?;
    Ok((
        i,
        PropertyFilter {
            property: p,
            relation: r,
            value: v.to_owned(),
        },
    ))
}

fn and(i: &str) -> IResult<'_, &str> {
    delimited(space0, tag("and"), space1)(i)
}

fn or(i: &str) -> IResult<'_, &str> {
    delimited(space0, tag("or"), space1)(i)
}

fn term(i: &str) -> IResult<'_, Box<dyn Filter>> {
    let (i, f) = property_filter(i)?;
    Ok((i, Box::new(f)))
}

fn parens(i: &str) -> IResult<'_, Box<dyn Filter>> {
    delimited(space0, delimited(char('('), conjunction, char(')')), space0)(i)
}

fn not(i: &str) -> IResult<'_, &str> {
    delimited(space0, tag("not"), space1)(i)
}

fn clause(i: &str) -> IResult<'_, Box<dyn Filter>> {
    let (i, n) = opt(not)(i)?;
    let (i, f) = alt((parens, term))(i)?;
    if n.is_some() {
        Ok((i, Box::new(Negation { filter: f })))
    } else {
        Ok((i, f))
    }
}

fn disjunction(i: &str) -> IResult<'_, Box<dyn Filter>> {
    let (i, s) = clause(i)?;
    let (i, exprs) = many0(tuple((or, clause)))(i)?;
    let mut filter = Disjunction { filters: vec![s] };
    for (_, s) in exprs {
        filter.filters.push(s);
    }
    Ok((i, Box::new(filter)))
}

fn conjunction(i: &str) -> IResult<'_, Box<dyn Filter>> {
    let (i, s) = disjunction(i)?;
    let (i, exprs) = many0(tuple((and, disjunction)))(i)?;
    let mut filter = Conjunction { filters: vec![s] };
    for (_, s) in exprs {
        filter.filters.push(s);
    }
    Ok((i, Box::new(filter)))
}

pub fn parse_expression(filter_def: &str) -> Result<Box<dyn Filter>> {
    match all_consuming(conjunction)(filter_def) {
        Ok((_, f)) => Ok(f),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::{Location, Todo, TodoInfoBuilder};

    #[test]
    fn test_property() {
        assert_eq!(property("file"), Ok(("", Property::File)));
        assert_eq!(property("priority"), Ok(("", Property::Priority)));
        assert_eq!(property("tag"), Ok(("", Property::Tag)));
        assert_eq!(property("creation_date"), Ok(("", Property::CreationDate)));
        assert_eq!(
            property("completion_date"),
            Ok(("", Property::CompletionDate))
        );
    }

    #[test]
    fn test_relation() {
        assert_eq!(relation("="), Ok(("", Relation::Equal)));
        assert_eq!(relation("!="), Ok(("", Relation::NotEqual)));
        assert_eq!(relation(">"), Ok(("", Relation::Greater)));
        assert_eq!(relation(">="), Ok(("", Relation::GreaterEqual)));
        assert_eq!(relation("<"), Ok(("", Relation::Less)));
        assert_eq!(relation("<="), Ok(("", Relation::LessEqual)));
        assert_eq!(relation("~"), Ok(("", Relation::Contains)));
        assert_eq!(relation("^="), Ok(("", Relation::Prefix)));
    }

    #[test]
    fn test_new_property_filters() {
        assert_eq!(
            property_filter("title~fixme"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::Title,
                    relation: Relation::Contains,
                    value: "fixme".to_owned()
                }
            ))
        );
        assert_eq!(
            property_filter("path^=src/auth"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::Path,
                    relation: Relation::Prefix,
                    value: "src/auth".to_owned()
                }
            ))
        );
        assert_eq!(
            property_filter("metadata:assignee=john"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::Metadata("assignee".to_owned()),
                    relation: Relation::Equal,
                    value: "john".to_owned()
                }
            ))
        );
        assert_eq!(
            property_filter("metadata:assignee!=john"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::Metadata("assignee".to_owned()),
                    relation: Relation::NotEqual,
                    value: "john".to_owned()
                }
            ))
        );
    }

    #[test]
    fn test_property_filter() {
        assert_eq!(
            property_filter("tag=Test"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::Tag,
                    relation: Relation::Equal,
                    value: "Test".to_owned()
                }
            ))
        );
        assert_eq!(
            property_filter("file=Test"),
            Ok((
                "",
                PropertyFilter {
                    property: Property::File,
                    relation: Relation::Equal,
                    value: "Test".to_owned()
                }
            ))
        );
    }

    #[test]
    fn test_and() {
        assert_eq!(and("and "), Ok(("", "and")));
        assert_eq!(and(" and "), Ok(("", "and")));
        assert_eq!(and("  and  "), Ok(("", "and")));
        assert_eq!(and("  and "), Ok(("", "and")));
    }

    #[test]
    fn test_or() {
        assert_eq!(or("or "), Ok(("", "or")));
        assert_eq!(or(" or "), Ok(("", "or")));
        assert_eq!(or("  or  "), Ok(("", "or")));
        assert_eq!(or("  or "), Ok(("", "or")));
    }

    #[test]
    fn test_term() {
        let (i, f) = term("tag=Test").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Test".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));

        let (i, f) = term("tag=Test and tag=Else").expect("Failed to parse");
        assert_eq!(i, " and tag=Else");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Test".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
    }

    #[test]
    fn test_not() {
        assert_eq!(not("not "), Ok(("", "not")));
        assert_eq!(not(" not "), Ok(("", "not")));
        assert_eq!(not("  not  "), Ok(("", "not")));
        assert_eq!(not("  not "), Ok(("", "not")));
    }

    #[test]
    fn test_clause() {
        let (i, f) = clause("tag=Test").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Test".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));

        let (i, f) = clause("not tag=Test").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Else".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));

        let (i, f) = clause("not (tag=Test)").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Else".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));

        let (i, f) = clause("not (tag=Test and tag=Else)").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Test".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));

        let (i, f) = clause("not (tag=Test or tag=Else)").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["Test".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));
    }

    #[test]
    fn test_disjunction() {
        let (i, f) = disjunction("tag=p1 or tag=p2").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
    }

    #[test]
    fn test_conjunction() {
        let (i, f) = conjunction("priority=A").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('A'))
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('B'))
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) = conjunction("tag=p1 and tag=p2").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) = conjunction("tag=p1 or tag=p2").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default().build().unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) = conjunction("tag=p1 and tag=p2 or tag=p3").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p3".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) =
            conjunction("(tag=A and tag=B) and (tag=C and tag=D)").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec![
                    "A".to_owned(),
                    "B".to_owned(),
                    "C".to_owned(),
                    "D".to_owned(),
                ])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["A".to_owned(), "B".to_owned(), "C".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) = conjunction("(tag=p1 and tag=p2) or tag=p3").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p3".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p3".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) =
            conjunction("(tag=p1 and (tag=p2 or tag=p3)) or tag=p4").expect("Failed to parse");
        assert_eq!(i, "");
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p2".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned(), "p3".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p4".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(f.filter(&todo));
        let todo = Todo::new(
            TodoInfoBuilder::default()
                .tags(vec!["p1".to_owned()])
                .build()
                .unwrap(),
            Location::default(),
        );
        assert!(!f.filter(&todo));

        let (i, f) = conjunction("creation_date>=2024-08-22").expect("Failed to parse");
        assert_eq!(i, "");
        let make_todo_with_creation_date = |date: chrono::NaiveDate| {
            let mut todo = Todo::new(
                TodoInfoBuilder::default().build().unwrap(),
                Location::default(),
            );
            todo.creation_date = Some(date.and_hms_opt(0, 0, 0).unwrap().and_utc());
            todo
        };
        let todo =
            make_todo_with_creation_date(chrono::NaiveDate::from_ymd_opt(2024, 08, 23).unwrap());
        assert!(f.filter(&todo));
        let todo =
            make_todo_with_creation_date(chrono::NaiveDate::from_ymd_opt(2024, 08, 22).unwrap());
        assert!(f.filter(&todo));
        let todo =
            make_todo_with_creation_date(chrono::NaiveDate::from_ymd_opt(2024, 08, 21).unwrap());
        assert!(!f.filter(&todo));
    }

    #[test]
    fn test_parse_expression_invalid() {
        // Invalid property names
        assert_eq!(
            parse_expression("non").unwrap_err().to_string(),
            "expected property (file, priority, tag, creation_date, completion_date, title, path, metadata:<key>) at 'non'"
        );

        // Empty or whitespace-only expressions
        assert_eq!(
            parse_expression("").unwrap_err().to_string(),
            "expected property (file, priority, tag, creation_date, completion_date, title, path, metadata:<key>)"
        );

        // metadata: without a key
        assert!(parse_expression("metadata:").is_err());

        // Trailing input should be rejected
        assert_eq!(
            parse_expression("priority=A extra")
                .unwrap_err()
                .to_string(),
            "unexpected ' extra' in filter expression"
        );
    }
}
