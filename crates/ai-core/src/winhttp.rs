//! WinHTTP: Windows' own HTTP client (ADR-013). Synchronous calls on the
//! caller's thread; the system's proxy configuration (automatic detection
//! and PAC, `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`) and certificate store are
//! used; addresses on this computer skip the proxy.
//!
//! The `unsafe` here is the FFI to `winhttp.dll`, each call with a
//! `// SAFETY:` note; handles are closed by [`Handle`]'s `Drop`.

use crate::http::{
    DEFAULT_TIMEOUT_MS, HttpError, HttpHead, HttpRequest, Reach, Transport, Url, error_host,
};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR, ERROR_WINHTTP_NAME_NOT_RESOLVED,
    ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};

/// The WinHTTP transport.
#[derive(Debug, Clone, Copy, Default)]
pub struct WinHttp;

/// The redirect policy every request gets: never follow. WinHTTP follows
/// redirects by itself unless told otherwise (its default, "All redirects
/// are followed, except those that originate from a secure (https) URL to
/// an unsecure (http) URL"), which would ask the network guard about the
/// first host only and carry a provider's key header to wherever the
/// redirect points. Microsoft's option flags page
/// (<https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags>,
/// `WINHTTP_OPTION_REDIRECT_POLICY`, "can be set on a session or request
/// handle"): `WINHTTP_OPTION_REDIRECT_POLICY_NEVER` "Redirects are never
/// followed. The 30x status is returned to the application." A caller that
/// expects a redirect follows it itself, hop by hop through the guard
/// ([`crate::http::send_following`]; docs/decisions.md, package M8-3c5).
const NO_REDIRECTS: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from WinHttpOpen/Connect/OpenRequest,
            // is closed exactly once (here) and no call uses it afterwards.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// A string as UTF-16 with a closing zero.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The [`Reach`] a WinHTTP error code means, for the codes that say a
/// server could not be reached; `None` for every other code. The codes and
/// their meanings are Microsoft's "Error Messages (Winhttp.h)" page:
/// `ERROR_WINHTTP_NAME_NOT_RESOLVED` 12007 "The server name cannot be
/// resolved.", `ERROR_WINHTTP_CANNOT_CONNECT` 12029 "Returned if connection
/// to the server failed.", `ERROR_WINHTTP_TIMEOUT` 12002 "The request has
/// timed out.", `ERROR_WINHTTP_CONNECTION_ERROR` 12030 "The connection with
/// the server has been reset or terminated", `ERROR_WINHTTP_SECURE_FAILURE`
/// 12175 (docs/decisions.md, package M8-2a6a).
fn reach_of(code: u32) -> Option<Reach> {
    match code {
        ERROR_WINHTTP_NAME_NOT_RESOLVED => Some(Reach::NoName),
        ERROR_WINHTTP_CANNOT_CONNECT => Some(Reach::NoConnection),
        ERROR_WINHTTP_TIMEOUT => Some(Reach::TimedOut),
        ERROR_WINHTTP_CONNECTION_ERROR => Some(Reach::Reset),
        ERROR_WINHTTP_SECURE_FAILURE => Some(Reach::Certificate),
        _ => None,
    }
}

/// The last Windows error: [`HttpError::Unreachable`] for `host` when its
/// code says the server could not be reached, else the system's words
/// after `what()`. Called right after the failed call; the error is read
/// before anything else runs (`what` builds its text only afterwards).
fn last_error(host: &str, what: impl FnOnce() -> String) -> HttpError {
    let e = std::io::Error::last_os_error();
    let reach = e
        .raw_os_error()
        .and_then(|c| u32::try_from(c).ok())
        .and_then(reach_of);
    match reach {
        Some(why) => HttpError::Unreachable {
            host: host.to_owned(),
            why,
        },
        None => HttpError::Io(format!("{}: {e}", what())),
    }
}

/// The receive time-out WinHTTP is given for `req`, in milliseconds: the
/// request's own, else [`DEFAULT_TIMEOUT_MS`]. Zero is read as "not set",
/// since WinHTTP reads 0 as "wait infinitely" (`WinHttpSetTimeouts`:
/// "A value of 0 or -1 sets a time-out to wait infinitely.").
fn receive_timeout(req: &HttpRequest) -> i32 {
    let ms = req
        .timeout_ms
        .filter(|&ms| ms > 0)
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    i32::try_from(ms).unwrap_or(i32::MAX)
}

impl Transport for WinHttp {
    #[allow(unsafe_code)]
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let url = Url::parse(&req.url)?;
        // The network guard, before WinHTTP is even opened: refused, the
        // request sends nothing and looks no name up.
        netguard::check(req.purpose, crate::http::reach(&url))?;
        // The host an error names: never the path or the query.
        let shown_host = error_host(&req.url);
        let fail = |what: &'static str| last_error(&shown_host, || what.to_owned());
        let agent = wide(concat!("OpenStation/", env!("CARGO_PKG_VERSION")));
        let access = if url.is_local() {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        // SAFETY: `agent` is a zero-terminated UTF-16 string that outlives
        // the call; null proxy name and bypass list mean "none given".
        let mut session = Handle(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                access,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        });
        if session.0.is_null() && access == WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY {
            // Before Windows 8.1 there is no automatic proxy: the default.
            // SAFETY: as above.
            session = Handle(unsafe {
                WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            });
        }
        if session.0.is_null() {
            return Err(fail("WinHTTP could not start"));
        }
        // Resolve, connect and send within 30 s; the answer may keep us
        // waiting as long as the request allows (a streamed answer may be
        // silent for minutes while the model thinks): the receive time-out
        // "to receive a response to a request" (`WinHttpSetTimeouts`), set
        // on the session, which serves this one request.
        // SAFETY: a valid session handle; plain numbers.
        unsafe {
            WinHttpSetTimeouts(session.0, 30_000, 30_000, 60_000, receive_timeout(req));
        }
        let host = wide(&url.host);
        // SAFETY: valid session handle; `host` outlives the call.
        let connect = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), url.port, 0) });
        if connect.0.is_null() {
            return Err(last_error(&shown_host, || {
                format!("cannot reach {shown_host}")
            }));
        }
        let verb = wide(&req.method);
        let path = wide(&url.path);
        let flags = if url.secure { WINHTTP_FLAG_SECURE } else { 0 };
        // SAFETY: valid connect handle; `verb` and `path` outlive the call;
        // null version, referrer and accept types mean the defaults.
        let request = Handle(unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                flags,
            )
        });
        if request.0.is_null() {
            return Err(fail("cannot open the request"));
        }
        // No redirect is followed: the answer is handed back as it came
        // (see `NO_REDIRECTS`). Without it the request is not sent.
        let policy: u32 = NO_REDIRECTS;
        // SAFETY: valid request handle; the buffer is one u32 (a DWORD, the
        // option's data type), its size given in bytes, and it outlives the
        // call.
        let ok = unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const policy).cast::<core::ffi::c_void>(),
                4,
            )
        };
        if ok == 0 {
            return Err(fail("cannot switch off WinHTTP's own redirects"));
        }
        let mut head_text = String::new();
        for (k, v) in &req.headers {
            head_text.push_str(k);
            head_text.push_str(": ");
            head_text.push_str(v);
            head_text.push_str("\r\n");
        }
        if !head_text.is_empty() {
            let w: Vec<u16> = head_text.encode_utf16().collect();
            let len =
                u32::try_from(w.len()).map_err(|_| HttpError::Io("headers too long".into()))?;
            // SAFETY: valid request handle; `w` holds `len` UTF-16 units
            // and outlives the call.
            let ok = unsafe {
                WinHttpAddRequestHeaders(request.0, w.as_ptr(), len, WINHTTP_ADDREQ_FLAG_ADD)
            };
            if ok == 0 {
                return Err(fail("cannot set the request's headers"));
            }
        }
        let body_len =
            u32::try_from(req.body.len()).map_err(|_| HttpError::Io("request too large".into()))?;
        let body_ptr = if req.body.is_empty() {
            std::ptr::null()
        } else {
            req.body.as_ptr().cast::<core::ffi::c_void>()
        };
        // SAFETY: valid request handle; the body (`body_len` bytes) outlives
        // the call; no extra headers here.
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                std::ptr::null(),
                0,
                body_ptr,
                body_len,
                body_len,
                0,
            )
        };
        if sent == 0 {
            return Err(last_error(&shown_host, || {
                format!("cannot send to {shown_host}")
            }));
        }
        // SAFETY: valid request handle; reserved pointer must be null.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(last_error(&shown_host, || {
                format!("no answer from {shown_host}")
            }));
        }
        let mut status: u32 = 0;
        let mut size: u32 = 4;
        // SAFETY: valid request handle; `status` is a u32 and `size` says so.
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut status).cast::<core::ffi::c_void>(),
                &raw mut size,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(fail("no status in the answer"));
        }
        let mut head = HttpHead {
            status: u16::try_from(status).unwrap_or(0),
            headers: Vec::new(),
        };
        // The headers: first their size, then them.
        let mut bytes: u32 = 0;
        // SAFETY: a size query (null buffer); `bytes` receives the size.
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_RAW_HEADERS_CRLF,
                std::ptr::null(),
                std::ptr::null_mut(),
                &raw mut bytes,
                std::ptr::null_mut(),
            );
        }
        if bytes > 0 {
            let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
            // SAFETY: `buf` holds `bytes` bytes, as the size query said.
            let ok = unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_RAW_HEADERS_CRLF,
                    std::ptr::null(),
                    buf.as_mut_ptr().cast::<core::ffi::c_void>(),
                    &raw mut bytes,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                let text = String::from_utf16_lossy(&buf[..(bytes as usize / 2).min(buf.len())]);
                for line in text.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        head.headers
                            .push((k.trim().to_owned(), v.trim().to_owned()));
                    }
                }
            }
        }
        // The body, chunk by chunk.
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(HttpError::Cancelled);
            }
            let mut available: u32 = 0;
            // SAFETY: valid request handle; `available` receives a count.
            if unsafe { WinHttpQueryDataAvailable(request.0, &raw mut available) } == 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Err(HttpError::Cancelled);
                }
                return Err(fail("the answer stopped"));
            }
            if available == 0 {
                break;
            }
            let want = (available as usize).min(chunk.len());
            let mut read: u32 = 0;
            // SAFETY: `chunk` holds at least `want` bytes; `read` receives
            // how many were written.
            let ok = unsafe {
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast::<core::ffi::c_void>(),
                    u32::try_from(want).unwrap_or(0),
                    &raw mut read,
                )
            };
            if ok == 0 {
                return Err(fail("reading the answer failed"));
            }
            if read == 0 {
                break;
            }
            if !sink(&chunk[..read as usize]) {
                return Err(HttpError::Cancelled);
            }
        }
        drop(request);
        drop(connect);
        drop(session);
        Ok(head)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winhttp_codes_map_to_reach() {
        // The five codes of Microsoft's WinHTTP error page, written as the
        // page gives them (not through the constants the code uses).
        for (code, want) in [
            (12007, Reach::NoName),
            (12029, Reach::NoConnection),
            (12002, Reach::TimedOut),
            (12030, Reach::Reset),
            (12175, Reach::Certificate),
        ] {
            assert_eq!(reach_of(code), Some(want), "{code}");
        }
        // Every other code stays an ordinary failure with the system's
        // words: `ERROR_WINHTTP_OPERATION_CANCELLED` (12017),
        // `_INVALID_URL` (12005), `_INTERNAL_ERROR` (12004),
        // `_INVALID_SERVER_RESPONSE` (12152), "access denied" (5), and no
        // error at all.
        for code in [0, 5, 12004, 12005, 12017, 12152] {
            assert_eq!(reach_of(code), None, "{code}");
        }
    }

    #[test]
    fn the_receive_timeout_is_the_requests_own() {
        let with = |t: Option<u32>| HttpRequest {
            timeout_ms: t,
            ..HttpRequest::default()
        };
        assert_eq!(receive_timeout(&with(None)), 300_000);
        assert_eq!(receive_timeout(&with(Some(1_000))), 1_000);
        assert_eq!(receive_timeout(&with(Some(600_000))), 600_000);
        // Zero would wait forever in WinHTTP: read as not set.
        assert_eq!(receive_timeout(&with(Some(0))), 300_000);
        // Beyond what WinHTTP takes: its longest finite wait.
        assert_eq!(receive_timeout(&with(Some(u32::MAX))), i32::MAX);
    }
}
