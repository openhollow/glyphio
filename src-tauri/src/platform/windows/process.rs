//! The real [`ProcessControl`] (Windows).

use std::collections::HashMap;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::core::{Owned, PWSTR};
use windows::Win32::Foundation::{HANDLE, STILL_ACTIVE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;

pub struct Os;

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Owned<HANDLE>> {
    // SAFETY: a fresh handle, owned by the result.
    unsafe { OpenProcess(access, false, pid).ok().map(|h| Owned::new(h)) }
}

/// Closed with this process, and closing it ends everything in it: however Glyphio goes away,
/// a crash included, no engine is left typing for nobody.
fn engine_job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<isize>> = OnceLock::new();
    let raw = *JOB.get_or_init(|| {
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `limits` matches the information class and its size. The handle is kept for
        // the life of the process on purpose.
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .ok()?;
            Some(job.0 as isize)
        }
    });
    raw.map(|h| HANDLE(h as *mut _))
}

impl crate::platform::ProcessControl for Os {
    fn exe_path(&self, pid: u32) -> Option<PathBuf> {
        if pid == 0 {
            return None;
        }
        let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        // SAFETY: the handle is open; the buffer and its length go together.
        unsafe {
            // A handle someone still holds keeps an ended process findable.
            let mut code = 0;
            GetExitCodeProcess(*process, &mut code).ok()?;
            if code != STILL_ACTIVE.0 as u32 {
                return None;
            }
            let mut buf = vec![0u16; 32_768];
            let mut len = buf.len() as u32;
            QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
            Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize])))
        }
    }

    fn kill_tree(&self, pid: u32) {
        // The daemon first: it would start a new worker in place of one that died.
        let children = children(pid);
        terminate(pid);
        for child in children {
            self.kill_tree(child);
        }
    }

    fn adopt(&self, pid: u32) {
        let done = engine_job().and_then(|job| {
            let process = open(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE)?;
            // SAFETY: both handles are open.
            unsafe { AssignProcessToJobObject(job, *process) }.ok()
        });
        if done.is_none() {
            log::warn!("the engine could not be tied to this process; it may outlive a crash");
        }
    }

    fn daemon_lock_free(&self, runtime: &Path) -> bool {
        daemon_lock_free(runtime)
    }

    fn bundled_engine_exe(&self) -> Option<PathBuf> {
        // The installer puts sidecars beside the app, named without the target triple. Not
        // canonicalised: that would add the `\\?\` prefix, which `exe_path` never has.
        Some(std::env::current_exe().ok()?.parent()?.join("glyphio-engine.exe"))
    }
}

fn terminate(pid: u32) {
    if let Some(process) = open(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) {
        // SAFETY: a pid the caller verified belongs to our engine. The wait lets its files and
        // lock go before anyone looks at them.
        unsafe {
            let _ = TerminateProcess(*process, 1);
            WaitForSingleObject(*process, 1000);
        }
    }
}

/// The process that started this one, past the `cmd.exe` Chromium starts native apps through.
pub fn browser_above() -> Option<u32> {
    let parents = parents();
    let mut pid = *parents.get(&std::process::id())?;
    for _ in 0..3 {
        use crate::platform::ProcessControl;
        let shell = Os.exe_path(pid)?.file_name().is_some_and(|n| n.eq_ignore_ascii_case("cmd.exe"));
        if !shell {
            return Some(pid);
        }
        pid = *parents.get(&pid)?;
    }
    None
}

/// Every process and the one that started it.
fn parents() -> HashMap<u32, u32> {
    let mut parents: HashMap<u32, u32> = HashMap::new();
    // SAFETY: the snapshot is closed on drop; `entry` says its own size.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return parents;
        };
        let snapshot = Owned::new(snapshot);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*snapshot, &mut entry).is_ok();
        while more {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(*snapshot, &mut entry).is_ok();
        }
    }
    parents
}

/// Direct children of `pid`. A parent's pid may have been reused since, so only processes
/// that started after it count.
fn children(pid: u32) -> Vec<u32> {
    let Some(parent_started) = started(pid) else {
        return Vec::new();
    };
    parents()
        .into_iter()
        .filter(|(child, parent)| *parent == pid && *child != pid)
        .map(|(child, _)| child)
        .filter(|child| started(*child).is_some_and(|at| at >= parent_started))
        .collect()
}

/// When `pid` started, in the system's own ticks.
fn started(pid: u32) -> Option<u64> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut t = [windows::Win32::Foundation::FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut t;
    // SAFETY: four plain out-params.
    unsafe { GetProcessTimes(*process, created, exited, kernel, user) }.ok()?;
    Some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Whether the engine daemon's lock (`espanso-daemon.lock`, a `LockFileEx` lock) can be taken,
/// i.e. no daemon holds it. The probe releases it immediately.
fn daemon_lock_free(runtime: &Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime.join("espanso-daemon.lock"))
    else {
        return true;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(_)) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ProcessControl;
    use std::process::{Child, Command};

    /// A shell whose child waits for half a minute.
    fn family() -> (Child, u32) {
        let mut shell = Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >NUL"]).spawn().unwrap();
        for _ in 0..250 {
            if let Some(child) = children(shell.id()).into_iter().find(|c| is(*c, "ping")) {
                return (shell, child);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = shell.kill();
        let _ = shell.wait();
        panic!("the shell started nothing");
    }

    fn is(pid: u32, name: &str) -> bool {
        Os.exe_path(pid).and_then(|p| p.file_stem().map(|s| s.eq_ignore_ascii_case(name))).unwrap_or(false)
    }

    #[test]
    fn exe_path_of_this_process_is_this_executable() {
        let me = std::env::current_exe().unwrap();
        assert_eq!(Os.exe_path(std::process::id()).unwrap().file_name(), me.file_name());
        assert_eq!(Os.exe_path(0), None);
    }

    #[test]
    fn exe_path_of_an_ended_process_is_none() {
        let mut child = Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // `child` still holds a handle, so the pid itself stays valid.
        assert_eq!(Os.exe_path(pid), None);
    }

    #[test]
    fn kill_tree_takes_the_children_down_too() {
        let (mut shell, child) = family();
        Os.kill_tree(shell.id());
        shell.wait().unwrap();
        assert!(!is(child, "ping"), "the child outlived kill_tree");
    }

    #[test]
    fn an_adopted_process_is_in_the_job_with_what_it_starts() {
        let mut shell = Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >NUL"]).spawn().unwrap();
        Os.adopt(shell.id());
        let mut inside = windows::core::BOOL(0);
        let process = open(shell.id(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        unsafe { IsProcessInJob(*process, engine_job(), &mut inside) }.unwrap();
        assert!(inside.as_bool());
        Os.kill_tree(shell.id());
        shell.wait().unwrap();
    }

    #[test]
    fn lock_probe_sees_a_held_lock_and_a_free_one() {
        let dir = tempfile::tempdir().unwrap();
        assert!(daemon_lock_free(dir.path()));
        let held = std::fs::File::create(dir.path().join("espanso-daemon.lock")).unwrap();
        held.lock().unwrap();
        assert!(!daemon_lock_free(dir.path()));
        drop(held);
        assert!(daemon_lock_free(dir.path()));
    }
}
