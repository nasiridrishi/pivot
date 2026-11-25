# andeth

Lets a Mac use the USB tethering of a Samsung Galaxy S23 Ultra. The phone tethers over RNDIS,
which macOS has no driver for. andeth speaks RNDIS from userspace and gives macOS an ordinary
Ethernet interface, named `feth0` if that name is free. macOS runs DHCP on it.

There is no kernel extension, no DriverKit and no change to System Integrity Protection.

## Install

Needs an Apple Silicon Mac, a Rust toolchain (1.88 or later) and Xcode Command Line Tools.

```
cargo build --release
target/release/tether install --dry-run
target/release/tether install
```

`install` shows what it changes and asks for your password once, for the root part. After that
the phone connects by itself whenever USB tethering is on. `tether` is copied to
`~/Library/Application Support/andeth/bin/`.

## Uninstall

```
"$HOME/Library/Application Support/andeth/bin/tether" uninstall
```

This removes everything `install` created, including logs.

## Use

| Command | Purpose |
|---|---|
| `tether status` | What it is doing now |
| `tether connect`, `tether disconnect` | Bring the link up; take it down until the next `connect` or login |
| `tether diagnose [--json]` | Everything useful about a problem. Contains MAC and IP addresses |
| `tether list`, `probe`, `sniff` | Look at the phone without connecting; `probe` and `sniff` need it unclaimed |

Without an installed service, `tether connect` runs in the foreground and needs the helper
started by hand.

## How the privileges are split

- **`tetherd`** runs as you. It opens the phone, runs the RNDIS session and moves frames. It has
  no special rights.
- **`tether-helper`** runs as root and does only what needs root: create and destroy its own
  feth pair, open BPF on the hidden half, start DHCP through `/usr/sbin/ipconfig`, and move
  frames between BPF and a socket.

`tetherd` talks to the helper over `/var/run/andeth/helper.sock`, which only your account may
open and whose peer the helper checks. Requests are 16 fixed bytes: hello, create, link state,
status, destroy. They carry no strings. The only caller-supplied values are a MAC address and an
MTU, both checked. The helper picks interface names itself and passes `tetherd` one end of a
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
- The phone's link dies after a second RNDIS HALT, so andeth never sends HALT. A link that stops
  answering needs the cable replugged.
- If both helper processes are killed at once, the pair stays until the helper starts again,
  `tether-helper cleanup` runs, or the Mac restarts.
- Not tested: reboot, logout, sleep and wake, a failed install undoing itself, and the phone
  sending a media-disconnect message.
- macOS sometimes drops the first DHCP request on a new interface. The helper checks and asks
  again, which costs a second or two.
- Logs are not rotated.
- No licence has been chosen.

Copies, allocations and the measured speed are in `docs/HOT_PATH.md`. Where each protocol
constant was verified is in `docs/SOURCES.md`; `scripts/verify_sources.py` checks them.
