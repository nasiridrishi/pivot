# Pivot

**A macOS menu bar app that keeps your Mac on its steadiest internet connection.**

Pivot measures Ethernet, Wi-Fi and a USB-tethered Android phone side by side, shows how good each
one is for browsing, gaming, streaming and video calls, and switches between them with one click
or by itself.

It also makes Android USB tethering work on a Mac. Phones tether over RNDIS, which macOS has no
driver for, so Pivot speaks RNDIS itself, from userspace.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/panel-dark.webp">
  <img src="docs/images/panel-light.webp" width="618" alt="The Pivot panel listing Ethernet, Wi-Fi and a phone, each rated with dots for four uses, beside a card with the ping, jitter, loss, traffic and link speed of the Wi-Fi connection">
</picture>

## Features

- **Compares without switching.** Each connection is measured through its own interface, every
  two seconds, against servers near and far.
- **Ratings you can read at a glance.** One to five dots for browsing, gaming, streaming and video
  calls, from the delay, jitter and loss that matter to each.
- **Switches by itself, if you want it to.** It moves only when another connection has been
  clearly better for a minute, or at once when the one in use stops answering.
- **Counts the server you care about.** Name your work VPN or any other host, and it weighs the
  most. A Tailscale tunnel is found by itself.
- **Android USB tethering.** No kernel extension, no DriverKit and no change to System Integrity
  Protection. macOS sees an ordinary network interface.
- **Few rights.** Only one small helper runs as root. The app and everything that handles USB run
  as you.
- **A command line too.** Compare and switch from the terminal with `pivot`.

## Using it

| In the panel | What it means |
|---|---|
| Cable, Wi-Fi or phone icon | The connection, from green to red as its delay grows |
| Dots | Its rating from 1 to 5 for the use at the top of the column |
| Check mark | The connection in use |
| Star | Pivot recommends this one |
| Wand | Coloured while Pivot chooses by itself, gray while you do |

Click a connection to switch to it, or the wand to let Pivot choose. It starts switched off. Keep
the pointer on a connection for half a second to see its details. A connection that stops
answering leaves the list, unless it is the one in use: then it stays, dimmed.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/states-dark.webp">
  <img src="docs/images/states-light.webp" width="840" alt="Three panels: Pivot choosing by itself, the user choosing by hand with Wi-Fi recommended by a star, and Ethernet dimmed because it stopped answering">
</picture>

<sub>The pictures are drawn by the app's own code with sample data.</sub>

To use a phone, plug it in over USB and turn on USB tethering in the phone's settings. Pivot
connects by itself.

| Command | Purpose |
|---|---|
| `pivot status` | Show what the phone's link is doing |
| `pivot links` | Compare the connections |
| `pivot switch <interface>` | Use one connection |
| `pivot switch best` | Let Pivot keep choosing the steadiest |
| `pivot switch auto` | Let macOS choose |
| `pivot route [automatic\|always\|never]` | Show or choose when the Mac may use the phone |
| `pivot connect`, `pivot disconnect` | Bring the phone's link up or down |
| `pivot diagnose` | Collect everything needed to explain a problem |

## Install

There is no download yet, so you build it yourself. You need:

- an Apple Silicon Mac with macOS 14 or later (tested only on macOS 27)
- Rust 1.88 or later
- the Xcode Command Line Tools 26 or later; Xcode itself is not needed

```bash
git clone https://github.com/nasiridrishi/pivot.git
cd pivot
cargo build --release
scripts/build_app.sh
target/release/pivot install
```

`install` asks for your password once, for the root helper. To see everything it would change
first, run `target/release/pivot install --dry-run`. The app goes to `~/Applications` and the
command to `~/.local/bin`.

**Update:** uninstall, then install the new build. This resets the settings.

**Uninstall**, settings and logs included:

```bash
"$HOME/Library/Application Support/andeth/bin/pivot" uninstall
```

## How it works

```mermaid
flowchart LR
    app["Pivot.app<br/>SwiftUI menu bar app"] <--> daemon
    cli["pivot<br/>command line"] <--> daemon
    daemon["tetherd<br/>runs as you: measures, chooses,<br/>speaks RNDIS"] <--> helper
    phone["Android phone"] <-->|USB| daemon
    helper["tether-helper<br/>runs as root: interfaces,<br/>routing rank"] <--> mac["macOS networking"]
```

`tetherd` pings a few public servers through every connection and scores each one on slow replies,
jitter and loss. For a phone, it runs the RNDIS session over USB and hands Ethernet frames to
`tether-helper`, which feeds them to macOS through a virtual interface. The helper takes only
small fixed-size requests with no text in them, and only from your account.

| Path | What is in it |
|---|---|
| `app/` | The menu bar app, in Swift |
| `crates/tetherd` | The background service: measuring, choosing, the phone's link |
| `crates/tether-helper` | The root helper |
| `crates/tether` | The `pivot` command |
| `crates/andeth-rndis` | The RNDIS protocol, with no I/O |
| `crates/andeth-usb` | USB descriptors and finding RNDIS phones |
| `crates/andeth-proto` | What the service and the helper say to each other |

More detail:

- [docs/DESIGN.md](docs/DESIGN.md): scoring, ratings, how root rights are confined, known limits
- [docs/HOT_PATH.md](docs/HOT_PATH.md): what happens to each network frame, and measured speed
- [docs/SOURCES.md](docs/SOURCES.md): where each protocol constant was verified

The project was called andeth before. Its crates, folders and background jobs keep that name.

## Privacy

Pivot has no account, no analytics and no server of its own. To compare connections it pings
public servers run by Google, Vultr and, when a connection goes quiet, Cloudflare, plus your own
server if you name one or use Tailscale. That is about 6 MB a day on each connection, the phone's mobile data included. You can turn it
off in the settings.

## Limits

- Tested on one Mac with one phone, a Galaxy S23 Ultra. Phones are recognised by their USB class,
  not their model, so others that tether over RNDIS may work, but none has been tried.
- Apple Silicon only, and tethering is IPv4 only.
- It measures delay, jitter and loss, not speed. A slow but steady connection can rate too high
  for streaming.

[The full list](docs/DESIGN.md#known-limits) is in the design notes.

## Development

The tests need no phone:

```bash
cargo test
scripts/test_app.sh
```

## Licence

No licence has been chosen yet, so all rights are reserved for now.
