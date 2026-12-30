//! What a sandboxed app gets when its filter lets it talk to the looking name alone, as a Flatpak manifest
//! with `--talk-name=APP-ID.Scrap` does. Needs `xdg-dbus-proxy`, the filter Flatpak uses.

use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::Duration;

use scrap_core::{
    ACTIONS, Card, Client, Fault, Formats, Input, Link, Owner, PATH, Part, Query, Update, Watch,
};
use zbus::Connection;
use zbus::fdo;
use zbus::zvariant::Value;

mod common;
use common::Bus;

const APP: &str = "org.example.Todo";

fn link() -> Link {
    Link::new(APP, "milk").unwrap()
}

#[derive(Default)]
struct Todo {
    done: Mutex<bool>,
    /// The calls that changed something, or would have.
    changes: Mutex<Vec<&'static str>>,
}

fn card(done: bool) -> Card {
    Card::new(Some(link()), "Buy milk").with(Part::CheckBox {
        id: "done".into(),
        label: "Done".into(),
        value: done,
    })
}

impl Owner for Todo {
    async fn info(&self, _: &str) -> Result<Card, Fault> {
        Ok(card(*self.done.lock().unwrap()))
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        self.changes.lock().unwrap().push("run");
        Ok(())
    }
    async fn list(&self, _: &Query) -> Result<Vec<Card>, Fault> {
        Ok(vec![card(false)])
    }
    async fn add(&self, _: Formats) -> Result<Link, Fault> {
        self.changes.lock().unwrap().push("add");
        Ok(link())
    }
    async fn remove(&self, _: &str) -> Result<(), Fault> {
        self.changes.lock().unwrap().push("remove");
        Ok(())
    }
}

struct Proxy(Child);

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn sandboxed(bus: &Bus) -> (Proxy, Connection) {
    let socket = bus.dir.path().join("proxy");
    let child = Command::new("xdg-dbus-proxy")
        .arg(&bus.address)
        .arg(&socket)
        .args(["--filter", &format!("--talk={APP}.Scrap")])
        .spawn()
        .expect("xdg-dbus-proxy is needed");
    let proxy = Proxy(child);
    let address = format!("unix:path={}", socket.display());
    for _ in 0..100 {
        let builder = zbus::connection::Builder::address(address.as_str()).unwrap();
        if let Ok(connection) = builder.build().await {
            return (proxy, connection);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the proxy did not come up");
}

async fn next(watch: &mut Watch) -> Update {
    tokio::time::timeout(Duration::from_secs(5), watch.next())
        .await
        .expect("no update came")
        .unwrap()
}

#[tokio::test]
async fn a_sandbox_that_may_talk_to_the_looking_name_cannot_change_anything() {
    let bus = Bus::new();
    let (look, change) = (bus.connect().await, bus.connect().await);
    let server = scrap_core::Server::start(&look, &change, &[APP], Todo::default())
        .await
        .unwrap();
    let (_proxy, inside) = sandboxed(&bus).await;
    let client = Client::new(inside.clone());

    assert_eq!(client.info(&link()).await.unwrap(), card(false));
    assert_eq!(
        client.list(APP, &Query::default()).await.unwrap().cards,
        [card(false)]
    );
    let mut watch = client.watch(&link()).await.unwrap();
    assert_eq!(next(&mut watch).await, Update::Card(card(false)));
    *server.owner().done.lock().unwrap() = true;
    server.changed("milk").await;
    assert_eq!(next(&mut watch).await, Update::Card(card(true)));

    client.show(&link(), None).await.unwrap_err();
    client
        .run(&link(), "done", &Input::Check(false))
        .await
        .unwrap_err();
    let thing = Formats::from([("text/plain".to_string(), b"eggs".to_vec())]);
    client.add(APP, &thing).await.unwrap_err();
    client.remove(&link()).await.unwrap_err();

    // Nor by the connections' own names, which are the looking one's to see and the other's to guess.
    let dbus = fdo::DBusProxy::new(&inside).await.unwrap();
    let seen = dbus.list_names().await.unwrap();
    let seen: Vec<&str> = seen.iter().map(|n| n.as_str()).collect();
    assert!(
        !seen.contains(&change.unique_name().unwrap().as_str()),
        "{seen:?}"
    );
    for to in [&look, &change] {
        let to = to.unique_name().unwrap().as_str();
        let no_value: Vec<Value<'_>> = Vec::new();
        inside
            .call_method(
                Some(to),
                PATH,
                Some(ACTIONS),
                "Run",
                &("milk", "done", no_value),
            )
            .await
            .unwrap_err();
        inside
            .call_method(Some(to), PATH, Some(ACTIONS), "Remove", &("milk",))
            .await
            .unwrap_err();
    }
    assert!(server.owner().changes.lock().unwrap().is_empty());

    // Outside the sandbox the same calls work.
    let outside = Client::new(bus.connect().await);
    outside.remove(&link()).await.unwrap();
    assert_eq!(*server.owner().changes.lock().unwrap(), ["remove"]);
}
