// SPDX-License-Identifier: AGPL-3.0-or-later
//! The command line of `bakkit`: a command, options that take one value or
//! none, and positional values.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Arguments {
    pub command: String,
    pub allow_loopback_http: bool,
    pub empty_is_deleted: bool,
    pub alias: String,
    pub state: Option<String>,
    pub as_of: Option<u64>,
    pub after: Option<u64>,
    pub delay_days: Option<u32>,
    pub positional: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ArgumentError {
    NoCommand,
    UnknownOption(String),
    MissingValue(&'static str),
    NotANumber(&'static str),
}

impl Arguments {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, ArgumentError> {
        let mut arguments = arguments.into_iter();
        let mut parsed = Self {
            command: arguments.next().ok_or(ArgumentError::NoCommand)?,
            ..Self::default()
        };
        while let Some(argument) = arguments.next() {
            let mut value = |option| arguments.next().ok_or(ArgumentError::MissingValue(option));
            match argument.as_str() {
                "--allow-loopback-http" => parsed.allow_loopback_http = true,
                "--empty-is-deleted" => parsed.empty_is_deleted = true,
                "--alias" => parsed.alias = value("--alias")?,
                "--state" => parsed.state = Some(value("--state")?),
                "--as-of" => parsed.as_of = Some(number("--as-of", &value("--as-of")?)?),
                "--after" => parsed.after = Some(number("--after", &value("--after")?)?),
                "--delay-days" => {
                    parsed.delay_days = Some(number("--delay-days", &value("--delay-days")?)?);
                }
                option if option.starts_with("--") => {
                    return Err(ArgumentError::UnknownOption(argument));
                }
                _ => parsed.positional.push(argument),
            }
        }
        Ok(parsed)
    }
}

fn number<T: FromStr>(option: &'static str, text: &str) -> Result<T, ArgumentError> {
    text.parse().map_err(|_| ArgumentError::NotANumber(option))
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => f.write_str("no command given"),
            Self::UnknownOption(option) => write!(f, "unknown option {option}"),
            Self::MissingValue(option) => write!(f, "{option} needs a value"),
            Self::NotANumber(option) => write!(f, "{option} needs a number"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Arguments, ArgumentError> {
        Arguments::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_may_stand_anywhere_after_the_command() {
        let parsed = parse("restore https://example.org --as-of 7 out --alias karel").unwrap();
        assert_eq!(
            parsed,
            Arguments {
                command: "restore".into(),
                alias: "karel".into(),
                as_of: Some(7),
                positional: vec!["https://example.org".into(), "out".into()],
                ..Arguments::default()
            }
        );
    }

    #[test]
    fn the_numbers_of_the_lifecycle_commands_are_read() {
        assert_eq!(parse("events --after 12 url").unwrap().after, Some(12));
        let parsed = parse("close-account url --delay-days 30").unwrap();
        assert_eq!(parsed.delay_days, Some(30));
        assert_eq!(parsed.positional, ["url"]);
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(parse(""), Err(ArgumentError::NoCommand));
        assert_eq!(
            parse("backup --state"),
            Err(ArgumentError::MissingValue("--state"))
        );
        assert_eq!(
            parse("restore --as-of soon"),
            Err(ArgumentError::NotANumber("--as-of"))
        );
        assert_eq!(
            parse("close-account --delay-days -1"),
            Err(ArgumentError::NotANumber("--delay-days"))
        );
        assert_eq!(
            parse("backup --force x"),
            Err(ArgumentError::UnknownOption("--force".into()))
        );
    }
}
