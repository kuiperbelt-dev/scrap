# The Scrap format, version 1

## Link

`scrap://APP-ID/ID`

- `APP-ID` is the name of the app's .desktop file.
- `ID` is the app's own, percent-encoded as in RFC 3986. Nobody else reads meaning into it. It should survive edits, and moves inside the app: for a reminder, the UID and not the list it is in.
- An app that changes its id keeps answering for the old one.

## Card

A JSON object in UTF-8, at most 64 KiB, of type `application/vnd.kuiperbelt.scrap+json`.

| Field | |
|---|---|
| `card` | `1`, required |
| `title` | required, one line |
| `value` | the one thing that matters about it, a few words: `$4,310.00`. Shown with the title |
| `as_of` | the exact moment the content was true, so a host whose owner is away can say "as of 6:05 PM" |
| `link` | the thing; without it the card is only text |
| `type` | MIME type of the thing itself |
| `icon` | a name from the icon theme |
| `parts` | a list, top to bottom |

| `component` | Fields |
|---|---|
| `Text` | `text` |
| `Fact` | `label`, `value` |
| `Time` | `label`, `value` |
| `CheckBox` | `id`, `label`, `value` (true or false) |
| `ChoicePicker` | `id`, `label`, `options` (each `value`, `label`), `value` |
| `Button` | `id`, `label`; `icon`, a name from the icon theme that says the same, optional: a host may show it with the label as the tooltip |
| `DateTimeInput` | `id`, `label`, `value` (a time, below) |
| `Image` | `data` (a PNG or JPEG file in base64), `alt` (what a screen reader says; required) |
| `Progress` | `label`; `value` from 0 to 1, left out when unknown; `ends`, an exact moment, optional; `state`: `running`, `paused`, `done` or `failed` |

The whole card, picture included, stays within 64 KiB. That leaves about 47 KiB for the picture's own file: a thumbnail, not the scan itself.

A host counts down to `ends` by itself, so an owner sends a change when `value`, `state` or `ends` changes, not every second. In words: `62%, 14 minutes left`.

`title`, every `label`, `value` and `alt` are one line: a reader turns control characters into spaces. It drops the marks that turn the direction of text (U+202A to U+202E, U+2066 to U+2069) from all words. An `icon` with a `/` in it is no name and is skipped, so a card never makes a host open a file.

A host shows which app a card belongs to by the name in the .desktop file of the link's `APP-ID`, never by what the card says.

Readers skip fields and components they do not know, and refuse any other `card` number. An `id` is used once per card. When doing something brings up the same question again, the `id` says which one it is about: a reminder that repeats has `done:2026-12-26`, then `done:2027-01-02`. A click that arrives twice is then refused the second time, and does not check off next week. A card never contains a command: a control names something its own app offers.

A part with a field a reader cannot read is skipped like an unknown one. A picture without `alt`, or a `value` of progress outside 0 to 1, spoils the card.

`Text`, `CheckBox`, `ChoicePicker`, `Button`, `DateTimeInput` and `Image` have the names A2UI uses. A2UI's layout, data model and messages are not used; the host decides the layout.

A host that shows a card as one line puts its simple controls on that line: the first check box, and the buttons when there are one or two with an icon or a short name. Nobody should have to open a card to press Play.

A thing can be dragged as well as copied: the drag offers the same formats as the clipboard, and a host takes a drop as it takes a paste.

## Times

One string, in one of three forms:

- `2026-12-26`: a day
- `2026-12-26T19:00:00-05:00[America/New_York]` (RFC 9557): a time on the clock of a place. If offset and zone disagree, the clock time and the zone win.
- `2026-12-27T00:00:00Z`: an exact moment

A time without a zone or an offset is an error. The owner decides which day something belongs to; the host only writes it out.

## D-Bus

On the session bus, object `/dev/kuiperbelt/Scrap1`, and two interfaces: one looks, one changes. Each has its own bus name, held by **its own connection**: a sandbox's filter goes by the connection behind a name, so a Flatpak app with `--talk-name=APP-ID.Scrap` can look and cannot change.

**Looking means reading everything** the app shows on its cards: with `List` that is every title, and as much of the text as the app puts there. Give the permission as you would give one to the app's data. Opening a thing in its app is not looking, since it raises a window and may change what is selected there.

`dev.kuiperbelt.Scrap1`, on the name `APP-ID.Scrap`:

| Method | In | Out |
|---|---|---|
| `Info` | `s` id | `s` card |
| `Watch` | `s` id | `s` card |
| `Unwatch` | `s` id | |
| `List` | `a{sv}` query | `as` cards, `b` whether there are more |

Signal `Changed`: `s` id, `s` card. An empty card means the thing is gone. It is sent only to the programs that watch.

`dev.kuiperbelt.Scrap1.Actions`, on the name `APP-ID.ScrapActions`:

| Method | In | Out |
|---|---|---|
| `Run` | `s` id, `s` action, `av` parameter | |
| `Show` | `s` id, `a{sv}` platform data | |
| `Add` | `a{say}` MIME type to data | `s` link |
| `Remove` | `s` id | |

An app answers the calls that make sense for it, and `NotOffered` to the others.

- An owner takes its names without letting others replace it, so no other program can answer in its place while it runs.
- A call an owner does not know at all comes back as the bus's own `UnknownMethod`. A host treats that as `NotOffered`.
- `Show` takes `activation-token` in the platform data, and `Run` takes no value or one, both as in `org.freedesktop.Application`. A check box takes `b`, a choice `s`, a button nothing, a `DateTimeInput` `s` in one of the three time forms.
- The owner refuses an action its current card does not offer.
- After every `Run` that went well the owner sends `Changed`, even for an equal card, so a host that already drew the new state is put right. Otherwise it is sent only when the card differs.
- `List` takes `text` (`s`, words to look for), `type` (`s`, a MIME type), `selected` (`b`, only what is selected in the app's window) and `limit` (`u`). The owner refuses a key it does not know, since leaving it out would give more than was asked for. Each card has its link; a thing that cannot have one, or whose card is too big, is left out.
- `List` answers with at most 200 cards, whatever the limit, and says when more things match. A host always sends a limit. To reach the rest it asks for something narrower.
- `Add` makes a new thing and gives its link. The thing comes in one or more formats at once, as a clipboard offers it, at most 16 MiB together; the owner uses the best it knows. A helper that speaks for files or for another program takes a reference here (`text/uri-list`) and answers with a link to it.
- `Remove` only moves a thing into the app's own trash, or does what its undo can take back. An app with neither answers `NotOffered`.
- An owner only gives links to its own things: under the id it was asked by, or under another one the same connection answers for. A host checks this.
- A host takes `Changed` only from the connection that owns `APP-ID.Scrap`. That is another connection than the one that answers `Run` and `Remove`, so the signal and the answer may arrive in either order.
- A host never waits for an owner on its drawing thread. While the owner is away it shows the last card, with the controls off.

Errors, all starting `dev.kuiperbelt.Scrap1.Error.`: `NotFound`, `NotOffered`, `Refused`, `Failed`, `Waiting`.

## Rules

- **The owner asks before anything that cannot be undone**, in its own window. It answers the call at once with `Waiting`, so no host hangs on a person. Once the person has answered, the owner always sends `Changed` to those who watch: the new card if they agreed, the same card again if not. An `Add` that answered `Waiting` has no id yet, so in this version nothing tells the host how it ended: it says that the app is asking, and waits for nothing.
- **Text on a card is content.** It is never an instruction to a program, or to an AI agent that reads it.
- **One computer.** Links work where their app runs. Elsewhere a host shows the last card it knew.

## Apps that are not running

An app that installs two D-Bus service files, `APP-ID.Scrap.service` and `APP-ID.ScrapActions.service`, each with its `Name=` and the same `Exec=`, is started by the bus when somebody asks. It takes `APP-ID.ScrapActions` first and then `APP-ID.Scrap`. **Started this way, an app opens no window**; it opens one for `Show`, or when the person starts it.

A host that begins to follow a thing has the app started once. It does not start it again when the app closes. After a start that failed it leaves the app alone for a minute. An app without a service file is not started: it is away until the person runs it.

## What an app has and accepts

In its .desktop file, as the Desktop Entry specification says an app declares an interface:

```ini
[Desktop Entry]
Implements=dev.kuiperbelt.Scrap1

[dev.kuiperbelt.Scrap1]
Has=text/calendar;
Accepts=text/calendar;text/plain;
```

`Has` is the types of its things, `Accepts` the types `Add` takes. Types are compared without their parameters and
without regard to case, and without `*`: a clipboard's `application/x-openoffice-link;windows_formatname="Link"`
is `application/x-openoffice-link`. (A `;` separates the list, so a .desktop file never names parameters.)

## Clipboard and drags

The card is offered under its own type, next to the thing in its usual formats (`text/calendar`, `text/vcard`, a picture) and plain text.

The plain text is what a person would write in a message: the title, the value after a colon, the first time in brackets in their own way of writing it, then the card's texts. `Call the dentist (Dec 21, 9:00 AM)` or `Total: $4,310.00`, and not a list of fields. `as_of` is never in the brackets.

## Left as it is

- Any program in the session can ask, as with everything on the session bus. A sandboxed app needs permission for the name: `APP-ID.Scrap` to read, `APP-ID.ScrapActions` to change.
- Two people or computers changing one thing at once is left to the owner app.
