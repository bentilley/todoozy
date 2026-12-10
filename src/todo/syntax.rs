use crate::todo::Metadata;
use derive_builder::Builder;
use nom::{
    branch::alt,
    bytes::complete::{is_not, tag, take_until},
    character::complete::{line_ending, multispace1, one_of, space0},
    combinator::{eof, opt, peek, recognize},
    error::{ErrorKind, ParseError},
    multi::{fold_many1, many0},
    sequence::{delimited, preceded, tuple},
    IResult, InputTakeAtPosition,
};

#[derive(Debug, PartialEq)]
pub enum Error<I> {
    Nom(I, ErrorKind),
    Parser(String),
}

impl<I> ParseError<I> for Error<I> {
    fn from_error_kind(input: I, kind: ErrorKind) -> Self {
        Error::Nom(input, kind)
    }

    fn append(_: I, _: ErrorKind, other: Self) -> Self {
        other
    }
}

impl<I: std::fmt::Debug> std::fmt::Display for Error<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Nom(input, kind) => write!(f, "parse error ({:?}): {:?}", kind, input),
            Error::Parser(msg) => write!(f, "parse error: {}", msg),
        }
    }
}

fn uppercase(i: &str) -> IResult<&str, char, Error<&str>> {
    let chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let (i, c) = one_of(chars)(i)?;
    Ok((i, c))
}

fn priority(i: &str) -> IResult<&str, char, Error<&str>> {
    delimited(tag("("), uppercase, tag(")"))(i)
}

/// A `(X)` priority as a standalone token: like tags and metadata, it can
/// appear anywhere in the title or description and is extracted rather
/// than kept as text. Must be followed by whitespace or end of input so
/// `(AB)` / `(A),` remain plain words.
fn priority_word(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    let (i, _) = space0(i)?;
    let (i, p) = priority(i)?;
    let (i, _) = peek(alt((multispace1, eof)))(i)?;
    Ok((i, Word::Priority(p)))
}

#[derive(Debug, PartialEq)]
enum Word<'a> {
    Tag(&'a str),
    Priority(char),
    Metadata((&'a str, &'a str)),
    Plain(&'a str),
    Raw(&'a str),
}

fn todo_tag(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    let (i, _) = space0(i)?;
    // Greedy up to whitespace, reserving the syntax-significant chars:
    // backtick (raw strings) and colon (metadata).
    let (i, t) = preceded(tag("+"), is_not(" \t\r\n`:"))(i)?;
    Ok((i, Word::Tag(t)))
}

fn non_whitespace(input: &str) -> IResult<&str, &str, Error<&str>> {
    input.split_at_position1_complete(char::is_whitespace, ErrorKind::Alpha)
}

fn raw_string(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    let (i, r) = recognize(tuple((space0, delimited(tag("`"), is_not("`"), tag("`")))))(i)?;
    Ok((i, Word::Raw(r)))
}

fn metadata(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    let (i, _) = space0(i)?;
    let (i, key) = is_not(": \t\r\n")(i)?;
    let (i, _) = tag(":")(i)?;
    let (i, value) = non_whitespace(i)?;
    Ok((i, Word::Metadata((key, value))))
}

fn plain(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    let (i, p) = recognize(tuple((space0, is_not(" \t\r\n"))))(i)?;
    Ok((i, Word::Plain(p)))
}

// TODO (C) Support quoted metadata values in the comment word grammar +parser +project
//
// Metadata values currently end at the first whitespace (`non_whitespace`
// below), so a value containing spaces cannot be written to a comment:
// `closed:"no longer needed"` parses as metadata `closed:"no` and leaks
// `needed"` into the title text. This blocks recording closure reasons on
// todo comments (see the closed-with-comment workflows built on the tdz
// tag/metadata commands - their TODOs are in src/cli/tag/mod.rs,
// src/cli/args.rs, and src/cli/todo/remove.rs).
//
// In `metadata()` below: when the value begins with a double quote, scan to
// the closing quote and use its contents as the value. Bare values keep the
// current whitespace-terminated behaviour. No escape handling: a quoted
// value cannot contain '"'. Backticks remain the separate literal-escape
// mechanism (raw_string) and are unaffected.
//
// Ref safety: metadata never feeds a todo's ref (path + title), so this
// cannot change any existing todo's ref.
//
// Related: quoted *filter* values are tracked separately - see the TODO
// "Support quoted strings in filter values" in src/todo/filter/parser.rs.

fn word(i: &str) -> IResult<&str, Word<'_>, Error<&str>> {
    alt((raw_string, todo_tag, priority_word, metadata, plain))(i)
}

fn text(i: &str) -> IResult<&str, Vec<Word<'_>>, Error<&str>> {
    fold_many1(word, Vec::new, |mut acc: Vec<_>, item| {
        acc.push(item);
        acc
    })(i)
}

fn text_line(i: &str) -> IResult<&str, Vec<Word<'_>>, Error<&str>> {
    let (i, mut words) = text(i)?;
    let (i, ws) = recognize(many0(line_ending))(i)?;
    if !ws.is_empty() {
        words.push(Word::Plain(ws));
    }
    Ok((i, words))
}

fn raw_string_multiline(i: &str) -> IResult<&str, Vec<Word<'_>>, Error<&str>> {
    let (i, _) = tag("```")(i)?;
    let (i, _) = line_ending(i)?;
    let (i, text) = take_until("```")(i)?;
    let (i, _) = tag("```")(i)?;
    let (i, ws) = many0(line_ending)(i)?;
    let mut v = vec![Word::Raw(text)];
    if ws.len() > 1 {
        ws[0..ws.len() - 1].iter().for_each(|l| {
            v.push(Word::Plain(*l));
        });
    }
    Ok((i, v))
}

fn text_multiline(i: &str) -> IResult<&str, Vec<Vec<Word<'_>>>, Error<&str>> {
    fold_many1(
        alt((raw_string_multiline, text_line)),
        Vec::new,
        |mut acc: Vec<_>, item| {
            acc.push(item);
            acc
        },
    )(i)
}

#[derive(Builder, Clone, Debug, Default, PartialEq)]
pub struct TodoInfo {
    #[builder(default)]
    pub priority: Option<char>,

    /// Priorities beyond the first, in source order. For reporting.
    #[builder(default)]
    pub extra_priorities: Vec<char>,

    #[builder(default)]
    pub title: String,
    #[builder(default)]
    pub description: Option<String>,

    #[builder(default)]
    pub tags: Vec<String>,

    #[builder(default)]
    pub metadata: Metadata,
}

impl TryFrom<&str> for TodoInfo {
    type Error = Error<String>;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match todo(value) {
            Ok((_, t)) => Ok(t),
            Err(nom::Err::Error(e)) | Err(nom::Err::Failure(e)) => {
                Err(Error::Parser(format!("{:?}", e)))
            }
            Err(nom::Err::Incomplete(_)) => Err(Error::Parser("Incomplete input".to_string())),
        }
    }
}

pub fn todo(s: &str) -> IResult<&str, TodoInfo, Error<&str>> {
    let (i, text) = opt(text)(s)?;

    let mut title = String::new();
    let mut priority: Option<char> = None;
    let mut extra_priorities: Vec<char> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let mut metadata = Metadata::new();

    if let Some(text) = text {
        for word in text {
            match word {
                Word::Plain(p) => title.push_str(p),
                Word::Raw(r) => title.push_str(r),
                Word::Priority(c) => {
                    if priority.is_none() {
                        priority = Some(c);
                    } else {
                        extra_priorities.push(c);
                    }
                }
                Word::Tag(t) => tags.push(t.to_owned()),
                Word::Metadata((k, v)) => {
                    // Metadata keys starting with an underscore are reserved for internal use.
                    if !k.starts_with("_") {
                        metadata.set(k, v);
                    }
                }
            }
        }
    }

    let (i, _) = many0(line_ending)(i)?;

    let (i, body) = opt(text_multiline)(i)?;
    let description = match body {
        Some(lines) => {
            let mut description = String::new();
            for line in lines {
                for word in line {
                    match word {
                        Word::Plain(p) => description.push_str(p),
                        Word::Raw(r) => description.push_str(r),
                        Word::Priority(c) => {
                            if priority.is_none() {
                                priority = Some(c);
                            } else {
                                extra_priorities.push(c);
                            }
                        }
                        Word::Tag(t) => tags.push(t.to_owned()),
                        Word::Metadata((k, v)) => {
                            // Metadata keys starting with an underscore are reserved for internal use.
                            if !k.starts_with("_") {
                                metadata.set(k, v);
                            }
                        }
                    }
                }
            }
            Some(description.trim().to_string())
        }
        None => None,
    };

    // Deduplicate tags while preserving insertion order
    let mut seen = std::collections::HashSet::new();
    tags.retain(|t| seen.insert(t.clone()));

    Ok((
        i,
        TodoInfoBuilder::default()
            .priority(priority)
            .extra_priorities(extra_priorities)
            .title(title.trim().to_string())
            .description(description)
            .tags(tags)
            .metadata(metadata)
            .build()
            .unwrap(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uppercase() {
        assert_eq!(uppercase("A"), Ok(("", 'A')));
        assert_eq!(
            uppercase("a"),
            Err(nom::Err::Error(Error::Nom("a", ErrorKind::OneOf)))
        );
        let (i, c) = uppercase("ABC").unwrap();
        assert_eq!(i, "BC");
        assert_eq!(c, 'A')
    }

    #[test]
    fn test_priority() {
        assert_eq!(priority("(A) "), Ok((" ", 'A')));
        assert_eq!(
            priority("(a)"),
            Err(nom::Err::Error(Error::Nom("a)", ErrorKind::OneOf)))
        );
        assert_eq!(
            priority("(A]"),
            Err(nom::Err::Error(Error::Nom("]", ErrorKind::Tag)))
        );
    }

    #[test]
    fn test_priority_word() {
        assert_eq!(
            priority_word("(A) rest"),
            Ok((" rest", Word::Priority('A')))
        );
        assert_eq!(priority_word(" (Z)"), Ok(("", Word::Priority('Z'))));
        // Not a standalone token: falls through to plain words.
        assert!(priority_word("(AB) rest").is_err());
        assert!(priority_word("(A), rest").is_err());
    }

    #[test]
    fn test_tag_parser() {
        assert_eq!(todo_tag("+test"), Ok(("", Word::Tag("test"))));
        assert_eq!(
            todo_tag("+test something"),
            Ok((" something", Word::Tag("test")))
        );
        assert_eq!(
            todo_tag("test"),
            Err(nom::Err::Error(Error::Nom("test", ErrorKind::Tag)))
        );
    }

    #[test]
    fn test_non_whitespace() {
        assert_eq!(non_whitespace("Hello, World!"), Ok((" World!", "Hello,")));
        assert_eq!(
            non_whitespace(" Hello, World!"),
            Err(nom::Err::Error(Error::Nom(
                " Hello, World!",
                ErrorKind::Alpha
            )))
        );
    }

    #[test]
    fn test_raw_string() {
        assert_eq!(
            raw_string("`Hello, World!`"),
            Ok(("", Word::Raw("`Hello, World!`")))
        );
        assert_eq!(raw_string("`:`"), Ok(("", Word::Raw("`:`"))));
        assert_eq!(
            raw_string("`Hello, World!"),
            Err(nom::Err::Error(Error::Nom("", ErrorKind::Tag)))
        );
        assert_eq!(
            raw_string("Hello, World!`"),
            Err(nom::Err::Error(Error::Nom(
                "Hello, World!`",
                ErrorKind::Tag
            )))
        );
    }

    #[test]
    fn test_metadata() {
        assert_eq!(
            metadata("key:value"),
            Ok(("", Word::Metadata(("key", "value"))))
        );
        assert_eq!(
            metadata("9@$,,afs&*:()()23,;."),
            Ok(("", Word::Metadata(("9@$,,afs&*", "()()23,;."))))
        );
        assert_eq!(
            metadata("key: value"),
            Err(nom::Err::Error(Error::Nom(" value", ErrorKind::Alpha)))
        );
        assert_eq!(
            metadata("key value"),
            Err(nom::Err::Error(Error::Nom(" value", ErrorKind::Tag)))
        );
    }

    #[test]
    fn test_plain() {
        assert_eq!(
            plain("Hello, World!"),
            Ok((" World!", Word::Plain("Hello,")))
        );
        assert_eq!(
            plain(" Hello, World!"),
            Ok((" World!", Word::Plain(" Hello,")))
        );
        assert_eq!(
            plain("Sometimes\tnothing"),
            Ok(("\tnothing", Word::Plain("Sometimes")))
        );
        assert_eq!(plain("Nospace"), Ok(("", Word::Plain("Nospace"))));
        assert_eq!(
            plain(""),
            Err(nom::Err::Error(Error::Nom("", ErrorKind::IsNot)))
        );
    }

    #[test]
    fn test_word() {
        assert_eq!(word("word +tag"), Ok((" +tag", Word::Plain("word"))));
        assert_eq!(word(" word +tag"), Ok((" +tag", Word::Plain(" word"))));
        assert_eq!(word("Nospace"), Ok(("", Word::Plain("Nospace"))));
        assert_eq!(word("+tag"), Ok(("", Word::Tag("tag"))));
        assert_eq!(word(" +tag"), Ok(("", Word::Tag("tag"))));
        assert_eq!(word("+tag word"), Ok((" word", Word::Tag("tag"))));
        assert_eq!(
            word("key:value word"),
            Ok((" word", Word::Metadata(("key", "value"))))
        );
    }

    #[test]
    fn test_text() {
        assert_eq!(
            text("Hello, World!"),
            Ok(("", vec![Word::Plain("Hello,"), Word::Plain(" World!"),]))
        );
        assert_eq!(
            text("Hello, World! +tag1 +tag2"),
            Ok((
                "",
                vec![
                    Word::Plain("Hello,"),
                    Word::Plain(" World!"),
                    Word::Tag("tag1"),
                    Word::Tag("tag2"),
                ]
            ))
        );
        assert_eq!(
            text("Hello, World! test:data"),
            Ok((
                "",
                vec![
                    Word::Plain("Hello,"),
                    Word::Plain(" World!"),
                    Word::Metadata(("test", "data")),
                ]
            ))
        );
        assert_eq!(
            text(""),
            Err(nom::Err::Error(Error::Nom("", ErrorKind::Many1)))
        );
    }

    #[test]
    fn test_text_line() {
        assert_eq!(
            text_line("Hello, World! +tag1 +tag2\n\n"),
            Ok((
                "",
                vec![
                    Word::Plain("Hello,"),
                    Word::Plain(" World!"),
                    Word::Tag("tag1"),
                    Word::Tag("tag2"),
                    Word::Plain("\n\n"),
                ]
            ))
        );
    }

    #[test]
    fn test_raw_string_multiline() {
        assert_eq!(
            raw_string_multiline("```\nHello, World!\n```"),
            Ok(("", vec![Word::Raw("Hello, World!\n")]))
        );
        // With trailing newline
        assert_eq!(
            raw_string_multiline("```\nHello, World!\n```\n"),
            Ok(("", vec![Word::Raw("Hello, World!\n")]))
        );
        // With indentation
        assert_eq!(
            raw_string_multiline("```\nList:\n  - item 1\n  - item2\n```"),
            Ok(("", vec![Word::Raw("List:\n  - item 1\n  - item2\n")]))
        );
    }

    #[test]
    fn test_raw_string_multiline_with_backtick_in_content() {
        assert_eq!(
            raw_string_multiline("```\nUse `code` in raw string\n```"),
            Ok(("", vec![Word::Raw("Use `code` in raw string\n")]))
        );
    }

    #[test]
    fn test_text_multiline() {
        assert_eq!(
            text_multiline("Hello, World! +tag1 +tag2\n\nAnother line. meta:data"),
            Ok((
                "",
                vec![
                    vec![
                        Word::Plain("Hello,"),
                        Word::Plain(" World!"),
                        Word::Tag("tag1"),
                        Word::Tag("tag2"),
                        Word::Plain("\n\n"),
                    ],
                    vec![
                        Word::Plain("Another"),
                        Word::Plain(" line."),
                        Word::Metadata(("meta", "data")),
                    ],
                ]
            ))
        );
        assert_eq!(
            text_multiline("Test raw colon.\nThis contains raw `:`."),
            Ok((
                "",
                vec![
                    vec![
                        Word::Plain("Test"),
                        Word::Plain(" raw"),
                        Word::Plain(" colon."),
                        Word::Plain("\n"),
                    ],
                    vec![
                        Word::Plain("This"),
                        Word::Plain(" contains"),
                        Word::Plain(" raw"),
                        Word::Raw(" `:`"),
                        Word::Plain("."),
                    ],
                ]
            ))
        );
        assert_eq!(
            text_multiline(
                r##"Here is some text with `:` in a multiline raw string.

```
Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
),
```
"##
            ),
            Ok((
                "",
                vec![
                    vec![
                        Word::Plain("Here"),
                        Word::Plain(" is"),
                        Word::Plain(" some"),
                        Word::Plain(" text"),
                        Word::Plain(" with"),
                        Word::Raw(" `:`"),
                        Word::Plain(" in"),
                        Word::Plain(" a"),
                        Word::Plain(" multiline"),
                        Word::Plain(" raw"),
                        Word::Plain(" string."),
                        Word::Plain("\n\n"),
                    ],
                    vec![Word::Raw(
                        r##"Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
),
"##
                    ),],
                ]
            ))
        );
        assert_eq!(
            text_multiline(
                r##"Here is some text with `:` in a multiline raw string.

```
Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
),
```

And here is some text that follows.
"##
            ),
            Ok((
                "",
                vec![
                    vec![
                        Word::Plain("Here"),
                        Word::Plain(" is"),
                        Word::Plain(" some"),
                        Word::Plain(" text"),
                        Word::Plain(" with"),
                        Word::Raw(" `:`"),
                        Word::Plain(" in"),
                        Word::Plain(" a"),
                        Word::Plain(" multiline"),
                        Word::Plain(" raw"),
                        Word::Plain(" string."),
                        Word::Plain("\n\n"),
                    ],
                    vec![
                        Word::Raw(
                            r##"Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
),
"##
                        ),
                        Word::Plain("\n"),
                    ],
                    vec![
                        Word::Plain("And"),
                        Word::Plain(" here"),
                        Word::Plain(" is"),
                        Word::Plain(" some"),
                        Word::Plain(" text"),
                        Word::Plain(" that"),
                        Word::Plain(" follows."),
                        Word::Plain("\n"),
                    ],
                ]
            ))
        );
    }

    #[test]
    fn test_todo() {
        assert_eq!(
            todo("This is a test todo"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("This is a test todo".to_string())
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo("(A) This is a test todo"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("This is a test todo".to_string())
                    .priority(Some('A'))
                    .build()
                    .unwrap()
            ))
        );
        // Legacy `#<id>` tokens are no longer special: the token stays in
        // the title, but the priority still parses (priorities are extracted
        // from anywhere in the title).
        assert_eq!(
            todo("#123 (A) This is a test todo"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("#123 This is a test todo".to_string())
                    .priority(Some('A'))
                    .build()
                    .unwrap()
            ))
        );
        // Priorities are tokens like tags/metadata: any position works.
        assert_eq!(
            todo("Fix the bug (B) soon +urgent"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Fix the bug soon".to_string())
                    .priority(Some('B'))
                    .tags(vec!["urgent".to_string()])
                    .build()
                    .unwrap()
            ))
        );
        // First priority wins; later priorities are surfaced as extras.
        assert_eq!(
            todo("Do (A) the (C) thing `(B)`"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Do the thing `(B)`".to_string())
                    .priority(Some('A'))
                    .extra_priorities(vec!['C'])
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo("(A) Test todo +tag1 +tag2 key:value"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .priority(Some('A'))
                    .tags(vec!["tag1".to_string(), "tag2".to_string()])
                    .metadata(
                        vec![("key".to_string(), "value".to_string())]
                            .into_iter()
                            .collect()
                    )
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r#"(A) Test todo +tag1

This is a test todo with a description. more:data

With multiple paragraphs, and some paragraphs that contain tags. +extra"#
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .priority(Some('A'))
                    .tags(vec!["tag1".to_string(), "extra".to_string()])
                    .metadata(
                        vec![("more".to_string(), "data".to_string())]
                            .into_iter()
                            .collect()
                    )
                    .description(Some(
                        "This is a test todo with a description.\n\nWith multiple paragraphs, and some paragraphs that contain tags."
                            .to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r#"(A) Test todo +tag1

- Can it handle indented lines?
  - Yes, it can. +extra"#
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .priority(Some('A'))
                    .tags(vec!["tag1".to_string(), "extra".to_string()])
                    .description(Some(
                        "- Can it handle indented lines?\n  - Yes, it can.".to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r#"#3 (C) Meta data parsing interferes with code in todos +bug

This code needs to be in some kind of escaped string so that it can be parsed correctly because
it contains `:` characters which immediately flip the parser into metadata munching."#
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("#3 Meta data parsing interferes with code in todos".to_string())
                    .priority(Some('C'))
                    .tags(vec!["bug".to_string()])
                    .description(Some(
                        "This code needs to be in some kind of escaped string so that it can be parsed correctly because\nit contains `:` characters which immediately flip the parser into metadata munching.".to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r##"#3 (C) Meta data parsing interferes with code in todos +bug

```
Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
    Style::new().fg(Color::Red),
),
```
"##
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("#3 Meta data parsing interferes with code in todos".to_string())
                    .priority(Some('C'))
                    .tags(vec!["bug".to_string()])
                    .description(Some(
                        r##"Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
    Style::new().fg(Color::Red),
),"##
                            .to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r##"#3 (C) Meta data parsing interferes with code in todos +bug

```
Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
    Style::new().fg(Color::Red),
),
```

Not sure what the solution is yet, as lots of languages use `:` in their syntax so taking it on
a case by case basis feels impossible.
"##
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("#3 Meta data parsing interferes with code in todos".to_string())
                    .priority(Some('C'))
                    .tags(vec!["bug".to_string()])
                    .description(Some(
                        r##"Span::styled(
    format!("#{} ", todo_item.todo.id.unwrap_or(0)),
    Style::new().fg(Color::Red),
),

Not sure what the solution is yet, as lots of languages use `:` in their syntax so taking it on
a case by case basis feels impossible."##
                            .to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
        assert_eq!(
            todo(
                r#"
This is a description with no title, it will just look like TODO\n\nblah blah blah."#
            ),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title(String::new())
                    .description(Some(
                        "This is a description with no title, it will just look like TODO\\n\\nblah blah blah.".to_string()
                    ))
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_duplicate_tags_in_title_deduplicated() {
        // +tag appears twice in title
        let result = todo("Test todo +tag +tag +other");
        assert_eq!(
            result,
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .tags(vec!["tag".to_string(), "other".to_string()])
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_duplicate_tags_in_description_deduplicated() {
        // +tag appears twice in description only
        let result = todo("Test todo\n\nDescription +tag and +tag again");
        assert_eq!(
            result,
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .tags(vec!["tag".to_string()])
                    .description(Some("Description and again".to_string()))
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_duplicate_tags_across_title_and_description_deduplicated() {
        // +tag appears in title and again in description
        let result = todo("Test todo +tag\n\nDescription with +tag again");
        assert_eq!(
            result,
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("Test todo".to_string())
                    .tags(vec!["tag".to_string()])
                    .description(Some("Description with again".to_string()))
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_legacy_reference_token_in_title() {
        // Legacy `&<id>` tokens are no longer special: they parse as title text.
        assert_eq!(
            todo("&43 Reference title +tag"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("&43 Reference title".to_string())
                    .tags(vec!["tag".to_string()])
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_legacy_reference_token_with_priority() {
        // As with `#<id>`: the token stays in the title, but the priority
        // still parses.
        assert_eq!(
            todo("&43 (A) Reference with priority"),
            Ok((
                "",
                TodoInfoBuilder::default()
                    .title("&43 Reference with priority".to_string())
                    .priority(Some('A'))
                    .build()
                    .unwrap()
            ))
        );
    }

    #[test]
    fn test_todo_extra_priorities() {
        // Every priority after the first is surfaced, in source order.
        let (_, info) = todo("(A) Title (C) more (B)").unwrap();
        assert_eq!(info.priority, Some('A'));
        assert_eq!(info.extra_priorities, vec!['C', 'B']);
    }

    #[test]
    fn test_todo_extra_priorities_across_title_and_description() {
        // A priority in the description only becomes an extra if the title
        // already had one; the title always wins.
        let (_, info) = todo("(A) Title\n\nBody text (D) here").unwrap();
        assert_eq!(info.priority, Some('A'));
        assert_eq!(info.extra_priorities, vec!['D']);

        let (_, info) = todo("Title\n\nBody text (D) here").unwrap();
        assert_eq!(info.priority, Some('D'));
        assert!(info.extra_priorities.is_empty());
    }

    #[test]
    fn test_todo_duplicate_metadata_keys_in_title() {
        // Multiple depends:X in title should collect into a list
        let result = todo("#43 Implement auth depends:42 depends:41");
        assert!(result.is_ok());
        let (_, info) = result.unwrap();
        assert_eq!(info.title, "#43 Implement auth");
        assert_eq!(
            info.metadata.get("depends"),
            Some(vec!["42".to_string(), "41".to_string()].as_slice())
        );
    }

    #[test]
    fn test_todo_duplicate_metadata_keys_across_title_and_description() {
        // depends:X in title and another in description
        let result = todo("#43 Implement auth depends:42\n\nNeed to also depends:41");
        assert!(result.is_ok());
        let (_, info) = result.unwrap();
        assert_eq!(
            info.metadata.get("depends"),
            Some(vec!["42".to_string(), "41".to_string()].as_slice())
        );
    }

    #[test]
    fn test_todo_mixed_single_and_multi_value_metadata() {
        // Mix of single-value and multi-value metadata
        let result = todo("Test todo priority:high depends:1 depends:2 owner:alice");
        assert!(result.is_ok());
        let (_, info) = result.unwrap();

        // Single-value keys
        assert_eq!(info.metadata.get("priority").unwrap()[0], "high");
        assert_eq!(info.metadata.get("owner").unwrap()[0], "alice");

        // Multi-value key
        assert_eq!(
            info.metadata.get("depends"),
            Some(vec!["1".to_string(), "2".to_string()].as_slice())
        );
    }
}
