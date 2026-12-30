//! What a card, a link and a time may look like on the wire.

use scrap_core::card::{BadCard, Choice, MAX};
use scrap_core::{Card, Input, Link, Part, Picture, State, When};

const REMINDER: &str = r#"{"card":1,"link":"scrap://org.example.Todo/list%201/42","title":"Buy milk","type":"text/calendar","parts":[{"component":"Time","label":"Due","value":"2026-12-26T19:00:00-05:00[America/New_York]"},{"component":"CheckBox","id":"done","label":"Done","value":false}]}"#;

#[test]
fn a_card_is_written_as_it_was_read() {
    let card = Card::read(REMINDER.as_bytes()).unwrap();
    assert_eq!(card.link.as_ref().unwrap().id(), "list 1/42");
    assert_eq!(card.write().unwrap(), REMINDER);
}

#[test]
fn what_a_newer_app_adds_is_skipped() {
    let json = r#"{"card":1,"title":"Trip","mood":"happy","parts":[
        {"component":"Hologram","id":"h"},
        {"component":"Text","text":"Pack","blink":true},
        {"component":"CheckBox","id":"done","label":"Done","value":"maybe"}]}"#;
    let card = Card::read(json.as_bytes()).unwrap();
    assert_eq!(
        card.parts,
        [Part::Text {
            text: "Pack".into()
        }]
    );
}

#[test]
fn bad_cards_are_refused() {
    let read = |s: &str| Card::read(s.as_bytes()).unwrap_err();
    assert_eq!(read(r#"{"card":2,"heading":"x"}"#), BadCard::Format);
    assert_eq!(read(r#"{"title":"x"}"#), BadCard::NotACard);
    assert_eq!(read("Buy milk"), BadCard::NotACard);
    assert_eq!(read(r#"{"card":1,"title":"  "}"#), BadCard::NoTitle);
    assert_eq!(
        read(r#"{"card":1,"title":"x","link":"https://example.org/a"}"#),
        BadCard::NotACard
    );
    let twice = r#"{"card":1,"title":"x","parts":[{"component":"Button","id":"a","label":"A"},{"component":"Button","id":"a","label":"B"}]}"#;
    assert_eq!(read(twice), BadCard::Ids);
    assert_eq!(read(&" ".repeat(MAX + 1)), BadCard::TooBig);
    let long = Card::new(None, "x").with(Part::Text {
        text: "y".repeat(MAX),
    });
    assert_eq!(long.write().unwrap_err(), BadCard::TooBig);
}

#[test]
fn a_card_offers_only_its_own_controls() {
    let choice = |v: &str| Choice {
        value: v.into(),
        label: v.to_uppercase(),
    };
    let card = Card::new(None, "x")
        .with(Part::Button {
            id: "open".into(),
            label: "Open".into(),
            icon: None,
        })
        .with(Part::CheckBox {
            id: "done".into(),
            label: "Done".into(),
            value: false,
        })
        .with(Part::ChoicePicker {
            id: "list".into(),
            label: "List".into(),
            options: vec![choice("home"), choice("work")],
            value: "home".into(),
        });
    assert!(card.offers("open", &Input::Press));
    assert!(card.offers("done", &Input::Check(true)));
    assert!(card.offers("list", &Input::Choose("work".into())));
    assert!(!card.offers("open", &Input::Check(true)));
    assert!(!card.offers("done", &Input::Press));
    assert!(!card.offers("list", &Input::Choose("attic".into())));
    assert!(!card.offers("delete", &Input::Press));
}

#[test]
fn text_for_apps_that_do_not_know_cards_reads_like_a_message() {
    let now = "2026-12-21T08:00:00-05:00[America/New_York]"
        .parse()
        .unwrap();
    let card = Card::read(REMINDER.as_bytes()).unwrap();
    assert_eq!(card.text_at(false, &now), "Buy milk (Dec 26, 7:00 PM)");
    assert_eq!(card.text_at(true, &now), "Buy milk (Dec 26, 19:00)");

    let at = |when: &str| {
        let value = when.parse().unwrap();
        let card = Card::new(None, "Call").with(Part::Time {
            label: "Due".into(),
            value,
        });
        card.text_at(false, &now)
    };
    assert_eq!(at("2027-01-02"), "Call (Jan 2, 2027)");
    let movable = Card::new(None, "Call").with(Part::DateTimeInput {
        id: "due".into(),
        label: "Due".into(),
        value: "2027-01-02".parse().unwrap(),
    });
    assert_eq!(movable.text_at(false, &now), "Call (Jan 2, 2027)");
    assert_eq!(
        at("2026-12-26T19:00:00+00:00[Europe/London]"),
        "Call (Dec 26, 7:00 PM GMT)"
    );
    assert_eq!(at("2026-12-27T00:30:00Z"), "Call (Dec 26, 7:30 PM)");

    let notes = Card::new(None, "Pack").with(Part::Text {
        text: "boots, tent".into(),
    });
    assert_eq!(notes.text_at(false, &now), "Pack\nboots, tent");
}

#[test]
fn the_value_goes_with_the_title_and_the_moment_of_truth_stays_out_of_the_brackets() {
    let now = "2026-12-21T08:00:00-05:00[America/New_York]"
        .parse()
        .unwrap();
    let mut card = Card::new(None, "Total");
    card.value = Some("$4,310.00".into());
    card.as_of = Some("2026-12-20T23:05:00Z".parse().unwrap());
    assert_eq!(card.text_at(false, &now), "Total: $4,310.00");
    assert_eq!(
        card.to_details(),
        "Total: $4,310.00\nAs of: 2026-12-20 23:05 UTC"
    );
    assert_eq!(Card::read(card.write().unwrap().as_bytes()).unwrap(), card);
    let due = card.clone().with(Part::Time {
        label: "Due".into(),
        value: "2026-12-26".parse().unwrap(),
    });
    assert_eq!(due.text_at(false, &now), "Total: $4,310.00 (Dec 26)");
}

#[test]
fn a_terminal_gets_every_part() {
    let card = Card::read(REMINDER.as_bytes()).unwrap().with(Part::Button {
        id: "x".into(),
        label: "X".into(),
        icon: None,
    });
    assert_eq!(
        card.to_details(),
        "Buy milk\nDue: 2026-12-26 19:00 EST\n[ ] Done"
    );
}

#[test]
fn links() {
    let link = Link::new("org.example.Todo", "a b/ü?#%").unwrap();
    assert_eq!(
        link.to_string(),
        "scrap://org.example.Todo/a%20b/%C3%BC%3F%23%25"
    );
    assert_eq!(link.to_string().parse(), Ok(link));
    for bad in [
        "scrap://org.example.Todo",
        "scrap://org.example.Todo/",
        "scrap:///42",
        "scrap://todo/42",
        "scrap://org.example.Todo;rm/42",
        "scrap://org.example.Todo/a%2",
        "scrap://org.example.Todo/a%zz",
        "scrap://org.example.Todo/%FF",
        "scrap://org.example.Todo/a%00b",
        "scrap://org.example.Todo/a?b",
        "file://org.example.Todo/42",
    ] {
        assert!(bad.parse::<Link>().is_err(), "{bad}");
    }
}

#[test]
fn times_keep_their_kind() {
    for s in [
        "2026-12-26",
        "2026-12-26T19:00:00-05:00[America/New_York]",
        "2026-12-27T00:00:00Z",
    ] {
        assert_eq!(s.parse::<When>().unwrap().to_string(), s);
    }
    for bad in [
        "2026-12-26T19:00:00",
        "2026-13-01",
        "tomorrow",
        "2026-12-26T19:00[Mars/Olympus]",
        "",
    ] {
        assert!(bad.parse::<When>().is_err(), "{bad}");
    }
}

#[test]
fn a_clock_time_outlives_a_change_of_zone_rules() {
    // Written when the zone was thought to be at -04:00 that day: seven in the evening is what was meant.
    let when: When = "2026-12-26T19:00:00-04:00[America/New_York]"
        .parse()
        .unwrap();
    assert_eq!(
        when.to_string(),
        "2026-12-26T19:00:00-05:00[America/New_York]"
    );
}

const NEW_PARTS: &str = r#"{"card":1,"title":"Backup","parts":[{"component":"Image","data":"iVBORw0KGgo=","alt":"a disk"},{"component":"Progress","label":"Copying","value":0.625,"ends":"2026-12-21T13:14:00Z","state":"running"},{"component":"DateTimeInput","id":"next","label":"Next","value":"2026-12-28"}]}"#;

#[test]
fn pictures_progress_and_times_to_pick() {
    let card = Card::read(NEW_PARTS.as_bytes()).unwrap();
    assert_eq!(card.write().unwrap(), NEW_PARTS);
    let now = "2026-12-21T08:00:00-05:00[America/New_York]"
        .parse()
        .unwrap();
    assert_eq!(
        card.text_at(false, &now),
        "Backup (Dec 28)\nCopying: 62%, 14 minutes left"
    );
    assert!(card.offers("next", &Input::Pick("2027-01-01".parse().unwrap())));
    assert_eq!(
        card.resolve("next", Input::Choose("2027-01-01".into())),
        Some(Input::Pick("2027-01-01".parse().unwrap()))
    );
    assert_eq!(card.resolve("next", Input::Choose("soon".into())), None);
}

#[test]
fn progress_in_words() {
    let now = "2026-12-21T13:00:00Z".parse().unwrap();
    let said = |value, ends: &str, state| {
        let ends = (!ends.is_empty()).then(|| ends.parse().unwrap());
        scrap_core::card::progress_text(value, ends, state, now)
    };
    use State::*;
    assert_eq!(said(Some(0.999), "", Running), "99%");
    assert_eq!(said(None, "", Running), "running");
    assert_eq!(said(None, "2026-12-21T13:00:30Z", Running), "1 minute left");
    assert_eq!(said(None, "2026-12-21T15:00:00Z", Running), "2 hours left");
    assert_eq!(
        said(None, "2026-12-21T14:05:00Z", Running),
        "1 hour 5 minutes left"
    );
    assert_eq!(said(None, "2026-12-24T13:00:00Z", Running), "3 days left");
    // Past its end and not yet said to be done.
    assert_eq!(said(Some(0.5), "2026-12-21T12:00:00Z", Running), "50%");
    assert_eq!(
        said(Some(0.5), "2026-12-21T14:00:00Z", Paused),
        "50%, paused"
    );
    assert_eq!(said(Some(0.5), "", Failed), "50%, failed");
    assert_eq!(said(Some(1.0), "", Done), "done");
}

#[test]
fn new_parts_that_are_wrong() {
    let read =
        |part: &str| Card::read(format!(r#"{{"card":1,"title":"x","parts":[{part}]}}"#).as_bytes());
    // Left out, like any part that cannot be read.
    for part in [
        r#"{"component":"Image","data":"R0lGODlh","alt":"a gif"}"#,
        r#"{"component":"Image","data":"not base64","alt":"x"}"#,
        r#"{"component":"Image","data":"iVBORw0KGgo="}"#,
        r#"{"component":"Progress","label":"x","state":"sleeping"}"#,
        r#"{"component":"DateTimeInput","id":"a","label":"x","value":"soon"}"#,
    ] {
        assert!(read(part).unwrap().parts.is_empty(), "{part}");
    }
    let no_words = r#"{"component":"Image","data":"iVBORw0KGgo=","alt":" "}"#;
    assert_eq!(read(no_words).unwrap_err(), BadCard::Alt);
    let too_far = r#"{"component":"Progress","label":"x","value":1.5,"state":"running"}"#;
    assert_eq!(read(too_far).unwrap_err(), BadCard::Progress);
    let nan = Card::new(None, "x").with(Part::Progress {
        label: "x".into(),
        value: Some(f64::NAN),
        ends: None,
        state: State::Running,
    });
    assert_eq!(nan.write().unwrap_err(), BadCard::Progress);
    assert!(Picture::new(b"GIF89a".to_vec()).is_none());
}
