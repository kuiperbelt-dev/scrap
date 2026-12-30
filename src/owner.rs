//! The side of the app that owns things.

use std::collections::HashMap;
use std::future::{Future, ready};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::Mutex;
use zbus::fdo::RequestNameFlags;
use zbus::message::Header;
use zbus::names::{OwnedUniqueName, WellKnownName};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, fdo};

use crate::{ACTIONS_SUFFIX, Card, Fault, Formats, Input, Link, NAME_SUFFIX, PATH, Query, too_big};

/// How long the app may take to describe a thing before the caller is told it failed.
const DESCRIBE: Duration = Duration::from_secs(4);

/// What an app answers about its things. The id is the last part of a link, as the app chose it.
pub trait Owner: Send + Sync + 'static {
    fn info(&self, id: &str) -> impl Future<Output = Result<Card, Fault>> + Send;

    /// Opens the thing in the app's own window. `token` is the XDG activation token of the click.
    fn show(
        &self,
        id: &str,
        token: Option<String>,
    ) -> impl Future<Output = Result<(), Fault>> + Send;

    /// Does what a control on the card says. Only called with an action the current card offers and an input
    /// that control takes. An app that first has to ask its person answers [`Fault::Waiting`] at once, and
    /// calls [`Server::answered`] once they have answered, whatever they said.
    fn run(
        &self,
        id: &str,
        action: &str,
        input: Input,
    ) -> impl Future<Output = Result<(), Fault>> + Send;

    /// The things that match, each card with its link. The query always has a limit; an answer that reaches it
    /// tells the library that there are more.
    fn list(&self, query: &Query) -> impl Future<Output = Result<Vec<Card>, Fault>> + Send {
        let _ = query;
        ready(Err(Fault::NotOffered("a list".into())))
    }

    /// Takes something new, or a reference to something to speak for, and gives its link. It comes in one or
    /// more formats: the app uses the best it knows ([`crate::format_of`]).
    fn add(&self, formats: Formats) -> impl Future<Output = Result<Link, Fault>> + Send {
        let _ = formats;
        ready(Err(Fault::NotOffered("adding".into())))
    }

    /// Puts a thing in the app's own trash, never further. An app without a trash or an undo leaves this out.
    fn remove(&self, id: &str) -> impl Future<Output = Result<(), Fault>> + Send {
        let _ = id;
        ready(Err(Fault::NotOffered("removing".into())))
    }

    /// Somebody has begun to watch a thing nobody watched (`true`), or the last one has stopped (`false`). It
    /// comes before the first card is asked for, so an app that starts to look out for changes here misses none.
    /// It must not wait for anything.
    fn following(&self, id: &str, followed: bool) {
        let _ = (id, followed);
    }
}

/// A thing somebody watches.
#[derive(Default)]
struct Watched {
    /// Held while its card is described and sent, so watchers get the cards in order. Each thing has its own:
    /// one that takes long holds up no other.
    turn: Arc<Mutex<()>>,
    /// How often each program on the bus watches it.
    who: HashMap<OwnedUniqueName, u32>,
    /// The card as last told; empty when the thing is gone, `None` before the first.
    told: Option<String>,
}

type Watchers = HashMap<String, Watched>;

struct Shared<O> {
    owner: O,
    /// Never held while a card is described.
    watchers: Mutex<Watchers>,
}

impl<O: Owner> Shared<O> {
    async fn card(&self, id: &str) -> Result<String, Fault> {
        let card = self.describe(id).await?;
        card.write().map_err(|e| Fault::Failed(e.to_string()))
    }

    async fn describe(&self, id: &str) -> Result<Card, Fault> {
        in_time(self.owner.info(id)).await
    }

    /// Sends the card to those who watch it, from the connection that looks; an equal one only when `always`.
    async fn changed(&self, bus: &Connection, id: &str, always: bool) {
        let Some(turn) = self.watchers.lock().await.get(id).map(|w| w.turn.clone()) else {
            return;
        };
        let _turn = turn.lock().await;
        let json = match self.card(id).await {
            Ok(json) => json,
            Err(Fault::NotFound(_)) => String::new(),
            // The card could not be made this time; what the watchers show is still the last good one.
            Err(_) => return,
        };
        let mut watchers = self.watchers.lock().await;
        let Some(watched) = watchers.get_mut(id) else {
            return;
        };
        if watched.told.as_ref() == Some(&json) && !always {
            return;
        }
        for name in watched.who.keys() {
            if let Ok(to) = SignalEmitter::new(bus, PATH) {
                let _ = Looking::<O>::changed(&to.set_destination(name.as_ref().into()), id, &json)
                    .await;
            }
        }
        watched.told = Some(json);
    }

    /// Ends one watch of a program.
    async fn drop_watch(&self, id: &str, caller: &OwnedUniqueName) {
        let mut watchers = self.watchers.lock().await;
        if let Some(Watched { who, .. }) = watchers.get_mut(id) {
            if let Some(count) = who.get_mut(caller) {
                *count -= 1;
                if *count == 0 {
                    who.remove(caller);
                }
            }
            if who.is_empty() {
                watchers.remove(id);
                self.owner.following(id, false);
            }
        }
    }
}

async fn in_time<T>(answer: impl Future<Output = Result<T, Fault>>) -> Result<T, Fault> {
    tokio::time::timeout(DESCRIBE, answer)
        .await
        .unwrap_or_else(|_| Err(Fault::Failed("the app took too long".into())))
}

/// The interface that only looks.
struct Looking<O>(Arc<Shared<O>>);
/// The interface that changes things. Apart, so that a sandbox can allow one without the other.
struct Acting<O> {
    shared: Arc<Shared<O>>,
    look: Connection,
}

fn caller(header: &Header<'_>) -> Result<OwnedUniqueName, Fault> {
    header
        .sender()
        .map(|s| s.to_owned().into())
        .ok_or_else(|| Fault::Failed("a call without a sender".into()))
}

#[zbus::interface(name = "dev.kuiperbelt.Scrap1")]
impl<O: Owner> Looking<O> {
    async fn info(&self, id: &str) -> Result<String, Fault> {
        self.0.card(id).await
    }

    /// The cards, and whether there are more.
    async fn list(&self, query: HashMap<String, OwnedValue>) -> Result<(Vec<String>, bool), Fault> {
        let mut query = Query::from_map(&query)?;
        let most = query.most();
        query.limit = Some(most as u32 + 1);
        let cards = in_time(self.0.owner.list(&query)).await?;
        // One that cannot be sent or has no link is left out, and does not spoil the rest.
        let mut cards = cards
            .iter()
            .filter(|c| c.link.is_some())
            .filter_map(|c| c.write().ok());
        let first = cards.by_ref().take(most).collect();
        Ok((first, cards.next().is_some()))
    }

    /// The card now, and a `Changed` signal to the caller whenever it changes.
    async fn watch(&self, id: &str, #[zbus(header)] header: Header<'_>) -> Result<String, Fault> {
        let caller = caller(&header)?;
        let turn = {
            let mut watchers = self.0.watchers.lock().await;
            if !watchers.contains_key(id) {
                self.0.owner.following(id, true);
            }
            let watched = watchers.entry(id.into()).or_default();
            *watched.who.entry(caller.clone()).or_default() += 1;
            watched.turn.clone()
        };
        let _turn = turn.lock().await;
        let json = match self.0.card(id).await {
            Ok(json) => json,
            Err(e) => {
                self.0.drop_watch(id, &caller).await;
                return Err(e);
            }
        };
        if let Some(watched) = self.0.watchers.lock().await.get_mut(id) {
            watched.told.get_or_insert_with(|| json.clone());
        }
        Ok(json)
    }

    async fn unwatch(&self, id: &str, #[zbus(header)] header: Header<'_>) -> Result<(), Fault> {
        let caller = caller(&header)?;
        self.0.drop_watch(id, &caller).await;
        Ok(())
    }

    /// `card` is empty when the thing is gone.
    #[zbus(signal)]
    async fn changed(to: &SignalEmitter<'_>, id: &str, card: &str) -> zbus::Result<()>;
}

#[zbus::interface(name = "dev.kuiperbelt.Scrap1.Actions")]
impl<O: Owner> Acting<O> {
    /// Here and not among the calls that look: it raises a window and may change what is selected in it.
    async fn show(
        &self,
        id: &str,
        platform_data: HashMap<String, OwnedValue>,
    ) -> Result<(), Fault> {
        let token = platform_data
            .get("activation-token")
            .and_then(|v| v.downcast_ref::<String>().ok());
        self.shared.owner.show(id, token).await
    }

    async fn run(&self, id: &str, action: &str, parameter: Vec<OwnedValue>) -> Result<(), Fault> {
        let input =
            input(&parameter).ok_or_else(|| Fault::NotOffered("a value of that type".into()))?;
        let input = self
            .shared
            .describe(id)
            .await?
            .resolve(action, input)
            .ok_or_else(|| Fault::NotOffered(action.into()))?;
        self.shared.owner.run(id, action, input).await?;
        self.shared.changed(&self.look, id, true).await;
        Ok(())
    }

    async fn add(&self, formats: Formats) -> Result<String, Fault> {
        if formats.is_empty() {
            return Err(Fault::Refused("nothing to add".into()));
        }
        if too_big(&formats) {
            return Err(Fault::Refused("too big to take".into()));
        }
        Ok(self.shared.owner.add(formats).await?.to_string())
    }

    async fn remove(&self, id: &str) -> Result<(), Fault> {
        self.shared.owner.remove(id).await?;
        self.shared.changed(&self.look, id, false).await;
        Ok(())
    }
}

/// Like `org.freedesktop.Application.ActivateAction`: no value, or one.
fn input(parameter: &[OwnedValue]) -> Option<Input> {
    match parameter {
        [] => Some(Input::Press),
        [one] => match &**one {
            Value::Bool(b) => Some(Input::Check(*b)),
            Value::Str(s) => Some(Input::Choose(s.to_string())),
            _ => None,
        },
        _ => None,
    }
}

/// An app's things on the bus, for as long as it or a copy of it is kept: it holds both connections.
pub struct Server<O: Owner> {
    shared: Arc<Shared<O>>,
    look: Connection,
    change: Connection,
}

impl<O: Owner> Clone for Server<O> {
    fn clone(&self) -> Self {
        Server {
            shared: self.shared.clone(),
            look: self.look.clone(),
            change: self.change.clone(),
        }
    }
}

impl<O: Owner> Server<O> {
    /// Answers for the first app id, and for the older ones after it, so links made under an old id still work.
    /// Needs a tokio runtime, and two connections to the bus: one to look through and one to change through.
    pub async fn start(
        look: &Connection,
        change: &Connection,
        apps: &[&str],
        owner: O,
    ) -> Result<Self, Fault> {
        if look.unique_name() == change.unique_name() {
            return Err(Fault::Failed(
                "looking and changing need two connections".into(),
            ));
        }
        let shared = Arc::new(Shared {
            owner,
            watchers: Mutex::default(),
        });
        let mut names = fdo::DBusProxy::new(look)
            .await?
            .receive_name_owner_changed()
            .await?;
        look.object_server()
            .at(PATH, Looking(shared.clone()))
            .await?;
        change
            .object_server()
            .at(
                PATH,
                Acting {
                    shared: shared.clone(),
                    look: look.clone(),
                },
            )
            .await?;
        // Changing first: whoever sees the app arrive under its looking name can use a control at once.
        for (bus, suffix) in [(change, ACTIONS_SUFFIX), (look, NAME_SUFFIX)] {
            for app in apps {
                let name =
                    WellKnownName::try_from(format!("{app}{suffix}")).map_err(zbus::Error::from)?;
                // Without `AllowReplacement`: nobody takes the name while this app runs.
                let flags = RequestNameFlags::ReplaceExisting | RequestNameFlags::DoNotQueue;
                bus.request_name_with_flags(name, flags).await?;
            }
        }
        let leaving = shared.clone();
        tokio::spawn(async move {
            while let Some(signal) = names.next().await {
                let Ok(args) = signal.args() else { continue };
                if args.new_owner().is_some() {
                    continue;
                }
                let mut watchers = leaving.watchers.lock().await;
                watchers.retain(|id, Watched { who, .. }| {
                    who.retain(|name, _| name.as_str() != args.name().as_str());
                    if who.is_empty() {
                        leaving.owner.following(id, false);
                    }
                    !who.is_empty()
                });
            }
        });
        Ok(Server {
            shared,
            look: look.clone(),
            change: change.clone(),
        })
    }

    /// Says that a thing may have changed. Everyone who watches it is told, if its card differs from the last.
    pub async fn changed(&self, id: &str) {
        self.shared.changed(&self.look, id, false).await;
    }

    /// Says that the person has answered what [`Fault::Waiting`] asked them about this thing. Everyone who
    /// watches it is told its card, the same one as before if they said no.
    pub async fn answered(&self, id: &str) {
        self.shared.changed(&self.look, id, true).await;
    }

    /// The ids somebody watches now.
    pub async fn watched(&self) -> Vec<String> {
        self.shared.watchers.lock().await.keys().cloned().collect()
    }

    pub fn owner(&self) -> &O {
        &self.shared.owner
    }
}
