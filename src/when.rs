//! Times on a card. A day, a time on the clock of one place, or an exact moment, and never a mix of them.

use std::fmt;
use std::str::FromStr;

use jiff::fmt::temporal::DateTimeParser;
use jiff::tz::OffsetConflict;
use jiff::{Timestamp, Zoned, civil};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum When {
    /// `2026-12-26`. The same day for everyone, wherever they are.
    Day(civil::Date),
    /// `2026-12-26T19:00:00-05:00[America/New_York]` (RFC 9557). The clock time and the place are what was
    /// meant: if the zone's rules have changed since, the clock time stays and the offset gives way.
    Local(Zoned),
    /// `2026-12-27T00:00:00Z`. Something that happened, or happens everywhere at once.
    Moment(Timestamp),
}

#[derive(Debug, PartialEq, Eq)]
pub struct BadWhen;

impl fmt::Display for BadWhen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a day, a time with its zone, or an exact moment")
    }
}

impl std::error::Error for BadWhen {}

static LOCAL: DateTimeParser =
    DateTimeParser::new().offset_conflict(OffsetConflict::AlwaysTimeZone);

impl FromStr for When {
    type Err = BadWhen;

    fn from_str(s: &str) -> Result<Self, BadWhen> {
        // A clock time without a place parses as a day in jiff, so the form decides first.
        if s.contains('[') {
            LOCAL.parse_zoned(s).map(When::Local).map_err(|_| BadWhen)
        } else if s.contains(['T', 't', ' ']) {
            s.parse().map(When::Moment).map_err(|_| BadWhen)
        } else {
            s.parse().map(When::Day).map_err(|_| BadWhen)
        }
    }
}

impl fmt::Display for When {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            When::Day(d) => d.fmt(f),
            When::Local(z) => z.fmt(f),
            When::Moment(t) => t.fmt(f),
        }
    }
}

impl TryFrom<String> for When {
    type Error = BadWhen;

    fn try_from(s: String) -> Result<Self, BadWhen> {
        s.parse()
    }
}

impl From<When> for String {
    fn from(w: When) -> String {
        w.to_string()
    }
}
