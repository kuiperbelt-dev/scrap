//! Apps can use each other without knowing each other.
//!
//! A *thing* (a reminder, an event, a scan) belongs to one app and has a [`Link`]. Its app describes it as a
//! [`Card`]; any other app can draw that card, keep it live and pass on what the person does with it.
//! See `docs/FORMAT.md`.

pub mod apps;
pub mod card;
pub mod client;
pub mod link;
pub mod owner;
pub mod query;
pub mod when;

pub use apps::App;
pub use card::{Card, Input, Part, Picture, State};
pub use client::{Client, Listed, Update, Watch};
/// For building a [`When`].
pub use jiff;
pub use link::Link;
pub use owner::{Owner, Server};
pub use query::Query;
pub use when::When;

/// What `Add` takes: one thing in one or more formats, as a clipboard offers it, MIME type to bytes.
pub type Formats = std::collections::BTreeMap<String, Vec<u8>>;
/// The most all formats of one `Add` may hold together, in bytes. A bus may drop whoever sends a message of
/// more than 32 MiB, so this stays well under it.
pub const ADD_MAX: usize = 16 << 20;
/// The most cards one `List` gives, whatever limit was asked for.
pub const LIST_MAX: u32 = 200;
/// For the connection a [`Client`] or a [`Server`] is given.
pub use zbus;

// Every name a file, a bus or a clipboard sees is here, except the error prefix
// on `Fault`, which has to be a literal.

/// The scheme of a link.
pub const SCHEME: &str = "scrap";
/// The type of a card on the clipboard and in a drag.
pub const MIME: &str = "application/vnd.kuiperbelt.scrap+json";
/// The D-Bus interface that looks at an app's things.
pub const INTERFACE: &str = "dev.kuiperbelt.Scrap1";
/// The D-Bus interface that changes them.
pub const ACTIONS: &str = "dev.kuiperbelt.Scrap1.Actions";
/// The object that carries the interface.
pub const PATH: &str = "/dev/kuiperbelt/Scrap1";
/// An app answers [`INTERFACE`] on its app id with this added.
pub const NAME_SUFFIX: &str = ".Scrap";
/// It answers [`ACTIONS`] on its app id with this added, from another connection: a sandbox filter goes by the
/// connection behind a name, so it can allow looking alone.
pub const ACTIONS_SUFFIX: &str = ".ScrapActions";

/// Whether two MIME types name the same type: parameters, such as the `;charset=utf-8` of a clipboard type,
/// do not count.
pub fn same_type(a: &str, b: &str) -> bool {
    let essence = |t: &str| t.split(';').next().unwrap_or(t).trim().to_ascii_lowercase();
    essence(a) == essence(b)
}

/// The data of this type, whatever parameters it is named with.
pub fn format_of<'a>(formats: &'a Formats, mime: &str) -> Option<&'a [u8]> {
    formats
        .iter()
        .find(|(kind, _)| same_type(kind, mime))
        .map(|(_, data)| data.as_slice())
}

fn too_big(formats: &Formats) -> bool {
    formats.values().map(Vec::len).sum::<usize>() > ADD_MAX
}

/// Why a call failed. The same set travels over D-Bus.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "dev.kuiperbelt.Scrap1.Error")]
pub enum Fault {
    #[zbus(error)]
    Bus(zbus::Error),
    /// The app has no such thing, or no longer.
    NotFound(String),
    /// The card has no such action, or it does not take that value.
    NotOffered(String),
    /// The app has it but will not do it now.
    Refused(String),
    /// It went wrong in the app.
    Failed(String),
    /// The app is asking its person, in its own window. A `Changed` signal follows once they have answered:
    /// with the new card if they agreed, with the same card if not.
    Waiting(String),
    /// Nobody answered: the app is not installed, or did not answer in time.
    Away(String),
}
