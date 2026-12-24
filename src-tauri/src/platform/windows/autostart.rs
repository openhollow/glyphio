//! The login item on Windows: a value under the user's own `Run` key, which Task Manager's
//! Startup page lists and can switch off. No scheduled task, no service, no administrator.

use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;

use super::{narrow, wide};
use crate::autostart::{LoginItem, Status};

/// What the entry passes, so this process can tell a login launch from the user opening it.
pub const AT_LOGIN_ARGUMENT: &str = "--at-login";

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager records that the user switched an entry off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub struct RunValue {
    name: String,
    program: Option<PathBuf>,
}

impl RunValue {
    pub fn for_this_copy() -> Self {
        Self { name: "Glyphio".into(), program: std::env::current_exe().ok() }
    }

    fn wanted(&self) -> Option<String> {
        Some(format!("\"{}\" {AT_LOGIN_ARGUMENT}", self.program.as_ref()?.display()))
    }

    fn switched_off(&self) -> bool {
        // The first byte is even for on, odd for off.
        read(APPROVED, &self.name, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|b| b & 1 == 1))
    }
}

/// The raw bytes of a value under HKCU.
fn read(key: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let (key, name) = (PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
    let mut size = 0u32;
    // SAFETY: the first call only asks for the size the second one is given.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key, name, kind, None, None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let got = RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            kind,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        );
        buf.truncate(size as usize);
        (got == ERROR_SUCCESS).then_some(buf)
    }
}

fn read_text(key: &str, name: &str) -> Option<String> {
    let bytes = read(key, name, RRF_RT_REG_SZ)?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    Some(narrow(&units))
}

/// Set a text value under HKCU, making its key when needed. An empty name is the key's default.
pub fn set_text(key: &str, name: &str, text: &str) -> Result<(), String> {
    let (key, name, value) = (wide(key), wide(name), wide(text));
    // SAFETY: NUL-terminated strings, and the value's size in bytes with its terminator.
    let done = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
    };
    if done == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(done.to_hresult().message())
    }
}

pub fn delete(key: &str, name: &str) -> Result<(), String> {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: NUL-terminated strings that outlive the call.
    let done = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
    match done {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        e => Err(e.to_hresult().message()),
    }
}

impl LoginItem for RunValue {
    fn status(&self) -> Status {
        let Some(wanted) = self.wanted() else {
            return Status::NotFound;
        };
        match read_text(RUN, &self.name) {
            // An entry for a copy that has since moved is as good as none.
            Some(text) if text == wanted => {
                if self.switched_off() {
                    Status::RequiresApproval
                } else {
                    Status::Enabled
                }
            }
            _ => Status::NotRegistered,
        }
    }

    fn register(&mut self) -> Result<(), String> {
        let text = self.wanted().ok_or("this copy of Glyphio can't be started from where it is")?;
        set_text(RUN, &self.name, &text)
    }

    fn unregister(&mut self) -> Result<(), String> {
        delete(RUN, &self.name)?;
        // Or an entry made again later would start out switched off.
        delete(APPROVED, &self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Under a name of its own, so a real login item is never touched.
    fn item(program: &str) -> RunValue {
        RunValue { name: "Glyphio autostart test".into(), program: Some(program.into()) }
    }

    #[test]
    fn an_entry_is_made_recognised_and_removed() {
        let mut here = item(r"C:\Some Folder\glyphio.exe");
        here.unregister().unwrap();
        assert_eq!(here.status(), Status::NotRegistered);
        here.register().unwrap();
        assert_eq!(here.status(), Status::Enabled);
        assert_eq!(
            read_text(RUN, &here.name).as_deref(),
            Some("\"C:\\Some Folder\\glyphio.exe\" --at-login")
        );
        // Another copy sees that it is not the one registered.
        assert_eq!(item(r"D:\glyphio.exe").status(), Status::NotRegistered);
        here.unregister().unwrap();
        assert_eq!(here.status(), Status::NotRegistered);
        here.unregister().unwrap(); // already gone is fine
    }
}
