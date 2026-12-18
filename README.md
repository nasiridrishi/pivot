# Pivot

A macOS menu bar app that compares your internet connections (Ethernet, Wi-Fi, a USB-tethered
Android phone) and switches to the steadiest one, by hand or by itself.

It also makes Android USB tethering work on a Mac. Phones tether over RNDIS, which macOS has
no driver for; Pivot speaks RNDIS from userspace and gives macOS an ordinary network
interface. There is no kernel extension, no DriverKit and no change to System Integrity
Protection.

Tested on one Apple Silicon Mac with one phone, a Galaxy S23 Ultra.

## Build

Needs an Apple Silicon Mac, Rust 1.88 or later and the Xcode Command Line Tools.

```
cargo build --release
scripts/build_app.sh
```

Tests, which need no phone:

```
cargo test
scripts/test_app.sh
```

## Install

```
target/release/tether install --dry-run
target/release/tether install
```

`install` lists what it changes and asks for your password once, for the root helper. The menu
bar app goes to `~/Applications`. To remove everything, settings and logs included:

```
"$HOME/Library/Application Support/andeth/bin/tether" uninstall
```

## Use

Click the menu bar icon. Each connection has a belt: the shorter and greener, the lower its
delay. Click a connection to switch to it, or Automatic to let Pivot keep choosing.

| Command | Purpose |
|---|---|
| `tether status` | What it is doing now |
| `tether links` | Compare the connections |
| `tether switch <interface\|best\|auto>` | Use one connection, let Pivot choose, or let macOS choose |
| `tether route [automatic\|always\|never]` | When the Mac may use the phone |
| `tether connect`, `tether disconnect` | Bring the phone's link up or down |
| `tether diagnose` | Everything useful about a problem |

## More

How connections are scored, how root rights are confined, and the known limits are in
[docs/DESIGN.md](docs/DESIGN.md). The project was called andeth before; its crates, folders
and launchd jobs keep that name. No licence has been chosen yet.
