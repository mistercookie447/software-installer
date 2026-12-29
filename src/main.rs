#![cfg_attr(not(test), windows_subsystem = "windows")]
//! A window with checkboxes that installs what you tick.
//!
//! Normal start: shows the window.
//! `--worker <window> <id>...`: the helper the window starts as admin, no window of its own.

mod list;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod net;
#[cfg(windows)]
mod sys;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(install::WORKER_FLAG) {
        if let Some(window) = args.get(1).and_then(|s| s.parse::<isize>().ok()) {
            install::worker(window as _, &args[2..]);
        }
        return;
    }
    let (groups, info) = load_list();
    ui::show(groups, info);
}

#[cfg(windows)]
fn load_list() -> (Vec<list::Group>, &'static str) {
    // The changing number gets past the Cloudflare cache
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut json = Vec::new();
    net::download(&format!("{}?t={now}", list::LIST_URL), &mut json, 4_000, |_| {})
        .and_then(|_| list::parse(std::str::from_utf8(&json).ok()?))
        .map(|groups| (groups, "List: current version from herrhebeler.de"))
        .unwrap_or_else(|| (list::built_in(), "List: website not reachable, using the built-in copy"))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This program is for Windows, {} is not.", std::env::consts::OS);
    let _ = (list::LIST_URL, list::built_in().len(), list::DIRECTS[0].url, list::DIRECTS[0].args);
}
