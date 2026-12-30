//! What `List` asks for. On D-Bus it is an `a{sv}` with the keys `text`, `type`, `selected` and `limit`.

use std::collections::HashMap;

use zbus::zvariant::{OwnedValue, Value};

use crate::{Fault, LIST_MAX};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Words to look for. What they are looked for in is the app's choice.
    pub text: Option<String>,
    /// Only things of this MIME type.
    pub kind: Option<String>,
    /// Only what is selected in the app's window.
    pub selected: bool,
    /// No more than this many, and never more than [`LIST_MAX`]. An owner is always given one: one more than
    /// the host asked for, so that the library can say whether there are more. The library cuts the answer.
    pub limit: Option<u32>,
}

impl Query {
    /// How many cards the answer may have.
    pub(crate) fn most(&self) -> usize {
        self.limit.unwrap_or(LIST_MAX).min(LIST_MAX) as usize
    }

    pub(crate) fn to_map(&self) -> HashMap<&'static str, Value<'_>> {
        let mut map = HashMap::new();
        if let Some(text) = &self.text {
            map.insert("text", Value::from(text.as_str()));
        }
        if let Some(kind) = &self.kind {
            map.insert("type", Value::from(kind.as_str()));
        }
        if self.selected {
            map.insert("selected", Value::from(true));
        }
        map.insert("limit", Value::from(self.most() as u32));
        map
    }

    /// An unknown key is refused: left out, it would give more than was asked for.
    pub(crate) fn from_map(map: &HashMap<String, OwnedValue>) -> Result<Self, Fault> {
        let mut query = Query::default();
        for (key, value) in map {
            let wrong = || Fault::NotOffered(format!("listing by that {key}"));
            match key.as_str() {
                "text" => query.text = Some(value.downcast_ref().map_err(|_| wrong())?),
                "type" => query.kind = Some(value.downcast_ref().map_err(|_| wrong())?),
                "selected" => query.selected = value.downcast_ref().map_err(|_| wrong())?,
                "limit" => query.limit = Some(value.downcast_ref().map_err(|_| wrong())?),
                _ => return Err(wrong()),
            }
        }
        Ok(query)
    }
}
