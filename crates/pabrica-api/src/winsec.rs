//! Windows pipe security (review finding 13): the pipe admits only this user, and the client
//! talks only to a server run by this user.

use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// A process token's user, as the raw `TOKEN_USER` buffer.
struct User(Vec<u64>);

impl User {
    fn of_process(process: HANDLE) -> io::Result<User> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is a valid handle; `token` is closed below.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        // SAFETY: the buffer is 512 bytes, enough for TOKEN_USER and any SID, and u64-aligned.
        let ok = unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), 512, &mut len)
        };
        let err = io::Error::last_os_error();
        // SAFETY: we opened `token` above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        buf.truncate(len.div_ceil(8) as usize);
        Ok(User(buf))
    }

    fn sid(&self) -> *mut core::ffi::c_void {
        // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn current() -> io::Result<User> {
        // SAFETY: the pseudo-handle needs no closing.
        User::of_process(unsafe { GetCurrentProcess() })
    }
}

/// `D:P(A;;GA;;;<my SID>)`: a protected DACL that gives only this user access.
pub(crate) fn only_me_sddl() -> io::Result<String> {
    let me = User::current()?;
    let mut out: *mut u16 = std::ptr::null_mut();
    // SAFETY: `me.sid()` is a valid SID; `out` is freed with LocalFree below.
    if unsafe { ConvertSidToStringSidW(me.sid(), &mut out) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `out` is a NUL-terminated wide string from the call above.
    let sid = unsafe {
        let len = (0..).take_while(|&i| *out.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(out, len))
    };
    // SAFETY: allocated by ConvertSidToStringSidW.
    unsafe { LocalFree(out.cast()) };
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

/// True when process `pid` runs as this user.
pub(crate) fn runs_as_me(pid: u32) -> io::Result<bool> {
    // SAFETY: plain call; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let theirs = User::of_process(process);
    // SAFETY: we opened `process` above.
    unsafe { CloseHandle(process) };
    let (theirs, mine) = (theirs?, User::current()?);
    // SAFETY: both are valid SIDs inside live buffers.
    Ok(unsafe { EqualSid(theirs.sid(), mine.sid()) } != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn my_own_process_runs_as_me_and_the_dacl_names_my_sid() {
        assert!(runs_as_me(std::process::id()).unwrap());
        let sddl = only_me_sddl().unwrap();
        assert!(sddl.starts_with("D:P(A;;GA;;;S-1-"), "{sddl}");
    }
}
