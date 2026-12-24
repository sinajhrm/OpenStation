//! Opening the sign-in page in the user's own browser.
//!
//! RFC 8252 §5: "native apps MUST use an external user-agent to perform
//! OAuth authorization requests", and §8.12: "native apps MUST NOT use
//! embedded user-agents". So the page opens in the browser the user already
//! uses, where they are signed in and where the address bar shows whose page
//! it is.
//!
//! Only an `https://` address, or an `http://` one on this computer (the
//! mock sign-in server of the tests and the verification scenes), is ever
//! opened: no other text can reach the system's "open" through here.

/// Opens an address in a browser. The window passes the system browser;
/// tests and verification scenes pass a stand-in.
pub trait Opener: Send + Sync {
    /// Open `url`.
    ///
    /// # Errors
    /// The browser could not be started; the text says why, in a few words.
    fn open(&self, url: &str) -> Result<(), String>;
}

/// The user's default browser.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemBrowser;

/// The characters an address to open may hold: printable ASCII without
/// space and without those RFC 3986 never allows in an address (`"`, `<`,
/// `>`, `\`, `^`, `` ` ``, `{`, `|`, `}`).
fn allowed_char(c: char) -> bool {
    c.is_ascii_graphic() && !"\"<>\\^`{|}".contains(c)
}

/// Whether `url` may be opened: `https://` with a host, or `http://` to
/// `127.0.0.1`, `localhost` or `[::1]` (with or without a port). An address
/// with user information (`@` before the host) is refused, so that
/// `http://127.0.0.1@elsewhere/` cannot pass as local.
///
/// # Errors
/// A sentence that says why the address is not opened.
pub fn check_url(url: &str) -> Result<(), String> {
    let refused = || {
        Err(
            "only an https:// address, or an http:// address on this computer, is opened"
                .to_owned(),
        )
    };
    if url.is_empty() || !url.chars().all(allowed_char) {
        return refused();
    }
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return refused();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return refused();
    }
    if secure {
        return Ok(());
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        match v6.split_once(']') {
            Some((h, port)) if port.is_empty() || is_port(port) => format!("[{h}]"),
            _ => return refused(),
        }
    } else {
        match authority.split_once(':') {
            Some((h, port)) if is_port(port) => h.to_owned(),
            Some(_) => return refused(),
            None => authority.to_owned(),
        }
    };
    if ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|local| host.eq_ignore_ascii_case(local))
    {
        Ok(())
    } else {
        refused()
    }
}

/// `:` followed by 1 to 5 digits.
fn is_port(text: &str) -> bool {
    let digits = text.strip_prefix(':').unwrap_or(text);
    !digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit())
}

impl Opener for SystemBrowser {
    /// Open `url` in the default browser, after [`check_url`]. The browser
    /// is started to reach the sign-in server, so the network guard is
    /// asked first (a sign-in: refused while the assistant is off).
    fn open(&self, url: &str) -> Result<(), String> {
        check_url(url)?;
        netguard::check(
            netguard::Purpose::SignIn,
            netguard::Reach::Spawn {
                program: "browser".to_owned(),
            },
        )
        .map_err(|d| d.to_string())?;
        open_os(url)
    }
}

// ASSUMPTION: ShellExecuteW with the verb "open" opens an https:// address in
// the default browser. Microsoft's page speaks of a "file or object" and does
// not mention addresses (the brief's fact 20). Checked by hand only: tests
// never open a real browser. Logged for docs/decisions.md (M8 stage 3, sign-in
// flows).
#[cfg(windows)]
#[allow(unsafe_code)]
fn open_os(url: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let verb = wide("open");
    let file = wide(url);
    // A thread of its own, so the caller's thread (the window's, a task's)
    // keeps whatever COM state it has.
    let spawned = std::thread::Builder::new()
        .name("open-browser".to_owned())
        .spawn(move || {
            // SAFETY: a null reserved pointer and documented flags; the call
            // only sets up COM for this new thread. Microsoft's page for
            // ShellExecute asks for exactly these flags before the call.
            let init = unsafe {
                CoInitializeEx(
                    std::ptr::null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                )
            };
            // SAFETY: `verb` and `file` are zero-terminated UTF-16 strings that
            // live until the call returns; null window, parameters and folder
            // mean "none".
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            // S_OK and S_FALSE both need the matching CoUninitialize; a failed
            // CoInitializeEx (a negative HRESULT) must not get one.
            if init >= 0 {
                // SAFETY: pairs the successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
            // "If the function succeeds, it returns a value greater than 32."
            result as isize
        });
    // A thread the system refuses is an error to show, not a panic: the
    // sign-in then shows the address to open by hand.
    let worker =
        spawned.map_err(|e| format!("Windows could not open the browser (no thread: {e})"))?;
    match worker.join() {
        Ok(code) if code > 32 => Ok(()),
        Ok(code) => Err(format!("Windows could not open the browser (code {code})")),
        Err(_) => Err("Windows could not open the browser".to_owned()),
    }
}

#[cfg(not(windows))]
fn open_os(url: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // The address is one argument, never a shell line.
    let mut child = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program} could not be started ({e})"))?;
    // Some browsers keep `xdg-open` running until they close: wait for it
    // elsewhere, so nothing is left behind and the sign-in goes on. When the
    // system refuses that thread the browser is open all the same: the
    // child is then not waited for.
    let _ = std::thread::Builder::new()
        .name("browser-waiter".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_outside_https_and_this_computer_are_refused() {
        // Refused without anything being started.
        for url in [
            "",
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\cmd.exe",
            "calc",
            "javascript:alert(1)",
            "mailto:someone@example.invalid",
            "ftp://files.example/x",
            "http://example.com/authorize",
            "http://127.0.0.1@evil.example/",
            "http://localhost.evil.example/",
            "http://127.0.0.2:8080/",
            "http://127.0.0.1:port/",
            "http://[::2]:80/",
            "https://",
            "https://user@auth.example/",
            "https://auth.example/a b",
            "https://auth.example/\r\nx",
            "https://auth.example/\u{e9}",
            "https://auth.example/\"x\"",
            "HTTPS://auth.example/",
        ] {
            assert!(check_url(url).is_err(), "{url:?} must be refused");
            assert!(SystemBrowser.open(url).is_err(), "{url:?} must be refused");
        }
        // Accepted (checked only: a real browser is never opened by tests).
        for url in [
            "https://auth.example/authorize?client_id=a&scope=openid+profile&state=x%2Fy",
            "https://login.example/tenant/oauth2/v2.0/authorize",
            "http://127.0.0.1:51004/authorize?x=1",
            "http://localhost:8080/cb",
            "http://LOCALHOST/cb",
            "http://[::1]:9000/",
            "http://127.0.0.1",
        ] {
            assert_eq!(check_url(url), Ok(()), "{url}");
        }
        // The refusal is one sentence that says what is opened.
        assert_eq!(
            check_url("file:///x"),
            Err(
                "only an https:// address, or an http:// address on this computer, is opened"
                    .to_owned()
            )
        );
    }
}
