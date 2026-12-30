//! A card: what an app says about one of its things, for another app to draw.

use std::collections::HashSet;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use jiff::{Timestamp, Zoned, civil};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Link, When};

/// The largest card that is read or sent, in bytes.
pub const MAX: usize = 64 * 1024;
/// The format this library writes, and the only one it reads.
const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    card: u32,
    /// Where the thing lives. A card without a link is only text: nothing keeps it live.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    /// The one line that is always shown.
    pub title: String,
    /// The one thing that matters about it, in a few words, such as `$4,310.00`. Shown with the title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The moment the card's content was true, for a host to say when its app is away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<Timestamp>,
    /// The MIME type of the thing itself, such as `text/calendar`.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// An icon name from the icon theme.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

/// One part of a card, top to bottom. The names are those of A2UI's basic catalog where it has the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "component")]
pub enum Part {
    Text {
        text: String,
    },
    /// A labeled value.
    Fact {
        label: String,
        value: String,
    },
    /// A labeled time. The app that draws it writes it the way its person reads times.
    Time {
        label: String,
        value: When,
    },
    CheckBox {
        id: String,
        label: String,
        value: bool,
    },
    ChoicePicker {
        id: String,
        label: String,
        options: Vec<Choice>,
        value: String,
    },
    Button {
        id: String,
        label: String,
        /// An icon name from the icon theme, for a host that shows it in place of the label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    /// A day or a time the person can change.
    DateTimeInput {
        id: String,
        label: String,
        value: When,
    },
    /// A PNG or JPEG picture.
    Image {
        data: Picture,
        /// What a screen reader says for it.
        alt: String,
    },
    /// How far something has come.
    Progress {
        label: String,
        /// 0 to 1; `None` when nobody knows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<f64>,
        /// When it will be over. The app that draws the card counts down to it by itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ends: Option<Timestamp>,
        state: State,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Paused,
    Done,
    Failed,
}

/// The bytes of a PNG or JPEG file. On a card they are base64.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Picture(Vec<u8>);

impl Picture {
    /// `None` when the bytes are neither PNG nor JPEG.
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        (png || bytes.starts_with(&[0xff, 0xd8, 0xff])).then_some(Picture(bytes))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Picture({} bytes)", self.0.len())
    }
}

impl TryFrom<String> for Picture {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        BASE64
            .decode(s)
            .ok()
            .and_then(Picture::new)
            .ok_or("not a PNG or JPEG picture in base64")
    }
}

impl From<Picture> for String {
    fn from(p: Picture) -> String {
        BASE64.encode(p.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// What the person did with a part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Press,
    Check(bool),
    Choose(String),
    /// A new day or time.
    Pick(When),
}

#[derive(Debug, PartialEq, Eq)]
pub enum BadCard {
    TooBig,
    NotACard,
    /// A format this library does not know.
    Format,
    NoTitle,
    /// Two parts with one id, or a part with an empty one.
    Ids,
    /// A picture without words for it.
    Alt,
    /// A progress value outside 0 to 1.
    Progress,
}

impl fmt::Display for BadCard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BadCard::TooBig => "the card is too big",
            BadCard::NotACard => "not a card",
            BadCard::Format => "a card in a newer format",
            BadCard::NoTitle => "the card has no title",
            BadCard::Ids => "every control on a card needs an id of its own",
            BadCard::Alt => "every picture on a card needs words for it",
            BadCard::Progress => "progress goes from 0 to 1",
        })
    }
}

impl std::error::Error for BadCard {}

/// Marks that turn the direction of the text after them, past the end of what they belong to.
fn turns(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn one_line(s: String) -> String {
    s.chars()
        .filter(|c| !turns(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A path is no icon name: a host would load the file.
fn icon_name(s: String) -> Option<String> {
    (!s.contains('/')).then_some(s)
}

impl Part {
    /// The name of the action this part offers, if it offers one.
    pub fn id(&self) -> Option<&str> {
        match self {
            Part::CheckBox { id, .. }
            | Part::ChoicePicker { id, .. }
            | Part::Button { id, .. }
            | Part::DateTimeInput { id, .. } => Some(id),
            Part::Text { .. }
            | Part::Fact { .. }
            | Part::Time { .. }
            | Part::Image { .. }
            | Part::Progress { .. } => None,
        }
    }

    /// The part with its words on one line each and only names for icons. Text keeps its lines.
    fn cleaned(mut self) -> Self {
        let tidy = |s: &mut String| *s = one_line(std::mem::take(s));
        match &mut self {
            Part::Text { text } => {
                text.retain(|c| !turns(c) && (!c.is_control() || c == '\n' || c == '\t'))
            }
            Part::Fact { label, value } => {
                tidy(label);
                tidy(value);
            }
            Part::Button { label, icon, .. } => {
                tidy(label);
                *icon = icon.take().and_then(icon_name);
            }
            Part::ChoicePicker { label, options, .. } => {
                tidy(label);
                options.iter_mut().for_each(|o| tidy(&mut o.label));
            }
            Part::Image { alt, .. } => tidy(alt),
            Part::Time { label, .. }
            | Part::CheckBox { label, .. }
            | Part::DateTimeInput { label, .. }
            | Part::Progress { label, .. } => tidy(label),
        }
        self
    }

    fn takes(&self, input: &Input) -> bool {
        match (self, input) {
            (Part::Button { .. }, Input::Press)
            | (Part::CheckBox { .. }, Input::Check(_))
            | (Part::DateTimeInput { .. }, Input::Pick(_)) => true,
            (Part::ChoicePicker { options, .. }, Input::Choose(v)) => {
                options.iter().any(|o| o.value == *v)
            }
            _ => false,
        }
    }
}

impl Card {
    pub fn new(link: Option<Link>, title: impl Into<String>) -> Self {
        Card {
            card: FORMAT,
            link,
            title: title.into(),
            value: None,
            as_of: None,
            kind: None,
            icon: None,
            parts: Vec::new(),
        }
    }

    pub fn with(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// Reads a card from anywhere, a clipboard included. Fields and parts this library does not know are left
    /// out, so a newer app can be read by an older one. A host that stores a card keeps the original bytes.
    pub fn read(bytes: &[u8]) -> Result<Self, BadCard> {
        #[derive(Deserialize)]
        struct Raw {
            card: u32,
            link: Option<Link>,
            title: String,
            value: Option<String>,
            as_of: Option<Timestamp>,
            #[serde(rename = "type")]
            kind: Option<String>,
            icon: Option<String>,
            #[serde(default)]
            parts: Vec<Value>,
        }
        if bytes.len() > MAX {
            return Err(BadCard::TooBig);
        }
        // The number is looked at first: a later format may differ in everything else.
        let value: Value = serde_json::from_slice(bytes).map_err(|_| BadCard::NotACard)?;
        match value.get("card").and_then(Value::as_u64) {
            Some(n) if n == u64::from(FORMAT) => {}
            Some(_) => return Err(BadCard::Format),
            None => return Err(BadCard::NotACard),
        }
        let raw: Raw = serde_json::from_value(value).map_err(|_| BadCard::NotACard)?;
        let card = Card {
            card: raw.card,
            link: raw.link,
            title: one_line(raw.title),
            value: raw.value.map(one_line),
            as_of: raw.as_of,
            kind: raw.kind,
            icon: raw.icon.and_then(icon_name),
            parts: raw
                .parts
                .into_iter()
                .filter_map(|p| serde_json::from_value(p).ok())
                .map(Part::cleaned)
                .collect(),
        };
        card.check()?;
        Ok(card)
    }

    pub fn write(&self) -> Result<String, BadCard> {
        self.check()?;
        let json = serde_json::to_string(self).map_err(|_| BadCard::NotACard)?;
        if json.len() > MAX {
            return Err(BadCard::TooBig);
        }
        Ok(json)
    }

    fn check(&self) -> Result<(), BadCard> {
        if self.title.trim().is_empty() {
            return Err(BadCard::NoTitle);
        }
        let mut seen = HashSet::new();
        if self
            .parts
            .iter()
            .filter_map(Part::id)
            .any(|id| id.is_empty() || !seen.insert(id))
        {
            return Err(BadCard::Ids);
        }
        for part in &self.parts {
            match part {
                Part::Image { alt, .. } if alt.trim().is_empty() => return Err(BadCard::Alt),
                Part::Progress { value: Some(v), .. } if !(0.0..=1.0).contains(v) => {
                    return Err(BadCard::Progress);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether the card offers this action and it takes this input.
    pub fn offers(&self, action: &str, input: &Input) -> bool {
        self.parts
            .iter()
            .any(|p| p.id() == Some(action) && p.takes(input))
    }

    /// What an input means for this card: `None` when the card does not offer it. A time arrives over D-Bus as
    /// a string, like a choice, and only the control says which it is.
    pub fn resolve(&self, action: &str, input: Input) -> Option<Input> {
        let part = self.parts.iter().find(|p| p.id() == Some(action))?;
        let input = match (part, input) {
            (Part::DateTimeInput { .. }, Input::Choose(s)) => Input::Pick(s.parse().ok()?),
            (_, input) => input,
        };
        part.takes(&input).then_some(input)
    }

    /// The title, and the value when there is one: `Total: $4,310.00`.
    pub fn headline(&self) -> String {
        match self.value.as_deref().filter(|v| !v.trim().is_empty()) {
            Some(value) => format!("{}: {value}", self.title),
            None => self.title.clone(),
        }
    }

    /// The card as someone would write it in a message: `Call the dentist (Dec 21, 9:00 AM)`, then its text. For
    /// the clipboard, where an app that does not know cards takes it.
    pub fn to_text(&self, h24: bool) -> String {
        self.text_at(h24, &Zoned::now())
    }

    /// [`Card::to_text`] for someone whose clock says `now`: the year is written when it is another one, and the
    /// zone when a time is on a clock that differs from theirs.
    pub fn text_at(&self, h24: bool, now: &Zoned) -> String {
        let time = self.parts.iter().find_map(|p| match p {
            Part::Time { value, .. } | Part::DateTimeInput { value, .. } => {
                Some(short(value, h24, now))
            }
            _ => None,
        });
        let first = match time {
            Some(time) => format!("{} ({time})", self.headline()),
            None => self.headline(),
        };
        let texts = self.parts.iter().filter_map(|p| match p {
            Part::Text { text } => Some(text.clone()),
            Part::Progress {
                label,
                value,
                ends,
                state,
            } => Some(format!(
                "{label}: {}",
                progress_text(*value, *ends, *state, now.timestamp())
            )),
            _ => None,
        });
        std::iter::once(first)
            .chain(texts)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Everything on the card, a line for each part. For a terminal. Buttons are left out.
    pub fn to_details(&self) -> String {
        let mut lines = vec![self.headline()];
        for part in &self.parts {
            lines.push(match part {
                Part::Text { text } => text.clone(),
                Part::Fact { label, value } => format!("{label}: {value}"),
                Part::Time { label, value } | Part::DateTimeInput { label, value, .. } => {
                    format!("{label}: {}", plain(value))
                }
                Part::Image { alt, .. } => format!("({alt})"),
                Part::Progress {
                    label,
                    value,
                    ends,
                    state,
                } => format!(
                    "{label}: {}",
                    progress_text(*value, *ends, *state, Timestamp::now())
                ),
                Part::CheckBox { label, value, .. } => {
                    format!("[{}] {label}", if *value { 'x' } else { ' ' })
                }
                Part::ChoicePicker {
                    label,
                    options,
                    value,
                    ..
                } => {
                    let shown = options
                        .iter()
                        .find(|o| o.value == *value)
                        .map_or(value, |o| &o.label);
                    format!("{label}: {shown}")
                }
                Part::Button { .. } => continue,
            });
        }
        if let Some(at) = self.as_of {
            lines.push(format!("As of: {}", plain(&When::Moment(at))));
        }
        lines.join("\n")
    }
}

/// Progress in words, as of `now`: `62%, 14 minutes left`.
pub fn progress_text(
    value: Option<f64>,
    ends: Option<Timestamp>,
    state: State,
    now: Timestamp,
) -> String {
    let word = match state {
        State::Running => None,
        State::Paused => Some("paused"),
        State::Done => return "done".into(),
        State::Failed => Some("failed"),
    };
    // Rounded down, so it says 100% only when it is.
    let percent = value.map(|v| format!("{}%", (v * 100.0) as u32));
    let left = ends
        .filter(|_| state == State::Running)
        .map(|end| end.as_second() - now.as_second())
        .filter(|s| *s > 0)
        .map(|s| format!("{} left", duration(s.unsigned_abs())));
    let said: Vec<String> = [percent, word.map(str::to_string), left]
        .into_iter()
        .flatten()
        .collect();
    if said.is_empty() {
        "running".into()
    } else {
        said.join(", ")
    }
}

/// Some seconds in whole minutes, rounded up.
fn duration(seconds: u64) -> String {
    let count = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let minutes = seconds.div_ceil(60);
    match (minutes / 1440, minutes / 60, minutes % 60) {
        (0, 0, m) => count(m, "minute"),
        (0, h, 0) => count(h, "hour"),
        (0, h, m) => format!("{} {}", count(h, "hour"), count(m, "minute")),
        (d, ..) => count(d, "day"),
    }
}

fn short(when: &When, h24: bool, now: &Zoned) -> String {
    let day = |d: civil::Date| {
        let form = if d.year() == now.year() {
            "%b %-d"
        } else {
            "%b %-d, %Y"
        };
        d.strftime(form).to_string()
    };
    let time = |z: &Zoned| {
        let clock = if h24 { "%H:%M" } else { "%-I:%M %p" };
        format!("{}, {}", day(z.date()), z.strftime(clock))
    };
    match when {
        When::Day(d) => day(*d),
        When::Local(z) if now.time_zone().to_offset(z.timestamp()) == z.offset() => time(z),
        When::Local(z) => format!("{} {}", time(z), z.strftime("%Z")),
        When::Moment(t) => time(&t.to_zoned(now.time_zone().clone())),
    }
}

fn plain(when: &When) -> String {
    match when {
        When::Day(d) => d.to_string(),
        When::Local(z) => z.strftime("%Y-%m-%d %H:%M %Z").to_string(),
        When::Moment(t) => t.strftime("%Y-%m-%d %H:%M UTC").to_string(),
    }
}
