//! Small helpers around the Windows API.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
use windows_sys::Win32::Security::WinTrust::*;
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetTickCount64};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, CREATE_NO_WINDOW, INFINITE};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Full path of a program in System32, so a fake one next to our exe is never used.
pub fn system32(name: &str) -> PathBuf {
    let mut buffer = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), 260) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buffer[..n])).join(name)
}

/// Runs a program without a console window and returns its exit code.
pub fn run(program: &Path, args: &[&str]) -> Option<i32> {
    Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).status().ok()?.code()
}

pub fn unique_name(extension: &str) -> String {
    format!("programs-{}-{}.{extension}", std::process::id(), unsafe { GetTickCount64() })
}

pub fn open_website(url: &str) {
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Starts our own exe as admin, waits for it and returns its exit code.
/// None if the admin prompt was declined.
pub fn run_self_as_admin(args: &str) -> Option<u32> {
    let exe = wide(std::env::current_exe().ok()?);
    let (verb, args) = (wide("runas"), wide(args));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = exe.as_ptr();
        info.lpParameters = args.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return None;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Some(code)
    }
}

/// The company that signed this file, but only if Windows says the signature is valid.
pub fn valid_signer(path: &Path) -> Option<String> {
    let (status, name) = check_signature(path);
    name.filter(|_| status == 0)
}

/// 0 if the signature is valid, otherwise the reason why not. Used by install-certificate.
#[allow(dead_code)]
pub fn signature_status(path: &Path) -> i32 {
    check_signature(path).0
}

fn check_signature(path: &Path) -> (i32, Option<String>) {
    let path = wide(path);
    unsafe {
        let mut file: WINTRUST_FILE_INFO = std::mem::zeroed();
        file.cbStruct = size_of::<WINTRUST_FILE_INFO>() as u32;
        file.pcwszFilePath = path.as_ptr();
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, &mut data as *mut _ as _);
        let name = if status == 0 { signer_name(data.hWVTStateData) } else { None };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, &mut data as *mut _ as _);
        (status, name)
    }
}

unsafe fn signer_name(state: HANDLE) -> Option<String> {
    let provider = WTHelperProvDataFromStateData(state);
    let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
    if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
        return None;
    }
    let cert = (*(*signer).pasCertChain).pCert;
    let mut buffer = [0u16; 256];
    let n = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), buffer.as_mut_ptr(), 256) as usize;
    (n > 1).then(|| String::from_utf16_lossy(&buffer[..n - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real signed installer: SIGNED_EXE=<path> SIGNER=<name>
    #[test]
    #[ignore]
    fn signature() {
        let path = PathBuf::from(std::env::var("SIGNED_EXE").unwrap());
        assert_eq!(valid_signer(&path), std::env::var("SIGNER").ok());
    }
}
