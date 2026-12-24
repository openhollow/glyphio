//! Running script in a browser's front tab through Apple Events: Safari's `do JavaScript` and
//! the Chromium family's `execute javascript`.
//!
//! This is how scrolling capture gets at the page itself (where it is scrolled to, which
//! elements are pinned to the viewport) without a browser extension. Each browser keeps it
//! behind a switch the user turns on once (Safari: Develop › Allow JavaScript from Apple
//! Events; Chrome: View › Developer › Allow JavaScript from Apple Events), and macOS asks once
//! whether Glyphio may control that browser. Until both are yes, [`attach`] says `None` and
//! the capture works from pixels, as before.
//!
//! The script travels as an `osascript` argument rather than spliced into AppleScript source,
//! so nothing in it needs quoting.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::anyhow;

use crate::platform::PageScript;

/// How each browser family takes a script for its front tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    Safari,
    Chromium,
}

/// Which dialect `app_name` (the localized application name) speaks, if any.
fn dialect(app_name: &str) -> Option<Dialect> {
    const CHROMIUM: &[&str] = &[
        "Google Chrome",
        "Google Chrome Beta",
        "Google Chrome Dev",
        "Google Chrome Canary",
        "Chromium",
        "Microsoft Edge",
        "Brave Browser",
        "Vivaldi",
        "Arc",
    ];
    if app_name == "Safari" || app_name == "Safari Technology Preview" {
        Some(Dialect::Safari)
    } else if CHROMIUM.contains(&app_name) {
        Some(Dialect::Chromium)
    } else {
        None
    }
}

/// The first call waits for the user to answer macOS's "control this browser?" prompt, if it
/// shows one; after that a call is a few milliseconds.
const FIRST_CALL: Duration = Duration::from_secs(15);
const CALL: Duration = Duration::from_secs(5);

struct AppleEventsScript {
    app: String,
    dialect: Dialect,
}

/// A page script for `app_name`'s front tab, if the browser is one that takes script and it
/// answers a trivial one. The reason it doesn't is logged: it is the setting to tell the user
/// about.
pub(crate) fn attach(_pid: i32, app_name: &str) -> Option<Box<dyn PageScript>> {
    let dialect = dialect(app_name)?;
    let mut script = AppleEventsScript { app: app_name.to_string(), dialect };
    match script.call("'glyphio'", FIRST_CALL) {
        Ok(answer) if answer == "glyphio" => Some(Box::new(script)),
        Ok(answer) => {
            log::info!("page script: {app_name} answered {answer:?} to the probe; using pixels only");
            None
        }
        Err(e) => {
            log::info!("page script unavailable in {app_name} ({e:#}); using pixels only");
            None
        }
    }
}

impl AppleEventsScript {
    fn source(&self) -> String {
        let tell = match self.dialect {
            Dialect::Safari => "do JavaScript (item 1 of argv) in current tab of front window",
            Dialect::Chromium => "execute active tab of front window javascript (item 1 of argv)",
        };
        format!(
            "on run argv\ntell application \"{}\" to {tell}\nend run",
            self.app.replace('"', "")
        )
    }

    fn call(&mut self, js: &str, timeout: Duration) -> anyhow::Result<String> {
        let mut child = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(self.source())
            .arg("--")
            .arg(js)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("could not run osascript: {e}"))?;
        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("{} did not answer within {timeout:?}", self.app);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut out = String::new();
        let mut err = String::new();
        if let Some(mut o) = child.stdout.take() {
            o.read_to_string(&mut out)?;
        }
        if let Some(mut e) = child.stderr.take() {
            e.read_to_string(&mut err)?;
        }
        if !status.success() {
            anyhow::bail!("{}", err.trim());
        }
        Ok(out.trim_end_matches('\n').to_string())
    }
}

impl PageScript for AppleEventsScript {
    fn run(&mut self, js: &str) -> anyhow::Result<String> {
        self.call(js, CALL)
    }
}

#[cfg(test)]
mod tests {
    use super::{dialect, AppleEventsScript, Dialect};

    #[test]
    fn browsers_are_told_apart_by_name_and_others_get_nothing() {
        assert_eq!(dialect("Safari"), Some(Dialect::Safari));
        assert_eq!(dialect("Google Chrome"), Some(Dialect::Chromium));
        assert_eq!(dialect("Brave Browser"), Some(Dialect::Chromium));
        assert_eq!(dialect("Firefox"), None);
        assert_eq!(dialect("Slack"), None);
    }

    #[test]
    fn the_script_is_an_argument_not_part_of_the_applescript() {
        let s = AppleEventsScript { app: "Google Chrome".into(), dialect: Dialect::Chromium };
        assert_eq!(
            s.source(),
            "on run argv\ntell application \"Google Chrome\" to execute active tab of front window \
             javascript (item 1 of argv)\nend run"
        );
    }
}
