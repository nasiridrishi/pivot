# Pivot

A macOS menu bar app that compares your internet connections (Ethernet, Wi-Fi, a USB-tethered
Android phone) and switches to the steadiest one, by hand or by itself. It also leaves a
connection that answers quickly but carries next to nothing, such as one whose data allowance ran
out.

It also makes Android USB tethering work on a Mac, without a kernel extension.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/panel-dark.webp">
  <img src="docs/images/panel-light.webp" width="618" alt="The Pivot panel, rating Ethernet, Wi-Fi and a phone, beside a card with the details of the Wi-Fi connection">
</picture>

## Build

Needs an Apple Silicon Mac with macOS 14 or later, Rust 1.88 or later and the Xcode Command Line
Tools 26 or later. Tested only on macOS 27, with a Galaxy S23 Ultra.

```bash
git clone https://github.com/nasiridrishi/pivot.git
cd pivot
cargo build --release
scripts/build_app.sh
```

## Install

```bash
target/release/pivot install
```

It asks for your password once. Add `--dry-run` to see what it would change first.

To remove everything, settings and logs included:

```bash
"$HOME/Library/Application Support/andeth/bin/pivot" uninstall
```

## Windows

There is a version for Windows 11 with the same panel in the tray:
[docs/WINDOWS.md](docs/WINDOWS.md).

## Test

```bash
cargo test
scripts/test_app.sh
```

How it works is in [docs/DESIGN.md](docs/DESIGN.md). No licence has been chosen yet.
