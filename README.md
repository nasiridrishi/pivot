# Pivot

Compares the internet connections a Mac has, recommends the steadiest, and switches to it when
asked. It also lets a Mac use the USB tethering of a Samsung Galaxy S23 Ultra. The phone tethers
over RNDIS, which macOS has no driver for. Pivot speaks RNDIS from userspace and gives macOS an
ordinary Ethernet interface, named `feth0` if that name is free. macOS runs DHCP on it.

The project was called andeth before. Its crates, folders, launchd jobs and socket paths keep
that name.

There is no kernel extension, no DriverKit and no change to System Integrity Protection.

## Install

Needs an Apple Silicon Mac, a Rust toolchain (1.88 or later) and Xcode Command Line Tools.

```
cargo build --release
scripts/build_app.sh
target/release/tether install --dry-run
target/release/tether install
```

`install` shows what it changes and asks for your password once, for the root part. After that
the phone connects by itself whenever USB tethering is on. `tether` is copied to
`~/Library/Application Support/andeth/bin/`, with a link in `~/.local/bin` if that exists. The
menu bar app goes to `~/Applications`.

## Uninstall

```
"$HOME/Library/Application Support/andeth/bin/tether" uninstall
```

This removes everything `install` created, including logs, and your settings.

## Use

| Command | Purpose |
|---|---|
| `tether status` | What it is doing now |
| `tether connect`, `tether disconnect` | Bring the link up; take it down until the next `connect` or login |
| `tether route [automatic\|always\|never]` | Choose when the Mac uses the phone for internet |
| `tether links` | Compare the connections the Mac could use |
| `tether switch <interface\|auto>` | Make one connection carry the Mac's traffic, or let macOS choose |
| `tether diagnose [--json]` | Everything useful about a problem. Contains MAC and IP addresses |
| `tether list`, `probe`, `sniff` | Look at the phone without connecting; `probe` and `sniff` need it unclaimed |

Without an installed service, `tether connect` runs in the foreground and needs the helper
started by hand.

## When the Mac uses the phone

| Choice | Effect |
|---|---|
| `automatic` | Only when nothing macOS ranks higher, such as Ethernet or Wi-Fi, is up |
| `always` | Whenever the phone is connected, ahead of Ethernet and Wi-Fi |
| `never` | Only for what asks for the phone's interface, such as `curl --interface feth0` |

The choice is kept across restarts and can be changed while connected. It sets the rank
of the phone's interface through `scutil --rank`. The rank belongs to a process the helper starts
and ends: macOS drops it with that process, and normal routing returns. With `always`, the Mac stays on the phone even if the phone
itself loses its connection. A VPN can still come first.

## Comparing connections

`tetherd` measures every built-in connection and the phone, each through its own interface, so
nothing is switched to compare them. Every two seconds it sends one echo request per link to
the far end of the Tailscale tunnel that routes a subnet or carries traffic. Without Tailscale
it uses a public resolver, and `important_host` in the settings file names another IPv4 address.
This costs about 3 MB a day on each link.

A link's cost is the delay that only one reply in twenty exceeds, plus the mean change between
replies, plus 25 ms for each percent lost, over two minutes. An average would hide a link that
keeps spiking. Another link is recommended when it has been better by 30 ms and by 15% for a
minute, or at once when the link in use has stopped answering. After a switch nothing is
recommended for five minutes unless the link in use is dead. These numbers are Pivot's own
choices.

`tether switch best`, or Automatic in the menu bar app, makes `tetherd` switch to what it
would recommend without being asked; the phone is left out while it is set to `never`.
Choosing a connection by hand ends that. `tether switch <interface>` and the menu bar app put
the chosen interface first: the phone through `always` above, Ethernet or Wi-Fi through a rank the helper holds on
`en` plus a unit number, which ends with the helper's connection like the phone's rank.
Speed is not measured.

## Menu bar app

`Pivot.app` lists the connections, each with a belt whose length is in proportion to its
delay, and marks the one in use. A click on a connection switches to it, and Automatic lets
`tetherd` choose. Its settings cover the phone's link and routing choice, opening at login,
speed in the menu bar and notifications. It talks
only to `tetherd`, has no rights of its own, and is not needed for tethering.

## How the privileges are split

- **`tetherd`** runs as you. It opens the phone, runs the RNDIS session and moves frames. It has
  no special rights.
- **`tether-helper`** runs as root and does only what needs root: create and destroy its own
  feth pair, open BPF on the hidden half, start DHCP through `/usr/sbin/ipconfig`, rank the
  link through `/usr/sbin/scutil`, and move frames between BPF and a socket.

`tetherd` talks to the helper over `/var/run/andeth/helper.sock`, which only your account may
open and whose peer the helper checks. Requests are 16 fixed bytes: hello, create, link state,
route, prefer, status, destroy. They carry no strings. The only caller-supplied values are a MAC
address, an MTU, one of three routing choices and the unit number of an `en` interface that
exists, all checked. The helper picks interface names itself and passes `tetherd` one end of a
socket that carries frames. It never passes a BPF descriptor, because a holder could rebind that
to another interface.

The helper removes its interfaces when `tetherd` disconnects or dies, and when it is stopped. A
second helper process covers the first being killed. It deletes only interfaces whose address
matches its own record, or that are the mutual peer of one that does.

## Known limits

- Apple Silicon only. Intel Macs are not supported.
- Tested on one Mac (macOS 27.2.1) with one phone. Never run on macOS 14, the oldest version
  intended.
- IPv4 only: the phone gave no IPv6 address.
- The phone's link dies after a second RNDIS HALT, so Pivot never sends HALT. A link that stops
  answering needs the cable replugged.
- If both helper processes are killed at once, the pair stays until the helper starts again,
  `tether-helper cleanup` runs, or the Mac restarts.
- Putting Ethernet or Wi-Fi first is not tested: it needs the helper reinstalled.
- Not tested: reboot, logout, sleep and wake, a failed install undoing itself, and the phone
  sending a media-disconnect message.
- macOS sometimes drops the first DHCP request on a new interface. The helper checks and asks
  again, which costs a second or two.
- Logs are not rotated.
- No licence has been chosen.

Tests: `cargo test` and `scripts/test_app.sh`. Neither needs a phone.

Copies, allocations and the measured speed are in `docs/HOT_PATH.md`. Where each protocol
constant was verified is in `docs/SOURCES.md`; `scripts/verify_sources.py` checks them.
