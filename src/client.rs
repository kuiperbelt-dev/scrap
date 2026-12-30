//! The side of the app that shows another app's things.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{FutureExt, StreamExt, pin_mut, select};
use serde::Serialize;
use tokio::sync::Notify;
use tokio::time::Instant;
use zbus::zvariant::{DynamicType, Value};
use zbus::{Connection, MatchRule, Message, MessageStream, fdo};

use crate::{ACTIONS, Card, Fault, Formats, INTERFACE, Input, Link, PATH, Query, too_big};

/// How long an app has to answer. It may have to be started first.
const ANSWER: Duration = Duration::from_secs(8);
/// An app that could not be started is not started again for this long, whoever asks to follow its things.
const START_AGAIN: Duration = Duration::from_secs(60);

/// What a `List` gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub cards: Vec<Card>,
    /// Whether the app has more that match.
    pub more: bool,
}

#[derive(Clone)]
pub struct Client {
    bus: Connection,
    /// The apps that could not be started, and when. Shared by the copies of a client.
    failed: Arc<Mutex<HashMap<String, Instant>>>,
}

/// What became of a watched thing.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Card(Card),
    /// The app no longer has it. Watching goes on, since an undo can bring it back.
    Gone,
    /// The app is not running. The last card stays right to show, but its controls do nothing.
    Away,
}

impl Client {
    pub fn new(bus: Connection) -> Self {
        Client {
            bus,
            failed: Arc::default(),
        }
    }

    /// Calls an app by its bus name or its connection.
    async fn call<B>(
        &self,
        to: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<Message, Fault>
    where
        B: Serialize + DynamicType,
    {
        in_time(to, async {
            self.bus
                .call_method(Some(to), PATH, Some(interface), method, body)
                .await
                .map_err(fault)
        })
        .await
    }

    pub async fn info(&self, link: &Link) -> Result<Card, Fault> {
        let reply = self
            .call(&link.bus_name(), INTERFACE, "Info", &(link.id(),))
            .await?;
        self.read(link, &reply).await
    }

    /// Opens the thing in its own app. `token` is the XDG activation token of the click.
    pub async fn show(&self, link: &Link, token: Option<&str>) -> Result<(), Fault> {
        let data: HashMap<&str, Value<'_>> = token
            .map(|t| ("activation-token", Value::from(t)))
            .into_iter()
            .collect();
        self.call(&link.actions_name(), ACTIONS, "Show", &(link.id(), data))
            .await
            .map(drop)
    }

    /// Uses a control. [`Fault::Waiting`] means the app is now asking its person.
    pub async fn run(&self, link: &Link, action: &str, input: &Input) -> Result<(), Fault> {
        let parameter: Vec<Value<'_>> = match input {
            Input::Press => Vec::new(),
            Input::Check(b) => vec![Value::from(*b)],
            Input::Choose(s) => vec![Value::from(s.as_str())],
            Input::Pick(when) => vec![Value::from(when.to_string())],
        };
        let body = (link.id(), action, parameter);
        self.call(&link.actions_name(), ACTIONS, "Run", &body)
            .await
            .map(drop)
    }

    /// The things of an app that match, at most [`crate::LIST_MAX`]. Each card has a link.
    pub async fn list(&self, app: &str, query: &Query) -> Result<Listed, Fault> {
        let name = of_app(app)?.bus_name();
        let reply = self
            .call(&name, INTERFACE, "List", &(query.to_map(),))
            .await?;
        let body = reply.body();
        let (all, more): (Vec<String>, bool) = body.deserialize().map_err(Fault::Bus)?;
        let most = query.most();
        let mut cards = Vec::new();
        for json in all.iter().take(most) {
            let card = Card::read(json.as_bytes()).map_err(|e| Fault::Failed(e.to_string()))?;
            let Some(link) = &card.link else {
                return Err(Fault::Failed("the app listed a card without a link".into()));
            };
            self.belongs(link, app, Link::bus_name, &reply).await?;
            cards.push(card);
        }
        Ok(Listed {
            cards,
            more: more || all.len() > most,
        })
    }

    /// Gives an app something new, or something to speak for, in every format there is of it. [`Fault::Waiting`]
    /// means the app is asking its person; there is no link yet, so nothing tells what they answered.
    pub async fn add(&self, app: &str, formats: &Formats) -> Result<Link, Fault> {
        let name = of_app(app)?.actions_name();
        // Before it is sent: the bus may answer too big a message by closing this connection.
        if too_big(formats) {
            return Err(Fault::Refused("too big to hand over".into()));
        }
        let reply = self.call(&name, ACTIONS, "Add", &(formats,)).await?;
        let body = reply.body();
        let link: Link = body
            .deserialize::<&str>()
            .map_err(Fault::Bus)?
            .parse()
            .map_err(|_| Fault::Failed("the app answered without a link".into()))?;
        self.belongs(&link, app, Link::actions_name, &reply).await?;
        Ok(link)
    }

    /// Puts a thing in its app's trash.
    pub async fn remove(&self, link: &Link) -> Result<(), Fault> {
        self.call(&link.actions_name(), ACTIONS, "Remove", &(link.id(),))
            .await
            .map(drop)
    }

    /// An app may only hand out links to its own things: under the id it was asked by, or under another one
    /// the connection that replied also answers for, as after a rename. `name` says which of an app's two bus
    /// names that connection holds.
    async fn belongs(
        &self,
        link: &Link,
        asked: &str,
        name: fn(&Link) -> String,
        reply: &Message,
    ) -> Result<(), Fault> {
        if link.app() == asked {
            return Ok(());
        }
        let owner = self.owner_of(&name(link)).await?;
        if owner.as_deref() == reply.header().sender().map(|s| s.as_str()) {
            Ok(())
        } else {
            Err(Fault::Failed(
                "the app answered with another app's thing".into(),
            ))
        }
    }

    /// A card is only taken for the thing that was asked about.
    async fn read(&self, link: &Link, reply: &Message) -> Result<Card, Fault> {
        let body = reply.body();
        let card = accept(link, body.deserialize::<&str>().map_err(Fault::Bus)?)?;
        if let Some(said) = &card.link {
            self.belongs(said, link.app(), Link::bus_name, reply)
                .await?;
        }
        Ok(card)
    }

    /// The connection that owns a name, if one does.
    async fn owner_of(&self, name: &str) -> Result<Option<String>, Fault> {
        let dbus = fdo::DBusProxy::new(&self.bus).await?;
        match dbus
            .get_name_owner(name.try_into().map_err(zbus::Error::from)?)
            .await
        {
            Ok(owner) => Ok(Some(owner.to_string())),
            Err(fdo::Error::NameHasNoOwner(_)) => Ok(None),
            Err(e) => Err(Fault::Bus(e.into())),
        }
    }

    /// Asks the bus to start an app, which it does for an app with a service file for its name.
    async fn start(&self, name: &str) {
        let failed = |name: &str| {
            let map = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            map.get(name).is_some_and(|at| at.elapsed() < START_AGAIN)
        };
        if failed(name) {
            return;
        }
        let started = in_time(name, async {
            let dbus = fdo::DBusProxy::new(&self.bus).await?;
            let name = name.try_into().map_err(zbus::Error::from)?;
            dbus.start_service_by_name(name, 0)
                .await
                .map_err(|e| match e {
                    // No service file: there was nothing to fail.
                    fdo::Error::ServiceUnknown(t) => Fault::NotFound(t),
                    e => Fault::Away(e.to_string()),
                })
        })
        .await;
        if matches!(started, Err(Fault::Away(_))) {
            let mut map = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(name.into(), Instant::now());
        }
    }

    /// Follows a thing until the watch is dropped. Fails if the app does not know it. An app that is not running
    /// is started if it has a D-Bus service file; else the watch starts with [`Update::Away`] and goes on when
    /// the app starts.
    pub async fn watch(&self, link: &Link) -> Result<Watch, Fault> {
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(INTERFACE)
            .and_then(|r| r.member("Changed"))
            .and_then(|r| r.path(PATH))
            .map_err(Fault::Bus)?
            .build();
        // Both streams exist before the call, so no change between the two is missed.
        let changes = MessageStream::for_match_rule(rule, &self.bus, None).await?;
        let changes = Changes::read(changes, link.id().to_string());
        let dbus = fdo::DBusProxy::new(&self.bus).await?;
        let owners = dbus
            .receive_name_owner_changed_with_args(&[(0, link.bus_name().as_str())])
            .await?;
        let mut watch = Watch {
            client: self.clone(),
            link: link.clone(),
            changes,
            owners,
            owner: None,
            first: None,
            again: None,
            wait: FIRST_WAIT,
        };
        // Only here: an app that the person closes later stays closed.
        let name = link.bus_name();
        if self.owner_of(&name).await?.is_none() {
            self.start(&name).await;
        }
        watch.first = Some(match watch.ask().await {
            Ok(card) => Update::Card(card),
            Err(Fault::Away(_)) => Update::Away,
            Err(_) if watch.again.is_some() => Update::Away,
            Err(e) => return Err(e),
        });
        Ok(watch)
    }
}

fn of_app(app: &str) -> Result<Link, Fault> {
    Link::of_app(app).map_err(|_| Fault::Away(format!("{app} is not an app id")))
}

async fn in_time<T>(to: &str, call: impl Future<Output = Result<T, Fault>>) -> Result<T, Fault> {
    tokio::time::timeout(ANSWER, call)
        .await
        .unwrap_or_else(|_| Err(Fault::Away(format!("{to} did not answer"))))
}

fn fault(e: zbus::Error) -> Fault {
    let zbus::Error::MethodError(name, text, _) = &e else {
        return Fault::Bus(e);
    };
    let text = text.clone().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((p, "NotFound")) if p.starts_with(INTERFACE) => Fault::NotFound(text),
        Some((p, "NotOffered")) if p.starts_with(INTERFACE) => Fault::NotOffered(text),
        Some((p, "Refused")) if p.starts_with(INTERFACE) => Fault::Refused(text),
        Some((p, "Failed")) if p.starts_with(INTERFACE) => Fault::Failed(text),
        Some((p, "Waiting")) if p.starts_with(INTERFACE) => Fault::Waiting(text),
        Some(("org.freedesktop.DBus.Error", "ServiceUnknown" | "NameHasNoOwner" | "NoReply")) => {
            Fault::Away(text)
        }
        // An owner written without this library may leave a call out altogether.
        Some(("org.freedesktop.DBus.Error", "UnknownMethod" | "UnknownInterface")) => {
            Fault::NotOffered(text)
        }
        // The bus tried to start the app and could not.
        _ if name.starts_with("org.freedesktop.DBus.Error.Spawn.")
            || name.as_str() == "org.freedesktop.DBus.Error.TimedOut" =>
        {
            Fault::Away(text)
        }
        _ => Fault::Bus(e),
    }
}

fn accept(link: &Link, json: &str) -> Result<Card, Fault> {
    let card = Card::read(json.as_bytes()).map_err(|e| Fault::Failed(e.to_string()))?;
    if card.link.as_ref().is_some_and(|l| l.id() == link.id()) {
        Ok(card)
    } else {
        Err(Fault::Failed("the app answered with another thing".into()))
    }
}

/// An app that has just started may not have read its things yet. It is asked again after this long, then after
/// twice as long each time.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// A thing being followed. The first [`Update`] is how it was when the watch began.
pub struct Watch {
    client: Client,
    link: Link,
    changes: Changes,
    owners: fdo::NameOwnerChangedStream,
    /// The app's connection. Only it may say what changed: anyone on the bus can send such a signal.
    owner: Option<String>,
    first: Option<Update>,
    /// The app runs but could not answer yet: when to ask once more.
    again: Option<Instant>,
    /// How long to wait after the next time it could not.
    wait: Duration,
}

impl Watch {
    /// Asks the app to report changes. It is asked at its connection and not by its name, so asking again never
    /// starts an app. An app that runs but cannot answer is asked again later.
    async fn ask(&mut self) -> Result<Card, Fault> {
        self.again = None;
        let name = self.link.bus_name();
        let Some(owner) = self.client.owner_of(&name).await? else {
            return Err(Fault::Away(format!("{} is not running", self.link.app())));
        };
        let id = self.link.id();
        // Before the call: the app may report a change before its answer arrives.
        self.changes.from(&owner);
        let answer = match self.client.call(&owner, INTERFACE, "Watch", &(id,)).await {
            Ok(reply) => {
                self.owner = Some(owner);
                self.wait = FIRST_WAIT;
                return self.client.read(&self.link, &reply).await;
            }
            Err(e) => e,
        };
        if !matches!(answer, Fault::NotFound(_)) {
            self.again = Some(Instant::now() + self.wait);
            self.wait = (self.wait * 2).min(LONGEST_WAIT);
        }
        Err(answer)
    }

    /// The next change; `None` when the bus is gone.
    pub async fn next(&mut self) -> Option<Update> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        loop {
            let again = self.again;
            let ready = async {
                match again {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            }
            .fuse();
            pin_mut!(ready);
            select! {
                () = ready => match self.ask().await {
                    Ok(card) => return Some(Update::Card(card)),
                    Err(Fault::NotFound(_)) => return Some(Update::Gone),
                    // It was away before, too.
                    Err(_) => {}
                },
                message = self.changes.next().fuse() => {
                    if let Some(update) = self.change(&message?).await {
                        return Some(update);
                    }
                }
                signal = self.owners.next() => {
                    let signal = signal?;
                    let Ok(args) = signal.args() else { continue };
                    self.again = None;
                    self.wait = FIRST_WAIT;
                    match args.new_owner().as_ref() {
                        None => {
                            self.owner = None;
                            return Some(Update::Away);
                        }
                        // The app came between the start of this watch and its first question.
                        Some(new) if self.owner.as_deref() == Some(new.as_str()) => {}
                        Some(_) => match self.ask().await {
                            Ok(card) => return Some(Update::Card(card)),
                            Err(Fault::NotFound(_)) => return Some(Update::Gone),
                            Err(_) => return Some(Update::Away),
                        },
                    }
                }
            }
        }
    }

    async fn change(&self, message: &Message) -> Option<Update> {
        let header = message.header();
        if self.owner.is_none() || header.sender().map(|s| s.as_str()) != self.owner.as_deref() {
            return None;
        }
        let body = message.body();
        let (id, json) = body.deserialize::<(&str, &str)>().ok()?;
        if id != self.link.id() {
            return None;
        }
        if json.is_empty() {
            return Some(Update::Gone);
        }
        let card = accept(&self.link, json).ok()?;
        if let Some(said) = &card.link {
            self.client
                .belongs(said, self.link.app(), Link::bus_name, message)
                .await
                .ok()?;
        }
        Some(Update::Card(card))
    }
}

/// The `Changed` signals about one thing. A task takes each off the connection as it arrives: a connection
/// stops reading everything, replies too, while a stream on it is full. Of those not yet seen only the newest
/// is kept, since each card says all there is.
struct Changes {
    kept: Arc<Mutex<Kept>>,
    arrived: Arc<Notify>,
    reader: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct Kept {
    /// The app's connection. What anybody else sends is dropped.
    from: Option<String>,
    newest: Option<Message>,
    /// The bus is gone.
    over: bool,
}

impl Changes {
    fn read(mut stream: MessageStream, id: String) -> Self {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let arrived = Arc::new(Notify::new());
        let (to, bell) = (kept.clone(), arrived.clone());
        let reader = tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                let header = message.header();
                let mut kept = to.lock().unwrap_or_else(|e| e.into_inner());
                if header.sender().map(|s| s.as_str()) != kept.from.as_deref() {
                    continue;
                }
                let body = message.body();
                if body
                    .deserialize::<(&str, &str)>()
                    .is_ok_and(|(said, _)| said == id)
                {
                    kept.newest = Some(message.clone());
                    bell.notify_one();
                }
            }
            to.lock().unwrap_or_else(|e| e.into_inner()).over = true;
            bell.notify_one();
        });
        Changes {
            kept,
            arrived,
            reader,
        }
    }

    fn from(&self, owner: &str) {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        kept.from = Some(owner.into());
    }

    /// The newest signal not yet seen; `None` when the bus is gone.
    async fn next(&self) -> Option<Message> {
        loop {
            {
                let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(message) = kept.newest.take() {
                    return Some(message);
                }
                if kept.over {
                    return None;
                }
            }
            self.arrived.notified().await;
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let Some(owner) = self.owner.take() else {
            return;
        };
        let (bus, id) = (self.client.bus.clone(), self.link.id().to_string());
        // To the connection and not the name, so a dropped watch never starts the app again.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = bus
                    .call_method(
                        Some(owner.as_str()),
                        PATH,
                        Some(INTERFACE),
                        "Unwatch",
                        &(id,),
                    )
                    .await;
            });
        }
    }
}
