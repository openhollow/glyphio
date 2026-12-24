//! Who is running this, and whether their session is on screen.

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The current user's security identifier, as text ("S-1-5-21-…").
pub fn sid() -> anyhow::Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: the token is closed on every path; the buffer is aligned for TOKEN_USER and as
    // large as the call asked for; the string is freed after it is copied.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut size = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
        let read = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), size, &mut size);
        let _ = CloseHandle(token);
        read?;
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(sid?)
    }
}

/// Locked, or switched away from: the desktop taking input is then one we may not open. An
/// administrator prompt looks the same, and resting for its length does no harm.
pub fn session_locked() -> bool {
    // SAFETY: the desktop is closed again when it opened.
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) {
            Ok(desktop) => {
                let _ = CloseDesktop(desktop);
                false
            }
            Err(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_user_has_an_identifier() {
        let sid = super::sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }
}
