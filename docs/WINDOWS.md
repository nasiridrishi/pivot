# Pivot for Windows

A command-line program so far: no tray app, no service and no installer. It measures and
chooses exactly as the Mac's `tetherd` does, with the same code, `crates/pivot-links`; see
[Comparing connections](DESIGN.md#comparing-connections).

| Command | What it does | Administrator |
|---|---|---|
| `pivot links` | Measures every connection for 20 seconds and compares them | No |
| `pivot run` | Keeps measuring and switches by itself until Ctrl+C | Yes |
| `pivot run --dry-run` | Says what it would switch to | No |
| `pivot switch Wi-Fi` | Puts one connection first until Windows restarts | Yes |
| `pivot switch auto` | Leaves the choice to Windows again | Yes |

## How it works

- **Measuring.** Each echo request names the address of the connection it is to leave through.
  Windows then looks its route up among that connection's routes only. This is the strong host
  model, the default since Windows Vista.
- **Switching.** Windows sends traffic through the default route whose metric and whose
  interface's metric add up to the least. Pivot raises the metrics of the other connections
  and leaves the chosen one's alone, for IPv4 and IPv6. Lowering the chosen one's could put it
  ahead of a VPN's route.
- **Putting it back.** The old metrics are written to the registry before the first change,
  under `HKLM\SOFTWARE\Pivot`, where only administrators can write. `run` restores them when
  it stops, and when it starts, in case it was killed. Windows forgets the change when it
  restarts, and the key goes with it.
- **Which connections.** Physical Ethernet, Wi-Fi and mobile adapters that are up and have an
  IPv4 gateway, and the adapter that Hyper-V puts in place of a real one it shares. Other
  virtual adapters, such as a VPN's, are left out.

Windows has its own driver for RNDIS phones, so nothing is needed for a tethered phone: it
should appear as one more Ethernet connection. This has not been tried.

If only one connection has IPv6, IPv6 traffic stays on it whichever is chosen.

## Build

On a Mac, with [llvm-mingw](https://github.com/mstorsjo/llvm-mingw)'s `bin` folder on the
`PATH`:

```bash
rustup target add x86_64-pc-windows-gnullvm
cargo build --release -p pivot-windows --target x86_64-pc-windows-gnullvm
```

The program is `target/x86_64-pc-windows-gnullvm/release/pivot-windows.exe`; rename it to
`pivot.exe`. For an ARM PC, use `aarch64` in place of `x86_64`.

Tested only in a Windows 11 virtual machine with two network adapters.
