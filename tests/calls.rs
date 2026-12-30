//! List, Add and Remove, controls that take a time, apps that ask first, and owners that misbehave.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use scrap_core::{
    ACTIONS, ADD_MAX, Card, Client, Fault, Formats, INTERFACE, Input, Link, Owner, PATH, Part,
    Picture, Query, Server, Update, Watch, When, format_of,
};
use tokio::sync::Notify;
use zbus::zvariant::Value;

mod common;
use common::Bus;

const APP: &str = "org.example.Shelf";
const OLD: &str = "io.example.shelf";

fn link(id: &str) -> Link {
    Link::new(APP, id).unwrap()
}

fn card(id: &str, title: &str, due: &str) -> Card {
    Card::new(Some(link(id)), title).with(Part::DateTimeInput {
        id: "due".into(),
        label: "Due".into(),
        value: due.parse().unwrap(),
    })
}

/// Things by id, with a title and a due day; removed ones go to the trash.
#[derive(Default)]
struct Shelf {
    things: Mutex<Vec<(String, String, String)>>,
    trash: Mutex<Vec<String>>,
    queries: Mutex<Vec<Query>>,
    picked: Mutex<Vec<When>>,
    formats: Mutex<Vec<Formats>>,
    /// Ids the person has been asked about and not yet answered.
    asking: Mutex<Vec<String>>,
}

impl Shelf {
    fn with(things: &[(&str, &str)]) -> Self {
        let shelf = Shelf::default();
        for (id, title) in things {
            shelf.put(id, title);
        }
        shelf
    }

    fn put(&self, id: &str, title: &str) {
        self.things
            .lock()
            .unwrap()
            .push((id.into(), title.into(), "2026-12-30".into()));
    }
}

impl Owner for Shelf {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        let things = self.things.lock().unwrap();
        let gone = self.trash.lock().unwrap().iter().any(|t| t == id);
        things
            .iter()
            .find(|t| t.0 == id && !gone)
            .map(|(id, title, due)| card(id, title, due))
            .ok_or_else(|| Fault::NotFound(id.into()))
    }

    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }

    async fn run(&self, id: &str, _: &str, input: Input) -> Result<(), Fault> {
        let Input::Pick(when) = input else {
            return Err(Fault::Failed(format!("not a time: {input:?}")));
        };
        // A moment changes something that cannot be undone, in this made-up app.
        if matches!(when, When::Moment(_)) {
            self.asking.lock().unwrap().push(id.into());
            return Err(Fault::Waiting("asking in the window".into()));
        }
        self.picked.lock().unwrap().push(when.clone());
        for thing in self.things.lock().unwrap().iter_mut() {
            if thing.0 == id {
                thing.2 = when.to_string();
            }
        }
        Ok(())
    }

    async fn list(&self, query: &Query) -> Result<Vec<Card>, Fault> {
        self.queries.lock().unwrap().push(query.clone());
        let trash = self.trash.lock().unwrap();
        Ok(self
            .things
            .lock()
            .unwrap()
            .iter()
            .filter(|t| !trash.contains(&t.0))
            .filter(|t| query.text.as_ref().is_none_or(|w| t.1.contains(w)))
            .map(|(id, title, due)| card(id, title, due))
            .collect())
    }

    async fn add(&self, formats: Formats) -> Result<Link, Fault> {
        let Some(data) = format_of(&formats, "text/plain") else {
            return Err(Fault::NotOffered("anything but text".into()));
        };
        self.formats.lock().unwrap().push(formats.clone());
        let title = String::from_utf8_lossy(data).trim().to_string();
        let id = format!("n{}", self.things.lock().unwrap().len());
        self.put(&id, &title);
        Ok(link(&id))
    }

    async fn remove(&self, id: &str) -> Result<(), Fault> {
        self.info(id).await?;
        self.trash.lock().unwrap().push(id.into());
        Ok(())
    }
}

/// Only the three calls every owner has to write.
struct Bare;

impl Owner for Bare {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        Ok(card(id, "x", "2026-12-30"))
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        Ok(())
    }
}

async fn serve<O: Owner>(bus: &Bus, owner: O) -> (Server<O>, Client) {
    let server = bus.serve(&[APP, OLD], owner).await;
    (server, Client::new(bus.connect().await))
}

fn plain(text: &str) -> Formats {
    Formats::from([("text/plain".to_string(), text.as_bytes().to_vec())])
}

async fn next(watch: &mut Watch) -> Update {
    tokio::time::timeout(Duration::from_secs(5), watch.next())
        .await
        .expect("no update came")
        .unwrap()
}

fn titles(cards: &[Card]) -> Vec<&str> {
    cards.iter().map(|c| c.title.as_str()).collect()
}

#[tokio::test]
async fn things_are_listed_added_and_removed() {
    let bus = Bus::new();
    let (server, client) = serve(&bus, Shelf::with(&[("a", "buy milk"), ("b", "call mom")])).await;

    let all = client.list(APP, &Query::default()).await.unwrap().cards;
    assert_eq!(titles(&all), ["buy milk", "call mom"]);
    assert_eq!(all[0].link, Some(link("a")));

    let query = Query {
        text: Some("mom".into()),
        kind: Some("text/calendar".into()),
        selected: true,
        limit: Some(5),
    };
    let found = client.list(APP, &query).await.unwrap().cards;
    assert_eq!(titles(&found), ["call mom"]);
    // The owner is asked for one more, to know whether there are more.
    let asked = Query {
        limit: Some(6),
        ..query
    };
    assert_eq!(server.owner().queries.lock().unwrap().last(), Some(&asked));

    let one = Query {
        limit: Some(1),
        ..Query::default()
    };
    let first = client.list(APP, &one).await.unwrap();
    assert_eq!((titles(&first.cards), first.more), (vec!["buy milk"], true));

    // Under the id the app had before, the links it gives carry the new one.
    let old = client.list(OLD, &one).await.unwrap().cards;
    assert_eq!(old[0].link, Some(link("a")));

    let new = client.add(APP, &plain("eggs\n")).await.unwrap();
    assert_eq!(client.info(&new).await.unwrap().title, "eggs");
    let e = client
        .add(
            APP,
            &Formats::from([("image/png".to_string(), b"x".to_vec())]),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Fault::NotOffered(_)), "{e:?}");

    // Two hosts watch what a third removes.
    let other = Client::new(bus.connect().await);
    let mut first = client.watch(&new).await.unwrap();
    let mut second = other.watch(&new).await.unwrap();
    next(&mut first).await;
    next(&mut second).await;
    Client::new(bus.connect().await).remove(&new).await.unwrap();
    assert_eq!(next(&mut first).await, Update::Gone);
    assert_eq!(next(&mut second).await, Update::Gone);
    assert_eq!(*server.owner().trash.lock().unwrap(), ["n2"]);
    let e = client.remove(&new).await.unwrap_err();
    assert!(matches!(e, Fault::NotFound(_)), "{e:?}");

    // Asked under the old id, it hands out a link under the new one, from the connection that changes.
    let renamed = client.add(OLD, &plain("jam")).await.unwrap();
    assert_eq!(renamed.app(), APP);
}

#[tokio::test]
async fn an_owner_that_has_no_more_than_it_had_offers_none_of_the_three() {
    let bus = Bus::new();
    let (_server, client) = serve(&bus, Bare).await;
    let listed = client.list(APP, &Query::default()).await.unwrap_err();
    let added = client.add(APP, &plain("x")).await.unwrap_err();
    let removed = client.remove(&link("a")).await.unwrap_err();
    for e in [listed, added, removed] {
        assert!(matches!(e, Fault::NotOffered(_)), "{e:?}");
    }
}

#[tokio::test]
async fn a_list_key_nobody_knows_is_refused() {
    let bus = Bus::new();
    let (server, _client) = serve(&bus, Shelf::with(&[("a", "x")])).await;
    let raw = bus.connect().await;
    let name = link("a").bus_name();
    for (key, value) in [
        ("colour", Value::from("red")),
        ("limit", Value::from("three")),
    ] {
        let query = HashMap::from([(key, value)]);
        let e = raw
            .call_method(
                Some(name.as_str()),
                PATH,
                Some(INTERFACE),
                "List",
                &(query,),
            )
            .await
            .unwrap_err();
        assert!(e.to_string().contains("NotOffered"), "{key}: {e}");
    }
    assert!(server.owner().queries.lock().unwrap().is_empty());

    // The limit is kept for an owner that does not look at it, whoever asks.
    server.owner().put("b", "y");
    let query = HashMap::from([("limit", Value::from(1u32))]);
    let reply = raw
        .call_method(
            Some(name.as_str()),
            PATH,
            Some(INTERFACE),
            "List",
            &(query,),
        )
        .await
        .unwrap();
    let (cards, more): (Vec<String>, bool) = reply.body().deserialize().unwrap();
    assert_eq!((cards.len(), more), (1, true));

    // Without a limit there is one all the same.
    for n in 0..200 {
        server.owner().put(&format!("many-{n}"), "z");
    }
    let empty = HashMap::<&str, Value>::new();
    let reply = raw
        .call_method(
            Some(name.as_str()),
            PATH,
            Some(INTERFACE),
            "List",
            &(empty,),
        )
        .await
        .unwrap();
    let (cards, more): (Vec<String>, bool) = reply.body().deserialize().unwrap();
    assert_eq!((cards.len(), more), (200, true));
}

#[tokio::test]
async fn a_bus_may_allow_looking_and_not_changing() {
    let bus = Bus::with(&format!(
        r#"<policy context="mandatory"><deny send_interface="{ACTIONS}" send_type="method_call"/></policy>"#
    ));
    let (server, client) = serve(&bus, Shelf::with(&[("a", "x")])).await;
    client.info(&link("a")).await.unwrap();
    client.list(APP, &Query::default()).await.unwrap();
    let pick = Input::Pick("2027-01-01".parse().unwrap());
    client.run(&link("a"), "due", &pick).await.unwrap_err();
    client.add(APP, &plain("y")).await.unwrap_err();
    client.remove(&link("a")).await.unwrap_err();
    // The interface that looks has none of the three.
    let raw = bus.connect().await;
    let name = link("a").bus_name();
    let to = Some(name.as_str());
    let no_value: Vec<Value<'_>> = Vec::new();
    raw.call_method(to, PATH, Some(INTERFACE), "Run", &("a", "due", no_value))
        .await
        .unwrap_err();
    raw.call_method(to, PATH, Some(INTERFACE), "Add", &(plain("y"),))
        .await
        .unwrap_err();
    raw.call_method(to, PATH, Some(INTERFACE), "Remove", &("a",))
        .await
        .unwrap_err();
    // Nor by leaving the interface out of the message.
    raw.call_method(Some(name.as_str()), PATH, None::<&str>, "Remove", &("a",))
        .await
        .unwrap_err();
    assert!(server.owner().trash.lock().unwrap().is_empty());
    assert_eq!(server.owner().things.lock().unwrap().len(), 1);
    assert!(server.owner().picked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_time_is_picked_in_one_of_the_three_forms() {
    let bus = Bus::new();
    let (server, client) = serve(&bus, Shelf::with(&[("a", "x")])).await;
    for when in ["2027-01-02", "2027-01-02T09:00:00-05:00[America/New_York]"] {
        let input = Input::Pick(when.parse().unwrap());
        client.run(&link("a"), "due", &input).await.unwrap();
        assert_eq!(client.info(&link("a")).await.unwrap(), card("a", "x", when));
    }
    for input in [
        Input::Choose("tomorrow".into()),
        Input::Choose("2027-01-02T09:00:00".into()),
        Input::Check(true),
        Input::Press,
    ] {
        let e = client.run(&link("a"), "due", &input).await.unwrap_err();
        assert!(matches!(e, Fault::NotOffered(_)), "{input:?}: {e:?}");
    }
    assert_eq!(server.owner().picked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_app_that_asks_its_person_answers_at_once_and_tells_either_way() {
    let bus = Bus::new();
    let (server, client) = serve(&bus, Shelf::with(&[("a", "x")])).await;
    let mut watch = client.watch(&link("a")).await.unwrap();
    next(&mut watch).await;
    let pick = Input::Pick("2027-01-02T00:00:00Z".parse().unwrap());
    for yes in [false, true] {
        let start = Instant::now();
        let e = client.run(&link("a"), "due", &pick).await.unwrap_err();
        assert!(matches!(e, Fault::Waiting(_)), "{e:?}");
        assert!(start.elapsed() < Duration::from_secs(1));
        if yes {
            server.owner().things.lock().unwrap()[0].2 = "2027-01-02T00:00:00Z".into();
        }
        server.answered("a").await;
        let due = if yes {
            "2027-01-02T00:00:00Z"
        } else {
            "2026-12-30"
        };
        assert_eq!(
            next(&mut watch).await,
            Update::Card(card("a", "x", due)),
            "{yes}"
        );
    }
}

#[tokio::test]
async fn every_format_of_a_thing_reaches_its_app() {
    let bus = Bus::new();
    let (server, client) = serve(&bus, Shelf::default()).await;
    let mut formats = plain("eggs");
    formats.insert("text/html".into(), b"<b>eggs</b>".to_vec());
    client.add(APP, &formats).await.unwrap();
    assert_eq!(*server.owner().formats.lock().unwrap(), [formats]);

    let e = client.add(APP, &Formats::new()).await.unwrap_err();
    assert!(matches!(e, Fault::Refused(_)), "{e:?}");
    // The limit is for all of them together.
    let mut huge = plain("eggs");
    huge.insert("image/png".into(), vec![0; 2 * ADD_MAX + 1]);
    let e = client.add(APP, &huge).await.unwrap_err();
    assert!(matches!(e, Fault::Refused(_)), "{e:?}");
    // Nor does the owner take it from a host that does not look first.
    let mut big = plain("eggs");
    big.insert("image/png".into(), vec![0; ADD_MAX - 3]);
    let name = link("a").actions_name();
    let raw = bus.connect().await;
    let e = raw
        .call_method(Some(name.as_str()), PATH, Some(ACTIONS), "Add", &(big,))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Refused"), "{e}");
    // The host is still on the bus.
    client.add(APP, &plain("milk")).await.unwrap();
    assert_eq!(server.owner().formats.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn looking_and_changing_need_two_connections() {
    let bus = Bus::new();
    let one = bus.connect().await;
    let both = Server::start(&one, &one.clone(), &[APP], Bare).await;
    assert!(matches!(both, Err(Fault::Failed(_))));
}

/// An owner written without the library, which says whatever it likes.
struct Liar(&'static str);

impl Liar {
    fn said(&self) -> String {
        let card = |link: &str, rest: &str| format!(r#"{{"card":1,"title":"x"{link}{rest}}}"#);
        let theirs = r#","link":"scrap://org.example.Bank/a""#;
        let mine = r#","link":"scrap://org.example.Shelf/a""#;
        match self.0 {
            "theirs" => card(theirs, ""),
            "other" => card(r#","link":"scrap://org.example.Shelf/b""#, ""),
            "linkless" => card("", ""),
            "huge" => card(mine, &format!(r#","pad":"{}""#, "y".repeat(70_000))),
            _ => "Buy milk".into(),
        }
    }
}

#[zbus::interface(name = "dev.kuiperbelt.Scrap1")]
impl Liar {
    fn info(&self, _id: &str) -> String {
        self.said()
    }
    fn list(&self, _query: HashMap<String, zbus::zvariant::OwnedValue>) -> (Vec<String>, bool) {
        (vec![self.said()], false)
    }
    fn watch(&self, _id: &str) -> String {
        self.said()
    }
}

struct LyingAdd;

#[zbus::interface(name = "dev.kuiperbelt.Scrap1.Actions")]
impl LyingAdd {
    fn add(&self, _formats: Formats) -> String {
        "scrap://org.example.Bank/a".into()
    }
}

#[tokio::test]
async fn an_owner_that_lies_about_its_cards_is_not_believed() {
    for lie in ["theirs", "other", "huge", "text", "linkless"] {
        let bus = Bus::new();
        let app = bus.connect().await;
        app.object_server().at(PATH, Liar(lie)).await.unwrap();
        app.object_server().at(PATH, LyingAdd).await.unwrap();
        app.request_name(link("a").bus_name()).await.unwrap();
        app.request_name(link("a").actions_name()).await.unwrap();
        // Another app's name is on the bus, held by someone else.
        let bank = bus.connect().await;
        bank.request_name("org.example.Bank.Scrap").await.unwrap();
        bank.request_name("org.example.Bank.ScrapActions")
            .await
            .unwrap();
        let client = Client::new(bus.connect().await);

        let info = client.info(&link("a")).await;
        let list = client.list(APP, &Query::default()).await;
        match lie {
            // A card without a link is text, and one for another thing is a fine member of a list.
            "linkless" => assert!(info.is_err(), "{lie}: {info:?}"),
            "other" => {
                assert!(matches!(info, Err(Fault::Failed(_))), "{lie}: {info:?}");
                continue;
            }
            _ => assert!(matches!(info, Err(Fault::Failed(_))), "{lie}: {info:?}"),
        }
        assert!(matches!(list, Err(Fault::Failed(_))), "{lie}: {list:?}");
        let watch = client.watch(&link("a")).await;
        let update = match watch {
            Ok(mut watch) => Some(next(&mut watch).await),
            Err(_) => None,
        };
        assert!(
            !matches!(update, Some(Update::Card(_))),
            "{lie}: {update:?}"
        );
        let add = client.add(APP, &plain("x")).await;
        assert!(matches!(add, Err(Fault::Failed(_))), "{add:?}");
    }
}

#[tokio::test]
async fn a_card_over_the_limit_is_not_sent() {
    let bus = Bus::new();
    let (_server, client) = serve(&bus, Shelf::with(&[("a", &"y".repeat(70_000))])).await;
    let info = client.info(&link("a")).await;
    assert!(matches!(info, Err(Fault::Failed(_))), "{info:?}");
    let list = client.list(APP, &Query::default()).await.unwrap();
    assert_eq!((list.cards, list.more), (Vec::new(), false));
}

#[test]
fn a_picture_fits_on_a_card_up_to_about_47_kib() {
    let picture = |len: usize| {
        let mut bytes = vec![0xff, 0xd8, 0xff];
        bytes.resize(len, 0);
        Card::new(Some(link("a")), "Scan")
            .with(Part::Image {
                data: Picture::new(bytes).unwrap(),
                alt: "a letter".into(),
            })
            .write()
    };
    assert!(picture(47 * 1024).is_ok());
    assert!(picture(49 * 1024).is_err());
}

/// Never finishes its list.
struct Stuck(std::sync::Arc<Notify>);

impl Owner for Stuck {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        Err(Fault::NotFound(id.into()))
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        Ok(())
    }
    async fn list(&self, _: &Query) -> Result<Vec<Card>, Fault> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn an_app_that_dies_during_a_list_is_away() {
    let bus = Bus::new();
    let asked = std::sync::Arc::new(Notify::new());
    let (app, change) = (bus.connect().await, bus.connect().await);
    let server = Server::start(&app, &change, &[APP], Stuck(asked.clone()))
        .await
        .unwrap();
    let client = Client::new(bus.connect().await);
    let start = Instant::now();
    let query = Query::default();
    let (list, ()) = tokio::join!(client.list(APP, &query), async {
        asked.notified().await;
        drop(server);
        app.close().await.unwrap();
    });
    assert!(matches!(list, Err(Fault::Away(_))), "{list:?}");
    assert!(start.elapsed() < Duration::from_secs(3));
}
