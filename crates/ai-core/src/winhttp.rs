//! WinHTTP: Windows' own HTTP client (ADR-013). Synchronous calls on the
//! caller's thread; the system's proxy configuration (automatic detection
//! and PAC, `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`) and certificate store are
//! used; addresses on this computer skip the proxy.
//!
//! The `unsafe` here is the FFI to `winhttp.dll`, each call with a
//! `// SAFETY:` note; handles are closed by [`Handle`]'s `Drop`.

use crate::http::{HttpError, HttpHead, HttpRequest, Transport, Url};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};

/// The WinHTTP transport.
#[derive(Debug, Clone, Copy, Default)]
pub struct WinHttp;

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

/// The last Windows error, in words.
fn last_error(what: &str) -> HttpError {
    let e = std::io::Error::last_os_error();
    HttpError::Io(format!("{what}: {e}"))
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
            return Err(last_error("WinHTTP could not start"));
        }
        // Resolve, connect and send within 30 s; a streamed answer may be
        // silent for up to 5 minutes while the model thinks.
        // SAFETY: a valid session handle; plain numbers.
        unsafe {
            WinHttpSetTimeouts(session.0, 30_000, 30_000, 60_000, 300_000);
        }
        let host = wide(&url.host);
        // SAFETY: valid session handle; `host` outlives the call.
        let connect = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), url.port, 0) });
        if connect.0.is_null() {
            return Err(last_error(&format!("cannot reach {}", url.host)));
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
            return Err(last_error("cannot open the request"));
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
                return Err(last_error("cannot set the request's headers"));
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
            return Err(last_error(&format!("cannot send to {}", url.host)));
        }
        // SAFETY: valid request handle; reserved pointer must be null.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(last_error(&format!("no answer from {}", url.host)));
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
            return Err(last_error("no status in the answer"));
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
                return Err(last_error("the answer stopped"));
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
                return Err(last_error("reading the answer failed"));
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
