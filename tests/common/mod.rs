//! A private bus for tests. Needs `dbus-daemon`; without it the tests fail.

#![allow(dead_code)] // Each test file uses its own part.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use scrap_core::{Owner, Server};
use zbus::Connection;

pub struct Bus {
    daemon: Child,
    pub address: String,
    pub dir: tempfile::TempDir,
}

impl Bus {
    pub fn new() -> Self {
        Self::with("")
    }

    /// A bus with more in its configuration: policies, or a folder of services.
    pub fn with(more: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("bus.conf");
        // No service folders: nothing of the real session can be started.
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>{more}</busconfig>"#
            ),
        )
        .unwrap();
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped())
            // Nothing the bus starts may find the live session.
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .spawn()
            .expect("dbus-daemon is needed");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Bus {
            daemon,
            address: address.trim().into(),
            dir,
        }
    }

    /// An app's things on this bus, on two connections of their own.
    pub async fn serve<O: Owner>(&self, apps: &[&str], owner: O) -> Server<O> {
        let (look, change) = (self.connect().await, self.connect().await);
        Server::start(&look, &change, apps, owner).await.unwrap()
    }

    pub async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}
