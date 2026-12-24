# Pivot for Windows

A service that measures and switches, and a tray app with the same panel as the Mac's. The
choosing is the Mac's own code, `crates/pivot-links`; see
[Comparing connections](DESIGN.md#comparing-connections).

## Install

Put `pivot.exe` and `PivotTray.exe` in one folder, and run this there in a terminal that was
started as administrator:

```powershell
.\pivot.exe install
```

The programs go to `C:\Program Files\Pivot`, and the icon appears beside the clock, at first
behind the arrow there. It measures from the start, and switches by itself once the wand is on.
The programs are not signed, so Windows may warn of them.

To remove it, use the installed apps in Windows' Settings, or run
`& "C:\Program Files\Pivot\pivot.exe" uninstall` as administrator.

## Commands

| Command | What it does | Administrator |
|---|---|---|
| `pivot status` | Says what the service measures and does | No |
| `pivot switch best` | Turns the wand on | No |
| `pivot switch Wi-Fi` | Puts one connection first, and turns the wand off | No |
| `pivot switch auto` | Leaves the choice to Windows again | No |
| `pivot links` | Measures for 20 seconds without the service | No |
| `pivot run` | Switches by itself without the service, until Ctrl+C | Yes |

While the wand is on, Pivot also leaves a connection that is
[too slow](DESIGN.md#slow-connections). The menu of the gear turns that off.

Without the service `pivot switch` needs an administrator, and lasts until Windows restarts.

## How it works

- **Measuring.** Each echo request names the address of the connection it is to leave through.
  Windows then looks its route up among that connection's routes only. This is the strong host
  model, the default since Windows Vista.
- **Switching.** Windows sends traffic through the default route whose metric and whose
  interface's metric add up to the least. Pivot raises the metrics of the other connections
  and leaves the chosen one's alone, for IPv4 and IPv6. Lowering the chosen one's could put it
  ahead of a VPN's route.
- **Putting it back.** The old metrics are written to the registry before the first change,
  under `HKLM\SOFTWARE\Pivot`, where only administrators can write. They are restored when the
  service stops, and when it starts, in case it was killed. Windows forgets the change when it
  restarts, and the key goes with it.
- **Adapters that come and go.** Each round checks that the chosen connection still comes
  first, since an adapter that was unplugged comes back with its own metric. While the chosen
  one is gone, the choice is left to Windows.
- **Service and tray app.** The service runs as the system's account without its privileges.
  The tray app has no rights of its own and talks to the service over a named pipe, one line of
  JSON each way. Anyone who is signed in at the computer or over Remote Desktop can switch;
  nobody can from another computer.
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

In `target/x86_64-pc-windows-gnullvm/release`, rename `pivot-windows.exe` to `pivot.exe` and
`pivot-tray.exe` to `PivotTray.exe`. For an ARM PC, use `aarch64` in place of `x86_64`.

Tested in a Windows 11 virtual machine with two network adapters, and on a PC that shares its
Ethernet and Wi-Fi through Hyper-V. Not tried: Windows 10, and a tethered phone.
