//! Puts each agent process in a group that everything it starts stays in: a job object on
//! Windows, a process group on Linux. The API server asks the group who is calling, because the
//! parent chain breaks when an in-between process exits (Git Bash forks, see `agents-claude.md`).

use std::io;
use std::sync::Arc;

use pabrica_core::ProcessGroup;

/// Sets `cmd` up to be contained by [`contain`]. On Windows the process starts suspended, with
/// no console window; on Unix it leads a new process group.
pub fn prepare_contained(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}

/// Puts process `pid`, just spawned from a [`prepare_contained`] command, in its own group and
/// lets it run. A group that cannot be made is logged and skipped: the parent walk still applies.
/// An error means the process could not be started running, so the caller must kill it.
pub fn contain(pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
    imp::contain(pid)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
        PROCESS_TERMINATE, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    /// A job object. Closing the last handle kills every process still in it.
    #[derive(Debug)]
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}
    // SAFETY: as above; the handle is only read after creation.
    unsafe impl Sync for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: we own the handle.
            unsafe { CloseHandle(self.0) };
        }
    }

    struct Handle(HANDLE);

    impl Handle {
        fn process(access: u32, pid: u32) -> io::Result<Handle> {
            // SAFETY: plain call; the handle is closed on drop.
            let h = unsafe { OpenProcess(access, 0, pid) };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Handle(h))
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: we opened it.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        pub fn new() -> io::Result<Job> {
            // SAFETY: no name and default security; the handle is owned by the result.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Job(h);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `info` is the struct this class expects and lives across the call.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        fn assign(&self, pid: u32) -> io::Result<()> {
            let p = Handle::process(PROCESS_SET_QUOTA | PROCESS_TERMINATE, pid)?;
            // SAFETY: both handles are live.
            if unsafe { AssignProcessToJobObject(self.0, p.0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl ProcessGroup for Job {
        fn contains(&self, pid: u32) -> bool {
            let Ok(p) = Handle::process(PROCESS_QUERY_LIMITED_INFORMATION, pid) else {
                return false;
            };
            let mut inside = 0;
            // SAFETY: both handles are live and `inside` is a valid out-pointer.
            let ok = unsafe { IsProcessInJob(p.0, self.0, &mut inside) };
            ok != 0 && inside != 0
        }
    }

    /// Resumes every thread of a suspended process. A new process has just its main thread.
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: plain call; the handle is closed below.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snap = Handle(snap);
        let mut e = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = 0;
        // SAFETY: `snap` is a live snapshot and `e.dwSize` is set.
        let mut ok = unsafe { Thread32First(snap.0, &mut e) };
        while ok != 0 {
            if e.th32OwnerProcessID == pid {
                // SAFETY: plain call; the handle is closed by `Handle`.
                let t = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, e.th32ThreadID) };
                if !t.is_null() {
                    let t = Handle(t);
                    // SAFETY: `t` is a live thread handle.
                    if unsafe { ResumeThread(t.0) } != u32::MAX {
                        resumed += 1;
                    }
                }
            }
            // SAFETY: as above.
            ok = unsafe { Thread32Next(snap.0, &mut e) };
        }
        if resumed == 0 {
            return Err(io::Error::other(format!(
                "no thread of process {pid} resumed"
            )));
        }
        Ok(())
    }

    pub fn contain(pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
        // Assigned while suspended, so nothing it starts can escape the job.
        let job = Job::new().and_then(|j| j.assign(pid).map(|()| j));
        if let Err(e) = &job {
            tracing::warn!(error = %e, pid, "could not put the agent process in a job object");
        }
        resume(pid)?;
        Ok(job.ok().map(|j| Arc::new(j) as Arc<dyn ProcessGroup>))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;

    /// The process group an agent leads. Linux keeps a group's id from reuse while it has members.
    #[derive(Debug)]
    pub struct Pgid(pub u32);

    impl ProcessGroup for Pgid {
        fn contains(&self, pid: u32) -> bool {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|s| super::pgrp_of_stat(&s))
                == Some(self.0)
        }
    }

    pub fn contain(pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
        Ok(Some(Arc::new(Pgid(pid))))
    }
}

/// macOS and the rest: no group check, only the parent walk (a documented gap).
#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::*;

    pub fn contain(_pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
        Ok(None)
    }
}

/// The process group id from a `/proc/<pid>/stat` line. The name may hold spaces and `)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pgrp_of_stat(line: &str) -> Option<u32> {
    // After the name: state, ppid, pgrp.
    line.get(line.rfind(')')? + 1..)?
        .split_whitespace()
        .nth(2)?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_process_group_from_proc_stat() {
        let line = "1234 (a b) c) S 77 900 1234 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654";
        assert_eq!(pgrp_of_stat(line), Some(900));
        assert_eq!(pgrp_of_stat("garbage"), None);
    }

    /// Starts `cmd` contained, as the launcher does.
    fn spawn(mut cmd: std::process::Command) -> (std::process::Child, Arc<dyn ProcessGroup>) {
        prepare_contained(&mut cmd);
        let child = cmd.spawn().unwrap();
        let group = contain(child.id()).unwrap().expect("a group on this OS");
        (child, group)
    }

    #[cfg(windows)]
    #[test]
    fn a_contained_process_runs_in_its_job_and_dies_with_it() {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
        let (mut child, job) = spawn(cmd);
        assert!(job.contains(child.id()));
        assert!(!job.contains(std::process::id()));
        // The job resumed it: it is running, not stuck suspended.
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        let started = std::time::Instant::now();
        child.wait().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_contained_process_leads_its_own_group() {
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("5");
        let (mut child, group) = spawn(cmd);
        assert!(group.contains(child.id()));
        assert!(!group.contains(std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
