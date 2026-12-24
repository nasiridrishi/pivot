//! Pivot for Windows: compares the connections and makes Windows use the better one.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    pivot_windows::app::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("This program is for Windows.");
    std::process::ExitCode::FAILURE
}
