use crate::shortcuts::registry::Action;

/// Arguments the old login backends passed, accepted for one more release so an upgrade that is
/// started by one of them stays silent. The native login item passes none; see
/// [`note_launch_event`].
pub const LOGIN_LAUNCH_ARGUMENT: &str = "--hidden";
const LEGACY_LOGIN_LAUNCH_ARGUMENT: &str = "--launch-at-login";

/// `keyAELaunchedAsLogInItem`: the property of the launch Apple event when the system started us
/// because the user logged in.
pub(crate) const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
/// Whether the launch event's property says "started by logging in".
pub fn is_login_item_property(property: Option<u32>) -> bool {
    property == Some(LAUNCHED_AS_LOGIN_ITEM)
}

static LAUNCHED_BY_LOGIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Read how this process was launched. Call once, early in `setup`, while the system's launch
/// event is still the current one. After it, [`should_open_settings`] knows about a login launch
/// even though the native login item passes no arguments.
pub fn note_launch_event() {
    let property = crate::platform::current().autostart.launch_property();
    let by_login = is_login_item_property(property);
    LAUNCHED_BY_LOGIN.store(by_login, std::sync::atomic::Ordering::SeqCst);
    log::info!("launched by login item: {by_login}");
}

/// The action a command line asks for, if any: `--capture <mode>` (with `--silent` to go straight
/// to the clipboard) or `--open history|palette|clipboard`. This is how a desktop that won't let
/// apps set shortcuts can still start a capture from its own keyboard settings, and how scripts do.
/// `Some(Err)` is a command that was meant but not understood.
pub fn command(args: impl IntoIterator<Item = impl AsRef<str>>) -> Option<Result<Action, String>> {
    let args: Vec<String> = args.into_iter().skip(1).map(|a| a.as_ref().to_string()).collect();
    let value = |flag: &str| {
        let inline = format!("{flag}=");
        args.iter().enumerate().find_map(|(i, a)| {
            if a == flag {
                Some(args.get(i + 1).cloned().unwrap_or_default())
            } else {
                a.strip_prefix(&inline).map(str::to_string)
            }
        })
    };
    if let Some(mode) = value("--capture") {
        let silent = args.iter().any(|a| a == "--silent");
        return Some(
            crate::capture::lifecycle::CaptureMode::try_from(mode.as_str())
                .map(|m| Action::Capture { mode: m.as_str(), silent }),
        );
    }
    let view = value("--open")?;
    Some(match view.as_str() {
        "history" => Ok(Action::OpenHistory),
        "palette" => Ok(Action::OpenPalette),
        "clipboard" => Ok(Action::OpenClipboard),
        other => Err(format!("unknown view: {other}")),
    })
}

/// What a launch should put on screen. Setup replaces Settings until it is finished, and a
/// login launch shows nothing either way.
#[derive(Debug, PartialEq, Eq)]
pub enum LaunchSurface {
    Setup,
    Settings,
    Nothing,
}

pub fn launch_surface(opens_a_window: bool, onboarding_completed: bool) -> LaunchSurface {
    match (opens_a_window, onboarding_completed) {
        (false, _) => LaunchSurface::Nothing,
        (true, false) => LaunchSurface::Setup,
        (true, true) => LaunchSurface::Settings,
    }
}

/// Whether launch may register the login item by itself. Until setup is finished the user has
/// not been asked, so the setup window's switch is the only thing that registers it.
pub fn may_register_login_item(onboarding_completed: bool) -> bool {
    onboarding_completed
}

/// Whether startup should present the regular Settings window. A login launch is recognised by
/// the launch event (the native login item) or, for one more release, by the arguments the old
/// backends passed.
pub fn should_open_settings(args: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    if LAUNCHED_BY_LOGIN.load(std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();
    if command(&args).is_some() {
        return false;
    }
    !args.iter().any(|argument| {
        matches!(
            argument.as_str(),
            LOGIN_LAUNCH_ARGUMENT | LEGACY_LOGIN_LAUNCH_ARGUMENT
        )
    })
}

/// What the already-running copy does when another process is started and exits.
#[derive(Debug, PartialEq, Eq)]
pub enum SecondLaunch {
    /// A user launch (Finder, Dock, direct execution, a link): bring Settings forward.
    ShowSettings,
    /// A command to carry out (`--capture`, `--open`) without bringing any window forward.
    Run(Action),
    /// A login launch while we are already running: stay quiet.
    Ignore,
}

/// Decide how to react to a second launch from its arguments.
pub fn second_launch_action(args: impl IntoIterator<Item = impl AsRef<str>>) -> SecondLaunch {
    let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();
    if let Some(command) = command(&args) {
        return match command {
            Ok(action) => SecondLaunch::Run(action),
            Err(e) => {
                log::warn!("ignored a command from another launch: {e}");
                SecondLaunch::Ignore
            }
        };
    }
    if should_open_settings(&args) {
        SecondLaunch::ShowSettings
    } else {
        SecondLaunch::Ignore
    }
}

#[cfg(test)]
mod tests {
    use crate::shortcuts::registry::Action;
    use super::{
        command, is_login_item_property, launch_surface, may_register_login_item, second_launch_action,
        should_open_settings, LaunchSurface, SecondLaunch,
    };

    #[test]
    fn launch_registers_the_login_item_only_after_setup_is_finished() {
        assert!(!may_register_login_item(false));
        assert!(may_register_login_item(true));
    }

    #[test]
    fn a_second_user_launch_surfaces_settings_in_the_running_copy() {
        assert_eq!(
            second_launch_action(["glyphio"]),
            SecondLaunch::ShowSettings
        );
        // A Glyphio link carries its own handling, but the running copy still comes forward.
        assert_eq!(
            second_launch_action(["glyphio", "glyphio://join?code=x"]),
            SecondLaunch::ShowSettings
        );
    }

    #[test]
    fn a_second_login_launch_does_nothing() {
        assert_eq!(
            second_launch_action(["glyphio", "--hidden"]),
            SecondLaunch::Ignore
        );
        assert_eq!(
            second_launch_action(["glyphio", "--launch-at-login"]),
            SecondLaunch::Ignore
        );
    }

    #[test]
    fn a_capture_command_runs_without_opening_settings() {
        let snip = Action::Capture { mode: "snip", silent: false };
        assert_eq!(command(["glyphio", "--capture", "snip"]), Some(Ok(snip)));
        assert_eq!(second_launch_action(["glyphio", "--capture=snip"]), SecondLaunch::Run(snip));
        assert!(!should_open_settings(["glyphio", "--capture", "snip"]));
        assert_eq!(
            command(["glyphio", "--capture", "visible", "--silent"]),
            Some(Ok(Action::Capture { mode: "visible", silent: true }))
        );
        assert_eq!(command(["glyphio", "--open", "clipboard"]), Some(Ok(Action::OpenClipboard)));
        assert_eq!(command(["glyphio"]), None);
    }

    #[test]
    fn a_mistyped_command_does_nothing() {
        assert!(matches!(command(["glyphio", "--capture", "everything"]), Some(Err(_))));
        assert!(matches!(command(["glyphio", "--capture"]), Some(Err(_))));
        assert_eq!(second_launch_action(["glyphio", "--open", "door"]), SecondLaunch::Ignore);
    }

    #[test]
    fn a_login_launch_starts_without_the_settings_window() {
        assert!(!should_open_settings(["glyphio", "--hidden"]));
        // A legacy LaunchAgent can start the freshly upgraded app once before the migration
        // removes it, so keep that launch silent too.
        assert!(!should_open_settings(["glyphio", "--launch-at-login"]));
        assert!(should_open_settings(["glyphio"]));
    }

    #[test]
    fn the_launch_event_property_identifies_a_login_launch() {
        assert!(is_login_item_property(Some(u32::from_be_bytes(*b"lgit"))));
        assert!(!is_login_item_property(Some(u32::from_be_bytes(*b"abcd"))));
        assert!(!is_login_item_property(None));
    }

    #[test]
    fn setup_replaces_settings_until_finished_and_a_login_launch_shows_nothing() {
        assert_eq!(launch_surface(true, false), LaunchSurface::Setup);
        assert_eq!(launch_surface(true, true), LaunchSurface::Settings);
        assert_eq!(launch_surface(false, false), LaunchSurface::Nothing);
        assert_eq!(launch_surface(false, true), LaunchSurface::Nothing);
    }
}
