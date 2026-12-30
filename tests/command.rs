//! `scrap list`, `add`, `remove` and `apps`, against an app on a private bus.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use scrap_core::apps::installed_in;
use scrap_core::{App, Card, Fault, Formats, Input, Link, Owner, Part, Query};

mod common;
use common::Bus;

const APP: &str = "org.example.Todo";

#[derive(Default)]
struct Todo {
    things: Mutex<Vec<(String, String)>>,
    added: Mutex<Vec<(String, Vec<u8>)>>,
}

fn card(id: &str, title: &str) -> Card {
    Card::new(Some(Link::new(APP, id).unwrap()), title).with(Part::DateTimeInput {
        id: "due".into(),
        label: "Due".into(),
        value: "2026-12-30".parse().unwrap(),
    })
}

impl Owner for Todo {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        let things = self.things.lock().unwrap();
        let found = things.iter().find(|t| t.0 == id);
        found
            .map(|(id, title)| card(id, title))
            .ok_or_else(|| Fault::NotFound(id.into()))
    }
    async fn show(&self, _: &str, _: Option<String>) -> Result<(), Fault> {
        Ok(())
    }
    async fn run(&self, _: &str, _: &str, _: Input) -> Result<(), Fault> {
        Err(Fault::Waiting("sure?".into()))
    }
    async fn list(&self, query: &Query) -> Result<Vec<Card>, Fault> {
        let things = self.things.lock().unwrap();
        Ok(things
            .iter()
            .filter(|t| query.text.as_ref().is_none_or(|w| t.1.contains(w)))
            .map(|(id, title)| card(id, title))
            .collect())
    }
    async fn add(&self, formats: Formats) -> Result<Link, Fault> {
        let (mime, data) = formats
            .into_iter()
            .next()
            .ok_or_else(|| Fault::Refused("nothing".into()))?;
        self.added.lock().unwrap().push((mime, data));
        Ok(Link::new(APP, "new").unwrap())
    }
    async fn remove(&self, id: &str) -> Result<(), Fault> {
        self.info(id).await?;
        self.things.lock().unwrap().retain(|t| t.0 != id);
        Ok(())
    }
}

/// Exit code and standard output.
async fn scrap(bus: &Bus, args: &[&str], stdin: &str) -> (i32, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scrap"));
    command
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_DATA_HOME", bus.dir.path().join("home"))
        .env("XDG_DATA_DIRS", bus.dir.path().join("share"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let stdin = stdin.to_string();
    // On its own thread: the app that answers runs on this one.
    let done = tokio::task::spawn_blocking(move || {
        let mut child = command.spawn().unwrap();
        // The command may end before it reads.
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    (
        done.status.code().unwrap(),
        String::from_utf8(done.stdout).unwrap(),
    )
}

fn desktop(bus: &Bus, folder: &str, file: &str, text: &str) {
    let dir = bus.dir.path().join(folder).join("applications");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
}

#[tokio::test]
async fn lists_adds_and_removes_from_a_shell() {
    let bus = Bus::new();
    desktop(
        &bus,
        "share",
        "org.example.Todo.desktop",
        "[Desktop Entry]\nName=Todo\nImplements=dev.kuiperbelt.Scrap1;\n\n[dev.kuiperbelt.Scrap1]\nHas=text/calendar;\nAccepts=text/calendar;text/plain;\n",
    );
    let todo = Todo::default();
    for (id, title) in [("a", "buy\tmilk"), ("b", "call mom")] {
        todo.things.lock().unwrap().push((id.into(), title.into()));
    }
    let server = bus.serve(&[APP], todo).await;

    let (code, out) = scrap(&bus, &["list", APP], "").await;
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "scrap://org.example.Todo/a\tbuy milk\t2026-12-30\nscrap://org.example.Todo/b\tcall mom\t2026-12-30\n"
        )
    );
    let (_, json) = scrap(&bus, &["list", APP, "call", "mom", "--json"], "").await;
    assert_eq!(
        Card::read(json.trim().as_bytes()).unwrap(),
        card("b", "call mom")
    );

    assert_eq!(
        scrap(&bus, &["apps"], "").await.1,
        "org.example.Todo\ttext/calendar\ttext/calendar;text/plain\n"
    );

    // The type finds the app, or the file name the type.
    let added = scrap(&bus, &["add", "--type", "text/plain", "-"], "eggs").await;
    assert_eq!(added, (0, "scrap://org.example.Todo/new\n".into()));
    // As a clipboard names a type: what comes after it does not count.
    let clipped = scrap(
        &bus,
        &["add", "--type", "text/plain;charset=utf-8", "-"],
        "milk",
    )
    .await;
    assert_eq!(clipped, added);
    let file = bus.dir.path().join("x.ICS");
    std::fs::write(&file, "BEGIN:VCALENDAR").unwrap();
    let file = file.to_str().unwrap();
    assert_eq!(scrap(&bus, &["add", APP, file], "").await.0, 0);
    // Two types are accepted: standard input has to be named.
    assert_eq!(scrap(&bus, &["add", APP, "-"], "x").await.0, 1);
    assert_eq!(
        *server.owner().added.lock().unwrap(),
        [
            ("text/plain".to_string(), b"eggs".to_vec()),
            ("text/plain;charset=utf-8".to_string(), b"milk".to_vec()),
            ("text/calendar".to_string(), b"BEGIN:VCALENDAR".to_vec())
        ]
    );

    assert_eq!(
        scrap(
            &bus,
            &["run", "scrap://org.example.Todo/a", "due", "2027-01-01"],
            ""
        )
        .await
        .0,
        1
    );

    // With a second app for the type, it has to be named.
    desktop(
        &bus,
        "share",
        "org.example.Other.desktop",
        "[Desktop Entry]\nImplements=dev.kuiperbelt.Scrap1;\n[dev.kuiperbelt.Scrap1]\nAccepts=text/plain;\n",
    );
    let which = scrap(&bus, &["add", "--type", "text/plain", "-"], "x").await;
    assert_eq!(which, (1, String::new()));
    assert_eq!(server.owner().added.lock().unwrap().len(), 3);

    // One bad line, and nothing is removed.
    let bad = format!("{out}not a link\n");
    assert_eq!(scrap(&bus, &["remove", "-"], &bad).await.0, 1);
    assert_eq!(server.owner().things.lock().unwrap().len(), 2);
    assert_eq!(scrap(&bus, &["remove", "-"], &out).await.0, 0);
    assert!(server.owner().things.lock().unwrap().is_empty());
    assert_eq!(
        scrap(&bus, &["remove", "scrap://org.example.Todo/a"], "")
            .await
            .0,
        3
    );
    assert_eq!(scrap(&bus, &["list", "org.example.Gone"], "").await.0, 4);
}

#[test]
fn apps_say_what_they_have_and_accept_in_their_desktop_files() {
    let bus = Bus::new();
    let entry = |more: &str, has: &str| {
        format!(
            "[Desktop Entry]\nName=N\n{more}\n[dev.kuiperbelt.Scrap1]\nHas={has}\nAccepts=text/plain\n"
        )
    };
    let yes = "Implements=org.other.Thing;dev.kuiperbelt.Scrap1;";
    desktop(&bus, "home", "a.b.One.desktop", &entry(yes, "text/vcard;"));
    // The person's own file hides the system's, also when it takes the app away.
    desktop(&bus, "share", "a.b.One.desktop", &entry(yes, "image/png;"));
    desktop(
        &bus,
        "home",
        "a.b.Off.desktop",
        &entry(&format!("{yes}\nHidden=true"), "x/y;"),
    );
    desktop(&bus, "share", "a.b.Off.desktop", &entry(yes, "x/y;"));
    desktop(
        &bus,
        "share",
        "a.b.Two.desktop",
        &entry(yes, "text/calendar;text/plain;"),
    );
    desktop(
        &bus,
        "share",
        "a.b.Silent.desktop",
        &entry("", "text/plain;"),
    );
    desktop(&bus, "share", "notes.txt", &entry(yes, "text/plain;"));
    let dirs = ["home", "share", "missing"].map(|d| bus.dir.path().join(d));
    let app = |id: &str, has: &[&str]| App {
        id: id.into(),
        name: "N".into(),
        has: has.iter().map(|s| s.to_string()).collect(),
        accepts: vec!["text/plain".into()],
    };
    assert_eq!(
        installed_in(&dirs),
        [
            app("a.b.One", &["text/vcard"]),
            app("a.b.Two", &["text/calendar", "text/plain"])
        ]
    );
}
