//! Which installed apps have and accept what, from their .desktop files:
//!
//! ```text
//! [Desktop Entry]
//! Implements=dev.kuiperbelt.Scrap1
//!
//! [dev.kuiperbelt.Scrap1]
//! Has=text/calendar;
//! Accepts=text/calendar;text/plain;
//! ```
//!
//! This is how the Desktop Entry specification says an app declares an interface, with details in a group of
//! the same name.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;

use crate::INTERFACE;

/// An installed app that speaks Scrap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The app id: the name of its .desktop file.
    pub id: String,
    /// Its name, not translated.
    pub name: String,
    /// The MIME types of its things.
    pub has: Vec<String>,
    /// The MIME types it takes in `Add`.
    pub accepts: Vec<String>,
}

/// The apps in the XDG data folders, by id.
pub fn installed() -> Vec<App> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let home = var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs =
        var("XDG_DATA_DIRS").unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    let all: Vec<PathBuf> = home
        .into_iter()
        .chain(std::env::split_paths(&dirs))
        .collect();
    installed_in(&all)
}

/// The apps in these data folders, the first one winning for an id.
pub fn installed_in(dirs: &[PathBuf]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = BTreeMap::new();
    for dir in dirs.iter().filter(|d| d.is_absolute()) {
        let Ok(entries) = std::fs::read_dir(dir.join("applications")) else {
            continue;
        };
        for path in entries.flatten().map(|e| e.path()) {
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            // An earlier file hides a later one, whatever it says.
            if !seen.insert(id.to_string()) {
                continue;
            }
            if let Some(app) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| read(id, &text))
            {
                apps.insert(app.id.clone(), app);
            }
        }
    }
    apps.into_values().collect()
}

fn read(id: &str, text: &str) -> Option<App> {
    let mut group = "";
    let (mut name, mut implements, mut hidden) = (id.to_string(), false, false);
    let (mut has, mut accepts) = (Vec::new(), Vec::new());
    let list = |v: &str| -> Vec<String> {
        v.split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = header;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match (group, key.trim()) {
            ("Desktop Entry", "Name") => name = value.to_string(),
            ("Desktop Entry", "Implements") => {
                implements = list(value).iter().any(|i| i == INTERFACE)
            }
            // "This file is to be treated as not there."
            ("Desktop Entry", "Hidden") => hidden = value == "true",
            (INTERFACE, "Has") => has = list(value),
            (INTERFACE, "Accepts") => accepts = list(value),
            _ => {}
        }
    }
    (implements && !hidden).then(|| App {
        id: id.into(),
        name,
        has,
        accepts,
    })
}
