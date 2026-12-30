//! `scrap`: other apps' things from a shell.

use std::error::Error;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{ExitCode, Stdio};

use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use scrap_core::{
    ADD_MAX, App, Card, Client, Fault, Formats, Input, LIST_MAX, Link, MIME, Owner, Part, Query,
    Server, Update, apps, same_type,
};
use tokio::process::Command;
use wl_clipboard_rs::{copy, paste};
use zbus::Connection;

/// Look at, open, use and follow the things of other apps.
///
/// Exit codes: 0 done, 1 failed, 2 wrong usage, 3 no such thing, 4 the app is not there.
#[derive(Parser)]
#[command(name = "scrap", version)]
struct Args {
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Print the things of an app, a line each: link, title and value, first time
    List {
        app: String,
        /// Only those that match these words
        words: Vec<String>,
        /// Only this MIME type
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<String>,
        /// Only what is selected in the app
        #[arg(long)]
        selected: bool,
        /// No more than this many, at most 200
        #[arg(long)]
        limit: Option<u32>,
        /// A whole card on each line
        #[arg(long)]
        json: bool,
    },
    /// Give an app something new, and print its link
    #[command(allow_missing_positional = true)]
    Add {
        /// A file, or - for standard input; before it the app, when it is not the only one that accepts the
        /// type. With --from-clipboard there is no file
        #[arg(value_name = "[APP] FILE", num_args = 0..=2)]
        what: Vec<String>,
        /// The MIME type, when the file name does not say it
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<String>,
        /// What is on the clipboard, in every format the app accepts and as plain text
        #[arg(long, conflicts_with = "kind")]
        from_clipboard: bool,
    },
    /// Put a thing in its app's trash
    Remove {
        /// A link, or - to read links from the first column of standard input
        link: String,
    },
    /// Print the apps that speak Scrap: id, what each has, what each accepts
    Apps,
    /// Print what a thing is
    Info {
        /// A link, or - to read links from the first column of standard input
        link: String,
        #[arg(long)]
        json: bool,
    },
    /// Open it in its own app
    Show { link: Link },
    /// Use one of its controls: a button takes no value, a check box takes on or off
    Run {
        link: Link,
        action: String,
        value: Option<String>,
    },
    /// Print it again each time it changes
    Watch {
        link: Link,
        #[arg(long)]
        json: bool,
    },
    /// Put it on the clipboard: live for apps that know cards, text for the others
    Copy {
        /// Without a link, a card is read from standard input
        link: Option<Link>,
        /// Offer the card until something else is copied
        #[arg(long, hide = true, conflicts_with = "link")]
        stay: bool,
    },
    /// Print the card on the clipboard
    Paste {
        #[arg(long)]
        json: bool,
    },
    /// Turn text from standard input into a card: the first line is the title
    Card,
    /// Answer for an app with a program of your own, called as PROGRAM info ID, PROGRAM show ID and
    /// PROGRAM run ID ACTION [VALUE]
    Serve { app: String, program: String },
}

type Outcome = Result<(), Box<dyn Error>>;

#[tokio::main]
async fn main() -> ExitCode {
    let done = go(Args::parse().what).await;
    let error = match done {
        Ok(()) => return ExitCode::SUCCESS,
        Err(e) => e,
    };
    let (text, code) = match error.downcast_ref::<Fault>() {
        Some(Fault::NotFound(t)) => (format!("no such thing: {t}"), 3),
        Some(Fault::Away(t)) => (format!("the app is not there: {t}"), 4),
        Some(Fault::NotOffered(t)) => (format!("not offered: {t}"), 1),
        Some(Fault::Refused(t) | Fault::Failed(t)) => (t.clone(), 1),
        Some(Fault::Waiting(t)) => (format!("the app is asking: {t}"), 1),
        _ => (error.to_string(), 1),
    };
    eprintln!("scrap: {text}");
    ExitCode::from(code)
}

async fn go(what: What) -> Outcome {
    match what {
        What::Info { link, json } => {
            let client = client().await?;
            for link in links(&link)? {
                print(&client.info(&link).await?, json)?;
            }
            Ok(())
        }
        What::List {
            app,
            words,
            kind,
            selected,
            limit,
            json,
        } => {
            let query = Query {
                text: (!words.is_empty()).then(|| words.join(" ")),
                kind,
                selected,
                limit,
            };
            let found = client().await?.list(&app, &query).await?;
            let mut out = std::io::stdout().lock();
            for card in &found.cards {
                if json {
                    writeln!(out, "{}", card.write()?)?;
                } else {
                    writeln!(out, "{}", line(card))?;
                }
            }
            out.flush()?;
            // Not when the person asked for so many.
            if found.more && limit.is_none_or(|n| n > LIST_MAX) {
                eprintln!("scrap: there are more; add words to look for");
            }
            Ok(())
        }
        What::Add {
            what,
            kind,
            from_clipboard,
        } => match (from_clipboard, what.as_slice()) {
            (true, []) => add_clipboard(None).await,
            (true, [app]) => add_clipboard(Some(app.clone())).await,
            (false, [file]) => add(None, file, kind).await,
            (false, [app, file]) => add(Some(app.clone()), file, kind).await,
            (true, _) => Err("a file and the clipboard: give one of them".into()),
            (false, _) => Err("say what to add: a file, - or --from-clipboard".into()),
        },
        What::Remove { link } => {
            let client = client().await?;
            for link in links(&link)? {
                client.remove(&link).await?;
            }
            Ok(())
        }
        What::Apps => {
            let mut out = std::io::stdout().lock();
            for app in apps::installed() {
                let (has, accepts) = (app.has.join(";"), app.accepts.join(";"));
                writeln!(out, "{}\t{has}\t{accepts}", app.id)?;
            }
            Ok(out.flush()?)
        }
        What::Show { link } => {
            let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
            Ok(client().await?.show(&link, token.as_deref()).await?)
        }
        What::Run {
            link,
            action,
            value,
        } => {
            let client = client().await?;
            let input = match value {
                None => Input::Press,
                Some(v) => input_for(&client.info(&link).await?, &action, v)?,
            };
            Ok(client.run(&link, &action, &input).await?)
        }
        What::Watch { link, json } => {
            let mut watch = client().await?.watch(&link).await?;
            while let Some(update) = watch.next().await {
                match update {
                    Update::Card(card) => print(&card, json)?,
                    Update::Gone => eprintln!("scrap: gone"),
                    Update::Away => eprintln!("scrap: the app has closed"),
                }
            }
            Err("the session bus is gone".into())
        }
        What::Copy { stay: true, .. } => offer(&Card::read(stdin()?.as_bytes())?),
        What::Copy { link, .. } => {
            let card = match link {
                Some(link) => client().await?.info(&link).await?,
                None => Card::read(stdin()?.as_bytes())?,
            };
            copy_card(&card)
        }
        What::Paste { json } => {
            let kind = paste::MimeType::Specific(MIME);
            let (mut pipe, _) = paste::get_contents(
                paste::ClipboardType::Regular,
                paste::Seat::Unspecified,
                kind,
            )?;
            let mut bytes = Vec::new();
            pipe.by_ref()
                .take(scrap_core::card::MAX as u64 + 1)
                .read_to_end(&mut bytes)?;
            print(&Card::read(&bytes)?, json)
        }
        What::Card => {
            let text = stdin()?;
            let (title, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
            let mut card = Card::new(None, title.trim());
            if !rest.trim().is_empty() {
                card = card.with(Part::Text {
                    text: rest.trim().into(),
                });
            }
            print(&card, true)
        }
        What::Serve { app, program } => {
            let bus = Connection::session().await?;
            let change = Connection::session().await?;
            let _server = Server::start(&bus, &change, &[&app], Program(program)).await?;
            // Until interrupted, or the bus is gone.
            let mut bus = zbus::MessageStream::from(bus);
            tokio::select! {
                interrupted = tokio::signal::ctrl_c() => Ok(interrupted?),
                () = async { while bus.next().await.is_some_and(|m| m.is_ok()) {} } => Ok(()),
            }
        }
    }
}

/// The links an argument means: itself, or with `-` the first column of each line of standard input. All are
/// read before the first is used, so a bad line stops everything before anything is done.
fn links(argument: &str) -> Result<Vec<Link>, Box<dyn Error>> {
    if argument != "-" {
        return Ok(vec![argument.parse()?]);
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok(l.split('\t').next().unwrap_or(l).trim().parse()?))
        .collect()
}

/// A thing on one line, the columns apart by tabs.
fn line(card: &Card) -> String {
    let field = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    let time = card.parts.iter().find_map(|p| match p {
        Part::Time { value, .. } | Part::DateTimeInput { value, .. } => Some(value.to_string()),
        _ => None,
    });
    format!(
        "{}\t{}\t{}",
        card.link.as_ref().map(Link::to_string).unwrap_or_default(),
        field(&card.headline()),
        time.unwrap_or_default()
    )
}

/// The type a file name says, for the few that things usually come in.
fn type_of(file: &str) -> Option<&'static str> {
    let extension = Path::new(file).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "pdf" => "application/pdf",
        _ => return None,
    })
}

async fn add(app: Option<String>, file: &str, kind: Option<String>) -> Outcome {
    let installed = apps::installed();
    let kind = match kind.or_else(|| type_of(file).map(str::to_string)) {
        Some(kind) => kind,
        // An app that accepts one type needs no telling.
        None => installed
            .iter()
            .find(|a| Some(&a.id) == app.as_ref() && a.accepts.len() == 1)
            .map(|a| a.accepts[0].clone())
            .ok_or("say what it is with --type")?,
    };
    let app = match app {
        Some(app) => app,
        None => only(&installed, std::slice::from_ref(&kind))?,
    };
    let mut data = Vec::new();
    if file == "-" {
        read_to_add(std::io::stdin(), &mut data)?;
    } else {
        let file = std::fs::File::open(file).map_err(|e| format!("{file}: {e}"))?;
        read_to_add(file, &mut data)?;
    }
    send(&app, Formats::from([(kind, data)])).await
}

fn read_to_add(from: impl Read, into: &mut Vec<u8>) -> std::io::Result<usize> {
    // One byte more than the owner takes, so that it says it is too big.
    from.take(ADD_MAX as u64 + 1).read_to_end(into)
}

async fn send(app: &str, formats: Formats) -> Outcome {
    let link = client().await?.add(app, &formats).await?;
    writeln!(std::io::stdout(), "{link}")?;
    Ok(())
}

/// The one installed app that accepts any of these types.
fn only(installed: &[App], kinds: &[String]) -> Result<String, Box<dyn Error>> {
    let able: Vec<&str> = installed
        .iter()
        .filter(|a| {
            a.accepts
                .iter()
                .any(|t| kinds.iter().any(|k| same_type(t, k)))
        })
        .map(|a| a.id.as_str())
        .collect();
    match able.as_slice() {
        [one] => Ok(one.to_string()),
        [] => Err(format!("no app says it accepts {}", kinds.join(", ")).into()),
        _ => Err(format!("say which app: {}", able.join(", ")).into()),
    }
}

const TEXT: &str = "text/plain";

/// The app for what a clipboard offers. Nearly everything is offered as plain text too, so plain text only
/// decides when no app takes anything else there is.
fn app_for(installed: &[App], offered: &[String]) -> Result<String, Box<dyn Error>> {
    let other: Vec<String> = offered
        .iter()
        .filter(|t| !same_type(t, TEXT))
        .cloned()
        .collect();
    let taken = |k: &String| {
        installed
            .iter()
            .any(|a| a.accepts.iter().any(|t| same_type(t, k)))
    };
    let special: Vec<String> = other.into_iter().filter(taken).collect();
    match special.is_empty() && offered.iter().any(|t| same_type(t, TEXT)) {
        true => only(installed, &[TEXT.into()]),
        false if special.is_empty() => only(installed, offered),
        false => only(installed, &special),
    }
}

/// Which of the offered types to hand over: one of each the app accepts, and plain text. UTF-8 goes first.
fn wanted(offered: &[String], accepts: &[String]) -> Vec<String> {
    let mut sorted: Vec<&String> = offered.iter().collect();
    sorted.sort_by_key(|t| {
        (
            !t.to_ascii_lowercase().ends_with("charset=utf-8"),
            t.as_str(),
        )
    });
    let mut chosen: Vec<String> = Vec::new();
    for kind in sorted {
        let asked = same_type(kind, TEXT) || accepts.iter().any(|a| same_type(a, kind));
        if asked && !chosen.iter().any(|c| same_type(c, kind)) {
            chosen.push(kind.clone());
        }
    }
    chosen
}

async fn add_clipboard(app: Option<String>) -> Outcome {
    let (board, seat) = (paste::ClipboardType::Regular, paste::Seat::Unspecified);
    let offered: Vec<String> = paste::get_mime_types(board, seat)?.into_iter().collect();
    let installed = apps::installed();
    let app = match app {
        Some(app) => app,
        None => app_for(&installed, &offered)?,
    };
    let accepts = installed
        .iter()
        .find(|a| a.id == app)
        .map_or(&[][..], |a| &a.accepts);
    let mut formats = Formats::new();
    for kind in wanted(&offered, accepts) {
        let (pipe, _) = paste::get_contents(board, seat, paste::MimeType::Specific(&kind))?;
        let mut data = Vec::new();
        read_to_add(pipe, &mut data)?;
        formats.insert(kind, data);
    }
    if formats.is_empty() {
        return Err("there is nothing on the clipboard it takes".into());
    }
    send(&app, formats).await
}

async fn client() -> Result<Client, Fault> {
    Ok(Client::new(Connection::session().await?))
}

fn stdin() -> std::io::Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .take(scrap_core::card::MAX as u64 + 1)
        .read_to_string(&mut text)?;
    Ok(text)
}

fn print(card: &Card, json: bool) -> Outcome {
    let text = if json {
        card.write()?
    } else {
        card.to_details()
    };
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}")?;
    Ok(out.flush()?)
}

/// The control says what the word means: `on` checks a box but is an ordinary value in a list.
fn input_for(card: &Card, action: &str, value: String) -> Result<Input, Box<dyn Error>> {
    match card.parts.iter().find(|p| p.id() == Some(action)) {
        Some(Part::CheckBox { .. }) => match value.as_str() {
            "on" | "true" | "yes" => Ok(Input::Check(true)),
            "off" | "false" | "no" => Ok(Input::Check(false)),
            _ => Err("a check box takes on or off".into()),
        },
        Some(Part::ChoicePicker { .. }) => Ok(Input::Choose(value)),
        Some(Part::DateTimeInput { .. }) => Ok(Input::Pick(value.parse()?)),
        Some(_) => Err("a button takes no value".into()),
        None => Err(Fault::NotOffered(action.into()).into()),
    }
}

/// The clipboard asks the program that copied for the data at each paste, so a second `scrap` stays behind.
fn copy_card(card: &Card) -> Outcome {
    let mut helper = std::process::Command::new(std::env::current_exe()?)
        .args(["copy", "--stay"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // It outlives this program, and must hold no pipe of its caller open.
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    if let Some(mut pipe) = helper.stdin.take() {
        pipe.write_all(card.write()?.as_bytes())?;
    }
    let mut said = [0];
    match helper.stdout.take().map(|mut pipe| pipe.read(&mut said)) {
        Some(Ok(1)) => Ok(()),
        _ => Err("the clipboard could not be reached".into()),
    }
}

/// Puts the card on the clipboard, says so with one byte, and serves it until something else is copied.
fn offer(card: &Card) -> Outcome {
    let source = |text: String, kind: copy::MimeType| copy::MimeSource {
        source: copy::Source::Bytes(text.into_bytes().into()),
        mime_type: kind,
    };
    let mut sources = vec![source(card.write()?, copy::MimeType::Specific(MIME.into()))];
    for kind in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
        sources.push(source(
            card.to_text(h24()),
            copy::MimeType::Specific(kind.into()),
        ));
    }
    let mut options = copy::Options::new();
    options.foreground(true);
    // The library takes "+json" for text and would offer the card itself to those who ask for text.
    options.omit_additional_text_mime_types(true);
    let ready = options.prepare_copy_multi(sources)?;
    let mut out = std::io::stdout().lock();
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(ready.serve()?)
}

/// Whether the region of the locale writes 19:00 rather than 7:00 PM.
fn h24() -> bool {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .find_map(set)
        .unwrap_or_default();
    let region = locale
        .split(['.', '@'])
        .next()
        .and_then(|l| l.split_once('_'))
        .map_or("", |(_, r)| r);
    !["US", "CA", "AU", "NZ", "IN", "PH", "MX"].contains(&region)
}

/// An owner that is a program, called once for each question. It says so with its exit code: 3 for a thing it
/// does not have.
struct Program(String);

impl Program {
    async fn call(&self, args: &[&str]) -> Result<Vec<u8>, Fault> {
        let done = Command::new(&self.0)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| Fault::Failed(e.to_string()))?;
        let said = || String::from_utf8_lossy(&done.stderr).trim().to_string();
        match done.status.code() {
            Some(0) => Ok(done.stdout),
            Some(3) => Err(Fault::NotFound(said())),
            _ => Err(Fault::Failed(said())),
        }
    }
}

impl Owner for Program {
    async fn info(&self, id: &str) -> Result<Card, Fault> {
        Card::read(&self.call(&["info", id]).await?).map_err(|e| Fault::Failed(e.to_string()))
    }

    async fn show(&self, id: &str, _token: Option<String>) -> Result<(), Fault> {
        self.call(&["show", id]).await.map(drop)
    }

    async fn run(&self, id: &str, action: &str, input: Input) -> Result<(), Fault> {
        let mut args = vec!["run", id, action];
        let when;
        match &input {
            Input::Press => {}
            Input::Check(b) => args.push(if *b { "on" } else { "off" }),
            Input::Choose(v) => args.push(v),
            Input::Pick(value) => {
                when = value.to_string();
                args.push(&when);
            }
        }
        self.call(&args).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    fn app(id: &str, accepts: &[&str]) -> App {
        App {
            id: id.into(),
            name: id.into(),
            has: Vec::new(),
            accepts: strings(accepts),
        }
    }

    #[test]
    fn a_listed_thing_shows_its_value_with_its_title() {
        let mut card = Card::new(None, "Total");
        card.value = Some("$5".into());
        assert_eq!(line(&card), "\tTotal: $5\t");
    }

    #[test]
    fn the_clipboard_gives_what_the_app_takes_and_plain_text() {
        let offered = strings(&[
            "text/html",
            "text/plain",
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "application/x-openoffice-link;windows_formatname=\"Link\"",
        ]);
        let cells = app("s.Sheet", &["application/x-openoffice-link"]);
        let notes = app("n.Notes", &["text/plain"]);
        assert_eq!(
            wanted(&offered, &cells.accepts),
            [
                "text/plain;charset=utf-8",
                "application/x-openoffice-link;windows_formatname=\"Link\""
            ]
        );
        assert_eq!(wanted(&offered, &[]), ["text/plain;charset=utf-8"]);

        let both = [notes, cells];
        assert_eq!(app_for(&both, &offered).unwrap(), "s.Sheet");
        assert_eq!(
            app_for(&both, &strings(&["text/plain"])).unwrap(),
            "n.Notes"
        );
        assert!(app_for(&both, &strings(&["image/png"])).is_err());
    }
}
