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

/// Puts process `pid`, just spawned from a [`prepare_contained`] command, in its own group. On
/// Windows it stays suspended until [`resume`], so it can be registered first (review 3,
/// finding 9). An error means no group could be made: kill the process, since an agent without
/// one is held only by the parent walk (finding 8).
pub fn contain(pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
    imp::contain(pid)
}

/// Lets a [`contain`]ed process run. On an error the caller must kill it.
pub fn resume(pid: u32) -> io::Result<()> {
    imp::resume(pid)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::mem::offset_of;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, OpenThread, PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread,
        THREAD_SUSPEND_RESUME,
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

    impl Job {
        /// The ids of every process in the job, read from the job itself.
        fn pids(&self) -> Vec<u32> {
            let head =
                offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();
            let mut room = 64;
            loop {
                // `usize` words, so the list is aligned like the struct.
                let mut buf = vec![0usize; head + room];
                // SAFETY: `buf` is writable for the length given and outlives the call.
                let ok = unsafe {
                    QueryInformationJobObject(
                        self.0,
                        JobObjectBasicProcessIdList,
                        buf.as_mut_ptr().cast(),
                        (buf.len() * size_of::<usize>()) as u32,
                        std::ptr::null_mut(),
                    )
                };
                // SAFETY: `buf` starts with the struct's two counts.
                let list = unsafe { &*buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
                let (all, listed) = (
                    list.NumberOfAssignedProcesses as usize,
                    (list.NumberOfProcessIdsInList as usize).min(room),
                );
                if ok == 0 && (all <= room || room >= 1 << 16) {
                    return Vec::new();
                }
                if all > room && room < 1 << 16 {
                    room = all + 16;
                    continue;
                }
                return buf[head..head + listed].iter().map(|p| *p as u32).collect();
            }
        }
    }

    impl ProcessGroup for Job {
        /// Asks the job, so the client process never has to be opened (review 3, finding 3).
        fn contains(&self, pid: u32) -> bool {
            self.pids().contains(&pid)
        }
    }

    /// Resumes every thread of a suspended process. A new process has just its main thread.
    pub fn resume(pid: u32) -> io::Result<()> {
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
        let job = Job::new()?;
        job.assign(pid)?;
        Ok(Some(Arc::new(job)))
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

    /// Unix processes are not started suspended.
    pub fn resume(_pid: u32) -> io::Result<()> {
        Ok(())
    }
}

/// macOS and the rest: no group check, only the parent walk (a documented gap).
#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::*;

    pub fn contain(_pid: u32) -> io::Result<Option<Arc<dyn ProcessGroup>>> {
        Ok(None)
    }

    pub fn resume(_pid: u32) -> io::Result<()> {
        Ok(())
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
        resume(child.id()).unwrap();
        (child, group)
    }
    #[cfg(windows)]
    #[test]
    fn a_contained_process_waits_for_resume_and_a_missing_job_fails() {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "exit 0"]);
        prepare_contained(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let job = contain(child.id()).unwrap().expect("a job");
        // Still suspended: there is time to register it before it can start anything.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none());
        assert!(job.contains(child.id()));
        resume(child.id()).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(0));
        // No process, no job: the launcher refuses to start the agent.
        assert!(contain(u32::MAX - 2).is_err());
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
