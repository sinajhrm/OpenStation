//! One process tree per child program: a program OpenStation starts (an
//! extension's Python, later a stdio MCP server or a source-mode run) is
//! put into a Windows job object of its own, so that ending it ends every
//! process it started, and OpenStation ending for any reason ends them all.
//!
//! On Windows a [`ProcJob`] is a kill-on-close job ("Causes all processes
//! associated with the job to terminate when the last handle to the job is
//! closed", `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, Microsoft's
//! `JOBOBJECT_BASIC_LIMIT_INFORMATION` page), and "all child processes are
//! associated with the immediate job" by default (its
//! `AssignProcessToJobObject` page). The job never sets
//! `JOB_OBJECT_LIMIT_BREAKAWAY_OK`, so a child cannot leave it. One job per
//! child: ending one extension ends its tree and nobody else's. A new job
//! is empty, so this also works when OpenStation itself runs inside a job
//! (a terminal, a CI runner): jobs nest since Windows 8.
//!
//! Other systems have no job objects: [`ProcJob::attach`] gives an empty
//! guard and the caller ends its child itself (an extension's host also
//! ends when its standard input closes).
//!
//! This, `osclip` and `osconsole` hold the application's `unsafe` code:
//! Win32 calls, each with the reason it is sound beside it. The full story:
//! docs/decisions.md, package M8-4a2-1.

use std::process::Child;

/// A child process's tree, ended together (see the module comment).
#[derive(Debug)]
pub struct ProcJob {
    /// The job's handle (Windows); nothing elsewhere.
    #[cfg(windows)]
    handle: imp::Handle,
}

impl ProcJob {
    /// A new kill-on-close job with `child` in it (call it right after
    /// `spawn`: what the child starts afterwards is in the job too).
    ///
    /// # Errors
    /// The system refused to make the job or to put the child in it.
    pub fn attach(child: &Child) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self {
                handle: imp::attach(child)?,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Ok(Self {})
        }
    }

    /// End the child and every process it started. Elsewhere than on
    /// Windows this does nothing: the caller kills its `Child`.
    ///
    /// # Errors
    /// The system refused.
    pub fn terminate(&self) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            imp::terminate(&self.handle)
        }
        #[cfg(not(windows))]
        {
            Ok(())
        }
    }

    /// Whether `child` is in this job (Windows; `false` elsewhere).
    #[must_use]
    pub fn holds(&self, child: &Child) -> bool {
        #[cfg(windows)]
        {
            imp::holds(&self.handle, child)
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            false
        }
    }

    /// Whether this OpenStation process is itself inside a job (Windows;
    /// `false` elsewhere): for a later check of whether a child may leave
    /// OpenStation's own job.
    #[must_use]
    pub fn current_in_job() -> bool {
        #[cfg(windows)]
        {
            imp::current_in_job()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// A job handle, closed when dropped (which ends the job's processes).
    #[derive(Debug)]
    pub(super) struct Handle(isize);

    impl Handle {
        fn raw(&self) -> HANDLE {
            self.0 as HANDLE
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateJobObjectW, is owned by this
            // value alone and is closed exactly once, here.
            unsafe {
                CloseHandle(self.raw());
            }
        }
    }

    /// The exit code a terminated tree's processes get (an OpenStation
    /// choice; 1 reads as "ended with an error").
    const KILLED: u32 = 1;

    pub(super) fn attach(child: &Child) -> std::io::Result<Handle> {
        // SAFETY: both arguments may be null (default security, no name);
        // the result is checked before use.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = Handle(raw as isize);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .map_err(|_| std::io::Error::other("the job limits do not fit"))?;
        // SAFETY: `info` is a valid JOBOBJECT_EXTENDED_LIMIT_INFORMATION that
        // lives across the call, and `size` is its size, as the extended limit
        // class asks.
        let ok = unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                size,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the child's handle is open while `child` lives (borrowed
        // here) and std opened it with full access, which includes the
        // PROCESS_SET_QUOTA and PROCESS_TERMINATE rights the call needs.
        let ok = unsafe { AssignProcessToJobObject(job.raw(), child.as_raw_handle() as HANDLE) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(super) fn terminate(job: &Handle) -> std::io::Result<()> {
        // SAFETY: the job handle is open while `job` lives.
        let ok = unsafe { TerminateJobObject(job.raw(), KILLED) };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn holds(job: &Handle, child: &Child) -> bool {
        let mut result = 0;
        // SAFETY: both handles are open while borrowed here; `result` is a
        // valid place for the answer.
        let ok =
            unsafe { IsProcessInJob(child.as_raw_handle() as HANDLE, job.raw(), &raw mut result) };
        ok != 0 && result != 0
    }

    pub(super) fn current_in_job() -> bool {
        let mut result = 0;
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no
        // closing; a null job asks about any job; `result` is a valid place.
        let ok =
            unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &raw mut result) };
        ok != 0 && result != 0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_is_made_for_any_child_on_every_system() {
        // A program every system has that ends at once.
        let mut cmd = if cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "exit 0"]);
            c
        } else {
            std::process::Command::new("true")
        };
        let mut child = cmd.spawn().unwrap();
        let job = ProcJob::attach(&child);
        let _ = child.wait();
        // On Windows the child may have ended before it was put in the job
        // (then the system refuses); elsewhere the guard is always empty.
        if cfg!(not(windows)) {
            let job = job.unwrap();
            assert!(!job.holds(&child));
            job.terminate().unwrap();
            assert!(!ProcJob::current_in_job());
        }
    }
}
