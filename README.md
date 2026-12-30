# Scrap

Copy a reminder in one app and paste it into a note in another, and it stays a reminder: it shows the current date, and checking it off in the note checks it off in the list. Neither app has code for the other.

An app describes one of its things as a small card. Any other app can draw that card, keep it up to date, and pass on what the person does with it. It works over D-Bus and the clipboard, on any Linux desktop.

- [docs/FORMAT.md](docs/FORMAT.md): the format and the D-Bus interface, for implementing it in any language.
- `src/`: a Rust library that does it for you.
- `scrap`: a shell command to look at, use and follow the things of other apps.

## Use it from a shell

```sh
cargo install --path .
scrap apps                 # which apps speak Scrap
scrap list APP-ID dentist  # things that match, each with its link
scrap watch LINK           # print a thing again whenever it changes
scrap run LINK done on     # check its box
```

`scrap help` shows the rest. [examples/todo.sh](examples/todo.sh) is a shell script that owns a thing itself.

## Use it in an app

```toml
[dependencies]
scrap-core = { git = "https://github.com/kuiperbelt-dev/scrap", default-features = false }
```

- To show other apps' things: `Client` and `Watch`.
- To offer your own: implement `Owner` and start a `Server`.
- `Card`, `Link` and `When` are the format.
- The library needs a Tokio runtime.

The default feature `cli` is the shell command.

## Limits

- A link works on the computer where its app runs. Elsewhere the last card is shown.
- Any program in your session can ask an app for its things, as with everything on the session bus. A sandboxed app can be allowed to look without being allowed to change.

## Check

```sh
cargo test                 # needs dbus-daemon and xdg-dbus-proxy; uses a private bus
cargo clippy --all-targets
cargo fmt --check
```

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer.

This project was written with substantial help from AI coding tools, and reviewed and tested by a human.
