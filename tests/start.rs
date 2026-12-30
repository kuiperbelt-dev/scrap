//! Apps the bus starts when somebody asks, and the `scrap` command against them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use scrap_core::{Client, Fault, Input, Link, Update, Watch};
use zbus::fdo;

mod common;
use common::Bus;

const APP: &str = "org.example.Todo";
const BROKEN: &str = "org.example.Broken";

/// A bus that can start two apps: the example to-do script, and one that fails at once. Each start of either
/// is a line in the log.
fn bus() -> (Bus, tempfile::TempDir) {
    let services = tempfile::tempdir().unwrap();
    let dir = services.path();
    let todo = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/todo.sh");
    let log = dir.join("log");
    for (app, then) in [
        (
            APP,
            format!(
                "exec {} serve {APP} {}",
                env!("CARGO_BIN_EXE_scrap"),
                todo.display()
            ),
        ),
        (BROKEN, "exit 1".into()),
    ] {
        let script: PathBuf = dir.join(format!("{app}.sh"));
        std::fs::write(
            &script,
            format!("echo {app} >> {}\n{then}\n", log.display()),
        )
        .unwrap();
        for name in [format!("{app}.Scrap"), format!("{app}.ScrapActions")] {
            std::fs::write(
                dir.join(format!("{name}.service")),
                format!(
                    "[D-BUS Service]\nName={name}\nExec=/bin/sh {}\n",
                    script.display()
                ),
            )
            .unwrap();
        }
    }
    let bus = Bus::with(&format!("<servicedir>{}</servicedir>", dir.display()));
    (bus, services)
}

fn starts(services: &tempfile::TempDir, app: &str) -> usize {
    let log = std::fs::read_to_string(services.path().join("log")).unwrap_or_default();
    log.lines().filter(|l| *l == app).count()
}

async fn next(watch: &mut Watch) -> Update {
    tokio::time::timeout(Duration::from_secs(5), watch.next())
        .await
        .expect("no update came")
        .unwrap()
}

async fn pid(bus: &Bus, name: &str) -> u32 {
    let dbus = fdo::DBusProxy::new(&bus.connect().await).await.unwrap();
    dbus.get_connection_unix_process_id(name.try_into().unwrap())
        .await
        .unwrap()
}

/// Whether the process is gone, or ended and not yet collected.
fn ends(pid: u32) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) if !stat.contains(") Z ") => std::thread::sleep(Duration::from_millis(20)),
            _ => return true,
        }
    }
    false
}

#[tokio::test]
async fn following_starts_an_app_with_a_service_file_once() {
    let (bus, services) = bus();
    let client = Client::new(bus.connect().await);
    let milk = Link::new(APP, "milk").unwrap();
    let mut watch = client.watch(&milk).await.unwrap();
    let Update::Card(card) = next(&mut watch).await else {
        panic!("the app was not started");
    };
    assert_eq!(card.title, "Buy milk");
    let app = pid(&bus, "org.example.Todo.Scrap").await;

    // Closed by the person: it stays closed.
    assert!(
        Command::new("kill")
            .arg(app.to_string())
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(next(&mut watch).await, Update::Away);
    let more = tokio::time::timeout(Duration::from_millis(1500), watch.next()).await;
    assert!(more.is_err(), "{more:?}");
    assert_eq!(starts(&services, APP), 1);
}

#[tokio::test]
async fn an_app_that_cannot_start_is_not_started_over_and_over() {
    let (bus, services) = bus();
    let client = Client::new(bus.connect().await);
    for id in ["a", "b", "c"] {
        // Copies of a client remember together.
        let mut watch = client
            .clone()
            .watch(&Link::new(BROKEN, id).unwrap())
            .await
            .unwrap();
        assert_eq!(next(&mut watch).await, Update::Away);
        let more = tokio::time::timeout(Duration::from_millis(700), watch.next()).await;
        assert!(more.is_err(), "{more:?}");
    }
    assert_eq!(starts(&services, BROKEN), 1);
    // A click asks by name, and hears that the app is not there.
    let e = client.info(&Link::new(BROKEN, "a").unwrap()).await;
    assert!(matches!(e, Err(Fault::Away(_))), "{e:?}");

    // No service file: away, as ever.
    let mut watch = client
        .watch(&Link::new("org.example.Other", "a").unwrap())
        .await
        .unwrap();
    assert_eq!(next(&mut watch).await, Update::Away);
}

fn scrap(bus: &Bus, args: &[&str], stdin: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_scrap"))
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_DATA_HOME", bus.dir.path())
        .env("XDG_DATA_DIRS", bus.dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The command may end before it reads.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn the_command_starts_an_app_and_the_app_ends_with_its_bus() {
    let (bus, _services) = bus();
    let done = scrap(
        &bus,
        &["info", "-"],
        "scrap://org.example.Todo/milk\trest\n",
    );
    assert!(done.status.success(), "{done:?}");
    assert!(String::from_utf8_lossy(&done.stdout).starts_with("Buy milk\n"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let app = runtime.block_on(pid(&bus, "org.example.Todo.Scrap"));
    drop(bus);
    if !ends(app) {
        let _ = Command::new("kill").arg(app.to_string()).status();
        panic!("still running");
    }
}

#[tokio::test]
async fn using_a_control_starts_an_app_that_is_not_running() {
    let (bus, services) = bus();
    let client = Client::new(bus.connect().await);
    let link = Link::new(APP, "milk").unwrap();
    let e = client.run(&link, "nothing", &Input::Press).await;
    assert!(matches!(e, Err(Fault::NotOffered(_))), "{e:?}");
    assert_eq!(starts(&services, APP), 1);
    let app = pid(&bus, "org.example.Todo.ScrapActions").await;
    drop(bus);
    assert!(ends(app));
}
