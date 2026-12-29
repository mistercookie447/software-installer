//! HTTPS downloads through WinHTTP, which is part of Windows.

use crate::sys::wide;
use std::io::Write;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut core::ffi::c_void);
impl Handle {
    fn new(h: *mut core::ffi::c_void) -> Option<Self> {
        (!h.is_null()).then_some(Handle(h))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Downloads `url` into `out`. `progress` gets the percentage whenever it changes.
/// Only https works, also after a redirect.
pub fn download(url: &str, out: &mut dyn Write, connect_ms: i32, mut progress: impl FnMut(u32)) -> Option<()> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    unsafe {
        let session = Handle::new(WinHttpOpen(
            wide("SoftwareInstaller/1.0").as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, connect_ms, connect_ms, 30_000, 60_000);
        let connection = Handle::new(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            wide("GET").as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        WinHttpSetOption(request.0, WINHTTP_OPTION_REDIRECT_POLICY, &policy as *const u32 as _, 4);
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
            || header_text(&request, WINHTTP_QUERY_STATUS_CODE)?.parse() != Ok(200)
        {
            return None;
        }
        let total: Option<u64> = header_text(&request, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|s| s.parse().ok());
        let mut buffer = vec![0u8; 256 * 1024];
        let (mut done, mut last) = (0u64, u32::MAX);
        loop {
            let mut read = 0;
            if WinHttpReadData(request.0, buffer.as_mut_ptr() as _, buffer.len() as u32, &mut read) == 0 {
                return None;
            }
            if read == 0 {
                break;
            }
            out.write_all(&buffer[..read as usize]).ok()?;
            done += read as u64;
            if let Some(percent) = total.filter(|t| *t > 0).map(|t| (done * 100 / t) as u32) {
                if percent != last {
                    last = percent;
                    progress(percent);
                }
            }
        }
        // A connection that broke off early must not count as a finished download
        (total.is_none() || total == Some(done)).then_some(())
    }
}

unsafe fn header_text(request: &Handle, what: u32) -> Option<String> {
    let mut buffer = [0u16; 64];
    let mut bytes = (buffer.len() * 2) as u32;
    let ok = WinHttpQueryHeaders(request.0, what, null(), buffer.as_mut_ptr() as _, &mut bytes, null_mut());
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..bytes as usize / 2]))
}
