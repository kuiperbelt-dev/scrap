//! Two programs and a private bus. Needs `dbus-daemon`; without it these tests fail.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use scrap_core::{
    Card, Client, Fault, INTERFACE, Input, Link, Owner, PATH, Part, Server, Update, Watch,
};
mod common;
use common::Bus;

const APP: &str = "org.example.Todo";
const OLD: &str = "io.example.todo";

/// One reminder, `milk`; `None` when it was removed. `stuck` never answers.
struct Todo {
    done: Mutex<Option<bool>>,
    shown: Mutex<Vec<Option<String>>>,
    runs: Mutex<Vec<(String, Input)>>,
}

impl Todo {
    fn new() -> Self {
        Todo {
            done: Mutex::new(Some(false)),
            shown: Mutex::default(),
            runs: Mutex::default(),
        }
    }
}

impl Owner for Todo {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        if id == "stuck" {
            std::future::pending::<()>().await;
        }
        match *self.done.lock().unwrap() {
            Some(done) if id == "milk" => Ok(card(done)),
            _ => Err(Fault::NotFound(id.into())),
        }
    }

    async fn show(&self, _id: &str, token: Option<String>) -> Result<(), Fault> {
        self.shown.lock().unwrap().push(token);
        Ok(())
    }

    async fn run(&self, _id: &str, action: &str, input: Input) -> Result<(), Fault> {
        if let Input::Check(b) = input {
            *self.done.lock().unwrap() = Some(b);
        }
        self.runs.lock().unwrap().push((action.into(), input));
        Ok(())
    }
}

fn card(done: bool) -> Card {
    Card::new(Some(milk()), "Buy milk")
        .with(Part::CheckBox {
            id: "done".into(),
            label: "Done".into(),
            value: done,
        })
        .with(Part::Button {
            id: "snooze".into(),
            label: "Snooze".into(),
            icon: None,
        })
}

fn milk() -> Link {
    Link::new(APP, "milk").unwrap()
}

async fn next(watch: &mut Watch) -> Update {
    tokio::time::timeout(Duration::from_secs(5), watch.next())
        .await
        .expect("no update came")
        .unwrap()
}

async fn quiet(watch: &mut Watch) {
    let update = tokio::time::timeout(Duration::from_millis(300), watch.next()).await;
    assert!(update.is_err(), "{update:?}");
}

#[tokio::test]
async fn a_box_checked_in_one_app_is_checked_everywhere() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let (note, other) = (
        Client::new(bus.connect().await),
        Client::new(bus.connect().await),
    );
    let mut in_note = note.watch(&milk()).await.unwrap();
    let mut in_other = other.watch(&milk()).await.unwrap();
    assert_eq!(next(&mut in_note).await, Update::Card(card(false)));
    assert_eq!(next(&mut in_other).await, Update::Card(card(false)));

    note.run(&milk(), "done", &Input::Check(true))
        .await
        .unwrap();
    assert_eq!(next(&mut in_note).await, Update::Card(card(true)));
    assert_eq!(next(&mut in_other).await, Update::Card(card(true)));
    assert_eq!(note.info(&milk()).await.unwrap(), card(true));

    // Nothing is said when nothing changed, except to whoever ran something.
    server.changed("milk").await;
    quiet(&mut in_note).await;
    note.run(&milk(), "done", &Input::Check(true))
        .await
        .unwrap();
    assert_eq!(next(&mut in_note).await, Update::Card(card(true)));
    quiet(&mut in_note).await;

    // Changed in the app itself, removed, and brought back by an undo.
    *server.owner().done.lock().unwrap() = Some(false);
    server.changed("milk").await;
    assert_eq!(next(&mut in_note).await, Update::Card(card(false)));
    *server.owner().done.lock().unwrap() = None;
    server.changed("milk").await;
    assert_eq!(next(&mut in_note).await, Update::Gone);
    *server.owner().done.lock().unwrap() = Some(true);
    server.changed("milk").await;
    assert_eq!(next(&mut in_note).await, Update::Card(card(true)));
}

#[tokio::test]
async fn only_what_the_card_offers_reaches_the_app() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    for (action, input) in [
        ("delete", Input::Press),
        ("done", Input::Press),
        ("done", Input::Choose("on".into())),
        ("snooze", Input::Check(true)),
    ] {
        let e = client.run(&milk(), action, &input).await.unwrap_err();
        assert!(matches!(e, Fault::NotOffered(_)), "{action}: {e:?}");
    }
    let e = client
        .run(
            &Link::new(APP, "eggs").unwrap(),
            "done",
            &Input::Check(true),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Fault::NotFound(_)), "{e:?}");
    assert!(server.owner().runs.lock().unwrap().is_empty());

    client.run(&milk(), "snooze", &Input::Press).await.unwrap();
    assert_eq!(
        *server.owner().runs.lock().unwrap(),
        [("snooze".to_string(), Input::Press)]
    );
}

#[tokio::test]
async fn show_passes_the_activation_token() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    client.show(&milk(), Some("abc")).await.unwrap();
    client.show(&milk(), None).await.unwrap();
    assert_eq!(
        *server.owner().shown.lock().unwrap(),
        [Some("abc".to_string()), None]
    );
}

#[tokio::test]
async fn an_app_that_is_not_there_or_does_not_answer() {
    let bus = Bus::new();
    let client = Client::new(bus.connect().await);
    let start = Instant::now();
    assert!(matches!(client.info(&milk()).await, Err(Fault::Away(_))));
    let mut watch = client.watch(&milk()).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Away);
    assert!(start.elapsed() < Duration::from_secs(1));

    let _server = bus.serve(&[APP], Todo::new()).await;
    // The app started after the watch did.
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    let start = Instant::now();
    let stuck = Link::new(APP, "stuck").unwrap();
    let (stuck, fine) = tokio::join!(client.info(&stuck), async {
        client.info(&milk()).await.unwrap();
        start.elapsed()
    });
    assert!(matches!(stuck, Err(Fault::Failed(_))), "{stuck:?}");
    assert!(start.elapsed() < Duration::from_secs(6));
    // One stuck thing does not hold up the others.
    assert!(fine < Duration::from_secs(1), "{fine:?}");
}

#[tokio::test]
async fn a_watch_outlives_the_app() {
    let bus = Bus::new();
    let app = bus.connect().await;
    let change = bus.connect().await;
    let server = Server::start(&app, &change, &[APP], Todo::new())
        .await
        .unwrap();
    let client = Client::new(bus.connect().await);
    let mut watch = client.watch(&milk()).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    drop(server);
    app.close().await.unwrap();
    change.close().await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Away);

    let again = Todo::new();
    *again.done.lock().unwrap() = Some(true);
    let server = bus.serve(&[APP], again).await;
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
    *server.owner().done.lock().unwrap() = Some(false);
    server.changed("milk").await;
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
}

#[tokio::test]
async fn nobody_else_can_say_what_changed() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    let mut watch = client.watch(&milk()).await.unwrap();
    next(&mut watch).await;
    let forged = card(true).write().unwrap();
    bus.connect()
        .await
        .emit_signal(None::<&str>, PATH, INTERFACE, "Changed", &("milk", &forged))
        .await
        .unwrap();
    quiet(&mut watch).await;
    *server.owner().done.lock().unwrap() = Some(true);
    server.changed("milk").await;
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
}

#[tokio::test]
async fn nobody_takes_the_names_of_a_running_app() {
    let bus = Bus::new();
    let _server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    let (look, change) = (bus.connect().await, bus.connect().await);
    let other = Todo::new();
    *other.done.lock().unwrap() = Some(true);
    let second = Server::start(&look, &change, &[APP], other).await;
    assert!(second.is_err());
    assert_eq!(client.info(&milk()).await.unwrap(), card(false));
}

#[tokio::test]
async fn the_app_forgets_who_stopped_watching() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let watched = |n: usize| {
        let server = server.clone();
        async move {
            for _ in 0..100 {
                if server.watched().await.len() == n {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("still {:?}", server.watched().await);
        }
    };
    let client = Client::new(bus.connect().await);
    let first = client.watch(&milk()).await.unwrap();
    let mut second = client.watch(&milk()).await.unwrap();
    next(&mut second).await;
    drop(first);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // The same program still shows it in a second place.
    client
        .run(&milk(), "done", &Input::Check(true))
        .await
        .unwrap();
    assert_eq!(next(&mut second).await, Update::Card(card(true)));
    drop(second);
    watched(0).await;

    // A program that ends without saying so.
    let gone = bus.connect().await;
    let watch = Client::new(gone.clone()).watch(&milk()).await.unwrap();
    watched(1).await;
    gone.close().await.unwrap();
    watched(0).await;
    drop(watch);
}

#[tokio::test]
async fn links_from_before_the_app_was_renamed_still_work() {
    let bus = Bus::new();
    let _server = bus.serve(&[APP, OLD], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    let old = Link::new(OLD, "milk").unwrap();
    let mut watch = client.watch(&old).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    client.run(&old, "done", &Input::Check(true)).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
}

/// Has its name on the bus before it has read its things.
struct Reading(Mutex<bool>);

impl Owner for Reading {
    async fn info(&self, _: &str) -> Result<Card, Fault> {
        if *self.0.lock().unwrap() {
            Ok(card(false))
        } else {
            Err(Fault::Failed("still reading".into()))
        }
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        Ok(())
    }
}

#[tokio::test]
async fn an_app_that_is_still_reading_is_asked_again() {
    let bus = Bus::new();
    let client = Client::new(bus.connect().await);
    let mut watch = client.watch(&milk()).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Away);
    let server = bus.serve(&[APP], Reading(Mutex::new(false))).await;
    assert_eq!(next(&mut watch).await, Update::Away);
    *server.owner().0.lock().unwrap() = true;
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    // It is registered with the app now.
    server.changed("milk").await;
    assert_eq!(server.watched().await, ["milk"]);
}

#[tokio::test]
async fn an_app_that_runs_but_cannot_answer_yet_is_asked_again() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Reading(Mutex::new(false))).await;
    let client = Client::new(bus.connect().await);
    let mut watch = client.watch(&milk()).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Away);
    *server.owner().0.lock().unwrap() = true;
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
}

/// Writes down when following starts and ends.
#[derive(Default)]
struct Followed(Mutex<Vec<(String, bool)>>);

impl Owner for Followed {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        // Following has to have begun before the first card is made.
        let asked = self.0.lock().unwrap().iter().any(|(i, on)| i == id && *on);
        if id == "milk" && asked {
            Ok(card(false))
        } else {
            Err(Fault::NotFound(id.into()))
        }
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        Ok(())
    }
    fn following(&self, id: &str, followed: bool) {
        self.0.lock().unwrap().push((id.into(), followed));
    }
}

#[tokio::test]
async fn an_app_hears_when_following_a_thing_starts_and_ends() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Followed::default()).await;
    let log = || server.owner().0.lock().unwrap().clone();
    let settled = |n: usize| async move {
        for _ in 0..100 {
            if log().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        log().iter().map(|(_, on)| *on).collect::<Vec<_>>()
    };

    // Two programs: once for both.
    let gone = bus.connect().await;
    let first = Client::new(bus.connect().await)
        .watch(&milk())
        .await
        .unwrap();
    let second = Client::new(gone.clone()).watch(&milk()).await.unwrap();
    assert_eq!(settled(1).await, [true]);
    drop(first);
    assert_eq!(settled(1).await, [true]);
    // The last one ends without saying so.
    gone.close().await.unwrap();
    assert_eq!(settled(2).await, [true, false]);
    drop(second);

    // The last one says so.
    let watch = Client::new(bus.connect().await)
        .watch(&milk())
        .await
        .unwrap();
    drop(watch);
    assert_eq!(settled(4).await, [true, false, true, false]);

    // A thing there is not: following it ends at once.
    let link = Link::new(APP, "eggs").unwrap();
    Client::new(bus.connect().await)
        .watch(&link)
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(settled(6).await[4..], [true, false]);
}

/// Takes a moment over each card, as an app with much to read does.
struct Slow(Todo);

impl Owner for Slow {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.0.info(id).await
    }

    async fn show(&self, id: &str, token: Option<String>) -> Result<(), Fault> {
        self.0.show(id, token).await
    }

    async fn run(&self, id: &str, action: &str, input: Input) -> Result<(), Fault> {
        self.0.run(id, action, input).await
    }
}

/// A thousand `Changed` signals about the milk, from a program that is not its app.
async fn burst(from: &zbus::Connection) {
    let lie = card(true).write().unwrap();
    for _ in 0..1000 {
        from.emit_signal(None::<&str>, PATH, INTERFACE, "Changed", &("milk", &lie))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_of_signals_while_a_watch_starts_holds_nothing_up() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Slow(Todo::new())).await;
    let client = Client::new(bus.connect().await);
    let stranger = bus.connect().await;

    let starting = {
        let client = client.clone();
        tokio::spawn(async move { client.watch(&milk()).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    burst(&stranger).await;
    let mut watch = tokio::time::timeout(Duration::from_secs(3), starting)
        .await
        .expect("the watch did not start")
        .unwrap()
        .unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    quiet(&mut watch).await;

    *server.owner().0.done.lock().unwrap() = Some(true);
    server.changed("milk").await;
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_that_is_not_read_holds_nothing_up() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    let mut watch = client.watch(&milk()).await.unwrap();

    burst(&bus.connect().await).await;
    let info = tokio::time::timeout(Duration::from_secs(3), client.info(&milk())).await;
    assert_eq!(
        info.expect("the connection is blocked").unwrap(),
        card(false)
    );

    // Changes that pile up unread come down to the newest one.
    for done in [true, false, true] {
        *server.owner().done.lock().unwrap() = Some(done);
        server.changed("milk").await;
    }
    client.info(&milk()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
    quiet(&mut watch).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_that_takes_long_holds_up_no_other() {
    let bus = Bus::new();
    let server = bus.serve(&[APP], Todo::new()).await;
    let client = Client::new(bus.connect().await);
    let slow = {
        let client = client.clone();
        tokio::spawn(async move {
            client
                .watch(&Link::new(APP, "stuck").unwrap())
                .await
                .map(drop)
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    let soon = Duration::from_secs(1);
    let mut watch = tokio::time::timeout(soon, client.watch(&milk()))
        .await
        .expect("held up by another card")
        .unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    *server.owner().done.lock().unwrap() = Some(true);
    tokio::time::timeout(soon, server.changed("milk"))
        .await
        .expect("held up by another card");
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));
    slow.abort();
}
