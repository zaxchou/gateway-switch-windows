#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(any(test, windows))]
mod apply;
#[cfg(windows)]
mod desktop;
#[cfg(any(test, windows))]
mod failover;
#[cfg(windows)]
mod registry;
#[cfg(any(test, windows))]
mod settings;
#[cfg(windows)]
mod startup;
#[cfg(any(test, windows))]
mod state;
#[cfg(any(test, windows))]
mod update;
#[cfg(windows)]
mod win;
#[cfg(not(windows))]
fn main() {
    eprintln!("Gateway Switch requires Windows 10/11 x64.");
}
#[cfg(windows)]
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--updated")
        && !args
            .get(1)
            .and_then(|p| p.parse().ok())
            .is_some_and(update::handoff)
    {
        return;
    }
    if args.first().is_some_and(|a| a == "--apply") {
        if let [_, guid, index, key] = args.as_slice() {
            if let (Ok(i), Some(plan)) = (index.parse(), state::Plan::parse(key)) {
                std::process::exit(apply::helper(guid, i, plan).map_or_else(|e| e as i32, |_| 0));
            }
        }
        std::process::exit(2);
    }
    desktop::run();
}
