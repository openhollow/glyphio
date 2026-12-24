//! The desktop entry that gives the app a name and an icon where the desktop asks about it: the
//! shortcuts dialog, the screenshot permission. The `.deb` installs one. An AppImage is just a
//! file, so it writes its own, hidden from the menus.

use std::path::{Path, PathBuf};

use super::autostart::{launchable, quote_exec_argument};

/// Make sure an entry called `id` exists. A portable copy leaves nothing in the user's profile
/// and goes without.
pub fn ensure(id: &str) {
    if crate::paths::location().portable {
        return;
    }
    let file = format!("{id}.desktop");
    let Some(home) = dirs::data_dir().map(|d| d.join("applications")) else { return };
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = if system.is_empty() { "/usr/local/share:/usr/share".to_string() } else { system };
    if system.split(':').any(|d| Path::new(d).join("applications").join(&file).is_file()) {
        return;
    }
    let program = super::appimage().or_else(|| std::env::current_exe().ok());
    let Some(text) = program.filter(|p| launchable(p)).and_then(|p| hidden_entry(&p)) else { return };
    if let Err(e) = write(&home.join(file), &text) {
        log::info!("no desktop entry: {e}");
    }
}

fn write(path: &PathBuf, text: &str) -> std::io::Result<()> {
    // One the user or a launcher tool made is theirs; ours follows the app when it is moved.
    match std::fs::read_to_string(path) {
        Ok(now) if now == text || !now.contains(MARK) => return Ok(()),
        _ => {}
    }
    std::fs::create_dir_all(path.parent().expect("a file in a folder"))?;
    std::fs::write(path, text)
}

const MARK: &str = "X-Glyphio-Own=true";

fn hidden_entry(program: &Path) -> Option<String> {
    let exec = quote_exec_argument(program.to_str()?)?;
    Some(format!(
        "[Desktop Entry]\nType=Application\nName=Glyphio\nExec={exec}\nIcon=glyphio\nNoDisplay=true\n{MARK}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_entry_follows_the_app_and_anyone_elses_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("applications/Glyphio.desktop");
        let (old, new) = (hidden_entry(Path::new("/a/G.AppImage")).unwrap(), hidden_entry(Path::new("/b/G.AppImage")).unwrap());
        write(&path, &old).unwrap();
        write(&path, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
        std::fs::write(&path, "[Desktop Entry]\nName=Mine\n").unwrap();
        write(&path, &new).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("Mine"));
    }
}
