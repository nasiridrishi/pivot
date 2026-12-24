//! Pivot for Windows: compares the connections and makes Windows use the better one.

#![cfg_attr(not(windows), allow(dead_code))]

mod order;

#[cfg(windows)]
mod adapters;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod ping;
#[cfg(windows)]
mod store;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    app::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("This program is for Windows.");
    std::process::ExitCode::FAILURE
}
