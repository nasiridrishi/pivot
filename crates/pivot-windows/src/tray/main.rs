//! The tray app: an icon beside the clock, and the panel it opens.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod canvas;
#[cfg(windows)]
mod client;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod preferences;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    // There is no console to tell of a failure.
    if let Err(error) = window::run() {
        window::complain(&format!("Pivot cannot open: {error}"));
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This program is for Windows.");
}
