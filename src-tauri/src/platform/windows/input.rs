//! The wheel and the paste keystroke, through `SendInput`.

use anyhow::anyhow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use super::screen;

/// One wheel click, in the unit the wheel reports.
const CLICK: i32 = 120;
/// What browsers scroll per line of the user's "lines per click" setting (3 lines, 100 px).
const PIXELS_PER_LINE: f64 = 100.0 / 3.0;

fn send(inputs: &[INPUT]) -> anyhow::Result<()> {
    // SAFETY: a slice of fully initialised INPUTs and their size.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        // Input to a window running as administrator is dropped by the system.
        Err(anyhow!("Windows blocked the input; is that app running as administrator?"))
    }
}

/// Wheel clicks for `delta` pixels (negative: down the page): whole ones, since many apps
/// ignore less, never none, and otherwise rounded down so a capture never skips content.
fn clicks(delta: i32, lines: u32, scale: f64) -> i32 {
    // `u32::MAX` is "one screen at a time", where a click already is as far as is safe.
    if delta == 0 || lines == 0 {
        return 0;
    }
    if lines == u32::MAX {
        return delta.signum();
    }
    let per_click = f64::from(lines) * PIXELS_PER_LINE * scale;
    let n = (f64::from(delta.unsigned_abs()) / per_click).floor().max(1.0);
    delta.signum() * n as i32
}

fn lines_per_click() -> u32 {
    let mut lines = 3u32;
    // SAFETY: the setting is a UINT.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    lines
}

pub fn post_scroll(delta: i32) -> anyhow::Result<()> {
    let scale = screen::display_under_cursor().map_or(1.0, |d| d.scale);
    let lines = lines_per_click();
    if lines == 0 {
        return Err(anyhow!("the mouse wheel is set to scroll no lines in Windows Settings"));
    }
    let click = clicks(delta, lines, scale).signum();
    // One event per click, as a hand would: some apps read only the direction of each.
    let events: Vec<INPUT> = (0..clicks(delta, lines, scale).abs())
        .map(|_| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: (click * CLICK) as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    ..Default::default()
                },
            },
        })
        .collect();
    if events.is_empty() {
        return Ok(());
    }
    send(&events)
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    }
}

/// Ctrl+V. Modifiers still held from the shortcut that got us here are let go first, or the app
/// would see Ctrl+Alt+V.
pub fn send_paste() -> anyhow::Result<()> {
    let mut keys: Vec<INPUT> = [VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN]
        .into_iter()
        // SAFETY: reads the state of one key.
        .filter(|vk| unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0)
        .map(|vk| key(vk, true))
        .collect();
    keys.extend([key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)]);
    send(&keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_is_whole_clicks_and_never_further_than_asked() {
        assert_eq!(clicks(-600, 3, 1.0), -6);
        assert_eq!(clicks(-690, 3, 1.0), -6);
        assert_eq!(clicks(600, 3, 1.5), 4);
        assert_eq!(clicks(-600, 6, 1.0), -3);
    }

    #[test]
    fn a_small_scroll_is_one_click_and_none_is_none() {
        assert_eq!(clicks(-40, 3, 2.0), -1);
        assert_eq!(clicks(0, 3, 1.0), 0);
        assert_eq!(clicks(-600, u32::MAX, 1.0), -1);
    }
}
