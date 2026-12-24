//! Telling a page from its browser in what a window calls itself. Shared by the platforms
//! that read window titles.

/// Is this the address of a web page, as opposed to a file the window happens to be about?
pub fn is_web_address(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

/// Split a window title into the page and, where the browser appends one, the profile.
///
/// Chromium writes `"<page> - <browser> - <profile>"`, dropping the profile while only one is
/// in use; Firefox uses an em dash and no profile; Safari titles are the page alone. The
/// browser's own segment is matched loosely because the two names need not agree: the system calls
/// it "Firefox", its windows say "Mozilla Firefox". Anything that doesn't name the app is
/// returned untouched — a non-browser window has no page part to find, and inventing one
/// would put a truncated title on the banner.
pub fn split_window_title<'a>(title: &'a str, app_name: &str) -> (&'a str, Option<&'a str>) {
    const SEPARATORS: [&str; 3] = [" - ", " — ", " – "];
    let title = title.trim();
    if app_name.is_empty() {
        return (title, None);
    }
    for sep in SEPARATORS {
        // The last segment that names the browser wins: a page whose own title mentions the
        // browser is the page's business, and the suffix comes after it.
        let app_segment = title.rmatch_indices(sep).find(|(at, _)| {
            let start = at + sep.len();
            let end = title[start..].find(sep).map_or(title.len(), |i| start + i);
            title[start..end].contains(app_name)
        });
        let Some((at, _)) = app_segment else { continue };
        let page = title[..at].trim();
        let after_app = at + sep.len();
        let rest = title[after_app..].find(sep).map_or("", |i| title[after_app + i..].trim());
        let profile = rest.strip_prefix(sep.trim()).map(str::trim).filter(|p| !p.is_empty());
        if page.is_empty() && profile.is_none() {
            continue; // the title is just the app name — nothing gained by splitting it
        }
        return (page, profile);
    }
    (title, None)
}

#[cfg(test)]
mod tests {
    use super::split_window_title;

    /// Real window titles, as read off this desk: Chrome with two profiles signed in, Chrome
    /// with one, Safari (page title alone), and Firefox's em dash.
    #[test]
    fn a_window_title_gives_up_its_page_and_profile() {
        assert_eq!(
            split_window_title("New Tab - Google Chrome - Asad (GaTech)", "Google Chrome"),
            ("New Tab", Some("Asad (GaTech)")),
        );
        assert_eq!(
            split_window_title("OMSCS Resources - Google Chrome", "Google Chrome"),
            ("OMSCS Resources", None),
        );
        assert_eq!(
            split_window_title("SVG Design Creation", "Safari"),
            ("SVG Design Creation", None),
        );
        assert_eq!(
            split_window_title("Bugzilla — Mozilla Firefox", "Firefox"),
            ("Bugzilla", None),
        );
    }

    #[test]
    fn a_title_that_isnt_a_browsers_survives_intact() {
        // No app name in it: a document window, and a page that merely mentions the browser.
        assert_eq!(split_window_title("notes.md — Edited", "Zed"), ("notes.md — Edited", None));
        assert_eq!(
            split_window_title("How to quit Google Chrome - Google Chrome", "Google Chrome"),
            ("How to quit Google Chrome", None),
        );
        // The window title IS the app name (an empty new window) — nothing to split off.
        assert_eq!(split_window_title("Google Chrome", "Google Chrome"), ("Google Chrome", None));
        assert_eq!(split_window_title("Slack | general", ""), ("Slack | general", None));
    }
}
