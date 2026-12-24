//! The terminal of the Windows program.
//!
//! The optimized Windows program is built for the GUI subsystem
//! (`windows_subsystem = "windows"` in `main.rs`), so starting it from
//! Explorer or a shortcut opens no console window. Such a program "will run
//! detached from any existing console" (the Rust reference, "The
//! `windows_subsystem` attribute"), so when it is started from a terminal its
//! output would go nowhere: Microsoft's page on `AttachConsole` says the
//! standard handles of a program linked with /SUBSYSTEM:WINDOWS "will likely
//! be invalid on startup until AttachConsole is called. The exception to this
//! is if the application is launched with handle inheritance by its parent
//! process."
//!
//! So before the first line is printed, [`attach_parent_if_no_stdout`] looks
//! at standard output: when it is a handle (a pipe from an MCP client, a file
//! a script redirects to, a captured smoke run) nothing changes; when there is
//! none, the program attaches to the console of the program that started it
//! (`AttachConsole(ATTACH_PARENT_PROCESS)`), and Rust's standard output, which
//! asks Windows for the handle on every write, then reaches that terminal.
//! Started from Explorer there is no parent console: the attempt fails
//! quietly and the output goes nowhere, as before.
//!
//! The debug build keeps the console subsystem, so this finds standard output
//! there and does nothing. On other systems a program always has its
//! terminal, and nothing here runs. The full story: docs/decisions.md,
//! package REL-b1a.
//!
//! The other half lives where programs are started: a console program the
//! window starts is given no console window of its own
//! (`CREATE_NO_WINDOW`), since a GUI program has no console to share with it.

/// What [`attach_parent_if_no_stdout`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attach {
    /// Standard output already goes somewhere (a pipe, a file, a console):
    /// left alone.
    AlreadyHasStdout,
    /// Attached to the console of the program that started this one.
    Attached,
    /// The program that started this one has no console (Explorer, a
    /// shortcut): nothing to attach to.
    NoParentConsole,
    /// This program already has a console.
    AlreadyAttached,
    /// Windows refused for another reason, with its error code.
    Failed(u32),
    /// Not Windows: a program has its terminal from the start.
    NotNeeded,
}

/// Attach to the console of the program that started this one when there
/// is no standard output (see the module comment); returns what it found.
/// It never fails loudly: without a console the output simply goes nowhere.
#[must_use]
pub fn attach_parent_if_no_stdout() -> Attach {
    imp::attach_parent_if_no_stdout()
}

/// The outcome of this run's one attach, once made.
static ONCE: std::sync::OnceLock<Attach> = std::sync::OnceLock::new();

/// [`attach_parent_if_no_stdout`] once per run: `main` calls it before its
/// first printed line, and the panic hook of
/// [`attach_before_panic_message`] before the panic's message. A window
/// that prints nothing never attaches, so it stays apart from the terminal
/// that started it (closing that terminal does not end the window).
pub fn attach_once() -> Attach {
    *ONCE.get_or_init(attach_parent_if_no_stdout)
}

/// What [`attach_once`] found; `None` while no attach was made.
#[must_use]
pub fn attached() -> Option<Attach> {
    ONCE.get().copied()
}

/// Put a panic hook around the current one that attaches ([`attach_once`])
/// and then hands the panic on, so the message the standard hook prints on
/// standard error reaches the terminal of an optimized Windows program, in
/// every run: those with the crash hook (it hands the panic to the
/// standard hook after its report) and those without (smoke and perf
/// runs). `main` calls it right after installing the crash hook, which so
/// stays the first thing `main` does. Attaching never panics.
pub fn attach_before_panic_message() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let _ = attach_once();
        previous(p);
    }));
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::Attach;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };

    pub(super) fn attach_parent_if_no_stdout() -> Attach {
        if has_stdout() {
            return Attach::AlreadyHasStdout;
        }
        classify(attach_parent())
    }

    /// Whether this process has a standard output handle now. "If an
    /// application does not have associated standard handles ... and has
    /// not redirected them, the return value is NULL" (Microsoft's page on
    /// `GetStdHandle`); INVALID_HANDLE_VALUE is its failure.
    pub(super) fn has_stdout() -> bool {
        // SAFETY: reads one of this process's standard handles by its
        // number; no pointer is passed and nothing is written.
        let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        !handle.is_null() && handle != INVALID_HANDLE_VALUE
    }

    /// `AttachConsole(ATTACH_PARENT_PROCESS)`: `Err` holds the error code.
    pub(super) fn attach_parent() -> Result<(), u32> {
        // SAFETY: takes a process id by value (the parent's, by the
        // documented constant); no pointer is passed.
        if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
            return Ok(());
        }
        // SAFETY: reads this thread's last error code; no pointer.
        Err(unsafe { GetLastError() })
    }

    /// The outcome of an attach by its error code: "If the calling process
    /// is already attached to a console, the error code returned is
    /// ERROR_ACCESS_DENIED", and "If the specified process does not have a
    /// console, the error code returned is ERROR_INVALID_HANDLE"
    /// (Microsoft's page on `AttachConsole`).
    pub(super) fn classify(result: Result<(), u32>) -> Attach {
        match result {
            Ok(()) => Attach::Attached,
            Err(ERROR_INVALID_HANDLE) => Attach::NoParentConsole,
            Err(ERROR_ACCESS_DENIED) => Attach::AlreadyAttached,
            Err(code) => Attach::Failed(code),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Attach;

    pub(super) fn attach_parent_if_no_stdout() -> Attach {
        Attach::NotNeeded
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// The test process has standard output (a console or cargo's pipe), so
    /// it is left alone. Asking Windows to attach anyway gives one of the
    /// documented outcomes (already attached; no console in the parent; or
    /// attached, where the test runs without a console of its own and cargo
    /// has one), never another error and never a crash, and the standard
    /// output stays as it was.
    #[test]
    fn attach_never_crashes_and_reports_a_known_outcome() {
        let outcome = attach_parent_if_no_stdout();
        if cfg!(windows) {
            assert_eq!(outcome, Attach::AlreadyHasStdout);
        } else {
            assert_eq!(outcome, Attach::NotNeeded);
        }
        #[cfg(windows)]
        {
            let forced = imp::classify(imp::attach_parent());
            assert!(
                matches!(
                    forced,
                    Attach::AlreadyAttached | Attach::NoParentConsole | Attach::Attached
                ),
                "AttachConsole gave an outcome its page does not name: {forced:?}"
            );
            assert!(imp::has_stdout(), "the attempt lost the standard output");
            assert_eq!(attach_parent_if_no_stdout(), Attach::AlreadyHasStdout);
        }
    }

    /// The two documented error codes have their own outcomes; any other is
    /// kept with its number.
    #[cfg(windows)]
    #[test]
    fn attach_errors_are_told_apart_by_their_codes() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE};
        assert_eq!(imp::classify(Ok(())), Attach::Attached);
        assert_eq!(
            imp::classify(Err(ERROR_INVALID_HANDLE)),
            Attach::NoParentConsole
        );
        assert_eq!(
            imp::classify(Err(ERROR_ACCESS_DENIED)),
            Attach::AlreadyAttached
        );
        assert_eq!(imp::classify(Err(87)), Attach::Failed(87));
    }
}
