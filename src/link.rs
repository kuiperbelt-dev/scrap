//! The address of a thing: `scrap://APP-ID/ID`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{ACTIONS_SUFFIX, NAME_SUFFIX, SCHEME};

/// The longest link that is read.
const MAX: usize = 2048;

/// Which app owns a thing, and the app's own name for it. The id means nothing to anyone else.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Link {
    app: String,
    id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BadLink;

impl fmt::Display for BadLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a link like {SCHEME}://org.example.App/id")
    }
}

impl std::error::Error for BadLink {}

impl Link {
    pub fn new(app: &str, id: &str) -> Result<Self, BadLink> {
        let link = Link {
            app: app.into(),
            id: id.into(),
        };
        let named =
            zbus::names::WellKnownName::try_from(link.actions_name()).is_ok() && app.contains('.');
        if !named || id.is_empty() || id.contains('\0') || link.to_string().len() > MAX {
            return Err(BadLink);
        }
        Ok(link)
    }

    /// The id of the app, as its .desktop file is named.
    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Any link of an app, for its bus names, when its id can be one.
    pub(crate) fn of_app(app: &str) -> Result<Self, BadLink> {
        Link::new(app, "-")
    }

    /// The bus name the app answers on for looking.
    pub fn bus_name(&self) -> String {
        format!("{}{NAME_SUFFIX}", self.app)
    }

    /// The bus name it answers on for changing.
    pub fn actions_name(&self) -> String {
        format!("{}{ACTIONS_SUFFIX}", self.app)
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{SCHEME}://{}/", self.app)?;
        for b in self.id.bytes() {
            // RFC 3986 "unreserved", and the slash between the parts of an id.
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                write!(f, "{}", b as char)?;
            } else {
                write!(f, "%{b:02X}")?;
            }
        }
        Ok(())
    }
}

impl FromStr for Link {
    type Err = BadLink;

    fn from_str(s: &str) -> Result<Self, BadLink> {
        if s.len() > MAX {
            return Err(BadLink);
        }
        let (scheme, rest) = s.split_once("://").ok_or(BadLink)?;
        let (app, id) = rest.split_once('/').ok_or(BadLink)?;
        if !scheme.eq_ignore_ascii_case(SCHEME) || id.contains(['?', '#']) {
            return Err(BadLink);
        }
        Link::new(app, &decode(id)?)
    }
}

fn decode(s: &str) -> Result<String, BadLink> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let mut hex = || (bytes.next()? as char).to_digit(16);
        let (high, low) = (hex().ok_or(BadLink)?, hex().ok_or(BadLink)?);
        out.push((high * 16 + low) as u8);
    }
    String::from_utf8(out).map_err(|_| BadLink)
}

impl TryFrom<String> for Link {
    type Error = BadLink;

    fn try_from(s: String) -> Result<Self, BadLink> {
        s.parse()
    }
}

impl From<Link> for String {
    fn from(l: Link) -> String {
        l.to_string()
    }
}
