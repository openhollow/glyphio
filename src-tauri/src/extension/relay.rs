//! What the browser starts when the extension connects: this same executable, which passes
//! messages between the browser (standard input and output) and the running app (a local socket)
//! and does nothing else. No window, menu bar item, log or store is opened.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use super::wire::{self, FromBrowser, Introduction, ToBrowser};
use super::{CHROMIUM_ID, FIREFOX_ID};
use crate::platform::local_socket::{self, Ends};

/// How long a cold start may take before the extension is told the app did not answer.
const START: Duration = Duration::from_secs(12);

/// Whether a browser started this process for the extension: Chromium passes the extension's
/// origin, Firefox the manifest's path and the extension's id.
pub fn started_by_browser(args: impl IntoIterator<Item = String>) -> bool {
    let origin = format!("chrome-extension://{CHROMIUM_ID}/");
    args.into_iter().skip(1).any(|a| a == origin || a == FIREFOX_ID)
}

/// Relay until either side closes. Returns the process's exit code.
pub fn run() -> i32 {
    match relay() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("glyphio: {e:#}"); // browsers keep this in their own log
            1
        }
    }
}

fn relay() -> anyhow::Result<()> {
    let Some(first) = wire::read_frame(&mut io::stdin())? else {
        return Ok(());
    };
    let start = matches!(serde_json::from_slice(&first), Ok(FromBrowser::Hello { start: true, .. }));
    let socket = crate::paths::AppPaths::resolve()?.extension_socket();
    let Some((mut from_app, mut to_app)) = reach(&socket, start)? else {
        io::stdout().write_all(&wire::frame(&ToBrowser::Absent))?;
        io::stdout().flush()?;
        return Ok(());
    };
    to_app.write_all(&wire::frame(&Introduction { browser: local_socket::parent_pid() }))?;
    wire::write_frame(&mut to_app, &first)?;
    std::thread::spawn(move || {
        let _ = pass(&mut io::stdin(), &mut to_app);
        // The browser closed the connection, or the app did: nothing is left to relay.
        std::process::exit(0);
    });
    pass(&mut from_app, &mut io::stdout())?;
    Ok(())
}

/// Copy bytes as they arrive, without waiting for a buffer to fill.
fn pass(from: &mut dyn Read, to: &mut dyn Write) -> io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                to.write_all(&buf[..n])?;
                to.flush()?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// The running app's socket, starting the app first when `start` says to.
fn reach(socket: &Path, start: bool) -> anyhow::Result<Option<Ends>> {
    if let Ok(ends) = local_socket::connect(socket) {
        return Ok(Some(ends));
    }
    if !start {
        return Ok(None);
    }
    let install = &crate::platform::current().install;
    let program = install.program().ok_or_else(|| anyhow::anyhow!("this copy of Glyphio can't be started again"))?;
    install.start_in_background(&crate::install::bundle_of(&program).unwrap_or(program))?;
    let deadline = Instant::now() + START;
    loop {
        match local_socket::connect(socket) {
            Ok(ends) => return Ok(Some(ends)),
            Err(e) if Instant::now() > deadline => return Err(e.context("Glyphio did not start in time")),
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_our_own_extension_starts_the_relay() {
        let ours = format!("chrome-extension://{CHROMIUM_ID}/");
        assert!(started_by_browser(args(&["glyphio", &ours])));
        assert!(started_by_browser(args(&["glyphio", "/x/io.glyphio.app.json", FIREFOX_ID])));
        assert!(!started_by_browser(args(&["glyphio", "chrome-extension://someoneelse/"])));
        assert!(!started_by_browser(args(&["glyphio", "--hidden"])));
        assert!(!started_by_browser(args(&["glyphio"])));
    }

    #[test]
    fn an_app_that_is_not_running_is_reported_not_started() {
        let dir = tempfile::tempdir().unwrap();
        assert!(reach(&dir.path().join("none.sock"), false).unwrap().is_none());
    }
}
