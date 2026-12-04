//! Minimal native Windows HTTPS client and browser launcher via `winhttp` and `shell32`.
//!
//! Avoids extra crate dependencies so offline Cargo builds work unchanged while enabling
//! live market and Trade lookups when Online Tools are enabled.

use anyhow::{Context, Result, anyhow};

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl<'a> {
    https: bool,
    host: &'a str,
    port: u16,
    path_and_query: &'a str,
}

fn parse_url(url: &str) -> Result<ParsedUrl<'_>> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(anyhow!("unsupported URL scheme: {url}"));
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(anyhow!("missing host in URL: {url}"));
    }
    let default_port = if https { 443 } else { 80 };
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p.parse::<u16>().context("invalid port in URL")?;
        (h, port)
    } else {
        (authority, default_port)
    };
    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query,
    })
}

/// Percent-encode a string per RFC 3986 unreserved characters (`A-Za-z0-9-_.~`).
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn get(url: &str, headers: &[(&str, &str)]) -> Result<Response> {
    request("GET", url, None, headers)
}

pub fn post_json(url: &str, body: &str, headers: &[(&str, &str)]) -> Result<Response> {
    let mut all_headers: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 2);
    all_headers.push(("Content-Type", "application/json"));
    all_headers.push(("Accept", "application/json"));
    all_headers.extend_from_slice(headers);
    request("POST", url, Some(body), &all_headers)
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct WinHttpHandle(isize);

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: closing a valid HINTERNET owned exclusively by this guard.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy: *const u16,
        proxy_bypass: *const u16,
        flags: u32,
    ) -> isize;
    fn WinHttpSetTimeouts(
        handle: isize,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    fn WinHttpSetOption(
        handle: isize,
        option: u32,
        buffer: *const core::ffi::c_void,
        len: u32,
    ) -> i32;
    fn WinHttpConnect(session: isize, server: *const u16, port: u16, reserved: u32) -> isize;
    fn WinHttpOpenRequest(
        connect: isize,
        verb: *const u16,
        object_name: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> isize;
    fn WinHttpAddRequestHeaders(
        request: isize,
        headers: *const u16,
        len: u32,
        modifiers: u32,
    ) -> i32;
    fn WinHttpSendRequest(
        request: isize,
        headers: *const u16,
        headers_len: u32,
        optional: *const core::ffi::c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: isize, reserved: *mut core::ffi::c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: isize,
        info_level: u32,
        name: *const u16,
        buffer: *mut core::ffi::c_void,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpQueryDataAvailable(request: isize, available: *mut u32) -> i32;
    fn WinHttpReadData(
        request: isize,
        buffer: *mut u8,
        to_read: u32,
        read: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
}

#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> isize;
}

#[cfg(windows)]
fn request(
    method: &str,
    url: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> Result<Response> {
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_DECOMPRESSION: u32 = 118;
    const WINHTTP_DECOMPRESSION_FLAG_ALL: u32 = 0x0000_0003;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
    const WINHTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

    let parsed = parse_url(url)?;
    let agent = wide(concat!("Edgar/", env!("CARGO_PKG_VERSION"), " (local desktop helper)"));
    let host_w = wide(parsed.host);
    let verb_w = wide(method);
    let path_w = wide(parsed.path_and_query);

    // SAFETY: WinHTTP handles are stack-guarded via `WinHttpHandle` so all handles close on return.
    unsafe {
        let session = WinHttpHandle(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            core::ptr::null(),
            core::ptr::null(),
            0,
        ));
        if session.0 == 0 {
            return Err(anyhow!("WinHttpOpen failed (err={})", GetLastError()));
        }
        WinHttpSetTimeouts(session.0, 5_000, 6_000, 6_000, 12_000);

        let connect = WinHttpHandle(WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0));
        if connect.0 == 0 {
            return Err(anyhow!("WinHttpConnect failed (err={})", GetLastError()));
        }

        let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
        let req = WinHttpHandle(WinHttpOpenRequest(
            connect.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            flags,
        ));
        if req.0 == 0 {
            return Err(anyhow!("WinHttpOpenRequest failed (err={})", GetLastError()));
        }

        let decomp = WINHTTP_DECOMPRESSION_FLAG_ALL;
        let _ = WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DECOMPRESSION,
            (&decomp as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        for (k, v) in headers {
            let line = wide(&format!("{k}: {v}\r\n"));
            let _ = WinHttpAddRequestHeaders(
                req.0,
                line.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

        let (opt_ptr, opt_len) = match body {
            Some(b) if !b.is_empty() => (b.as_ptr().cast(), b.len() as u32),
            _ => (core::ptr::null(), 0),
        };

        if WinHttpSendRequest(req.0, core::ptr::null(), 0, opt_ptr, opt_len, opt_len, 0) == 0 {
            return Err(anyhow!("WinHttpSendRequest failed (err={})", GetLastError()));
        }
        if WinHttpReceiveResponse(req.0, core::ptr::null_mut()) == 0 {
            return Err(anyhow!(
                "WinHttpReceiveResponse failed (err={})",
                GetLastError()
            ));
        }

        let mut status_code: u32 = 0;
        let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            core::ptr::null(),
            (&mut status_code as *mut u32).cast(),
            &mut status_size,
            core::ptr::null_mut(),
        ) == 0
        {
            return Err(anyhow!(
                "WinHttpQueryHeaders failed (err={})",
                GetLastError()
            ));
        }

        let mut bytes = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(anyhow!(
                    "WinHttpQueryDataAvailable failed (err={})",
                    GetLastError()
                ));
            }
            if avail == 0 {
                break;
            }
            if bytes.len().saturating_add(avail as usize) > MAX_BODY_BYTES {
                return Err(anyhow!("HTTP response exceeded {MAX_BODY_BYTES} bytes"));
            }
            let chunk_len = avail.min(64 * 1024) as usize;
            let mut buf = vec![0u8; chunk_len];
            let mut read: u32 = 0;
            if WinHttpReadData(req.0, buf.as_mut_ptr(), chunk_len as u32, &mut read) == 0 {
                return Err(anyhow!("WinHttpReadData failed (err={})", GetLastError()));
            }
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..read as usize]);
        }

        Ok(Response {
            status: status_code as u16,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }
}

#[cfg(not(windows))]
fn request(
    _method: &str,
    _url: &str,
    _body: Option<&str>,
    _headers: &[(&str, &str)],
) -> Result<Response> {
    Err(anyhow!("WinHTTP is only supported on Windows"))
}

/// Open an HTTP/HTTPS URL in the user's default browser.
pub fn open_url(url: &str) -> bool {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return false;
    }
    #[cfg(windows)]
    {
        const SW_SHOWNORMAL: i32 = 1;
        let op = wide("open");
        let target = wide(url);
        // SAFETY: launching a validated HTTP/HTTPS URL in the shell default browser.
        let res = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                target.as_ptr(),
                core::ptr::null(),
                core::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        return res > 32;
    }
    #[cfg(not(windows))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_urls_and_ports() {
        assert_eq!(
            parse_url("https://poe.ninja/poe2/api/economy/leagues").unwrap(),
            ParsedUrl {
                https: true,
                host: "poe.ninja",
                port: 443,
                path_and_query: "/poe2/api/economy/leagues",
            }
        );
        assert_eq!(
            parse_url("http://127.0.0.1:8080/test?a=1").unwrap(),
            ParsedUrl {
                https: false,
                host: "127.0.0.1",
                port: 8080,
                path_and_query: "/test?a=1",
            }
        );
        assert!(parse_url("file:///c:/windows/system32").is_err());
    }

    #[test]
    fn url_encodes_spaces_and_symbols() {
        assert_eq!(url_encode("Runes of Aldur"), "Runes%20of%20Aldur");
        assert_eq!(url_encode("a-b_c.d~1"), "a-b_c.d~1");
        assert_eq!(url_encode("{\"a\":1}"), "%7B%22a%22%3A1%7D");
    }
}
