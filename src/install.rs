//! The actual installing: winget, direct downloads and the admin helper.

use crate::list::{self, App, Direct, Source};
use crate::{net, sys, ui};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

pub const WORKER_FLAG: &str = "--worker";
const DOWNLOAD_FAILED: i32 = 1001;
const WRONG_SIGNATURE: i32 = 1002;

/// ok, already installed, nothing newer, finishes after a restart
const FINE: [i32; 4] = [0, 0x8A150061u32 as i32, 0x8A15002Bu32 as i32, 0x8A150109u32 as i32];

const WINGET_RELEASE: &str = "https://github.com/microsoft/winget-cli/releases/latest/download/";
const WINGET_BUNDLE: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe.msixbundle";
const WINGET_DEPENDENCIES: &str = "DesktopAppInstaller_Dependencies.zip";

fn winget_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    base.join(r"Microsoft\WindowsApps\winget.exe")
}

fn has_winget() -> bool {
    // This is an app alias, and following it like a normal file fails
    std::fs::symlink_metadata(winget_path()).is_ok()
}

fn winget_install(id: &str) -> i32 {
    let args = [
        "install", "--id", id, "--exact", "--source", "winget", "--silent", "--no-upgrade",
        "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity",
    ];
    sys::run(&winget_path(), &args).unwrap_or(1)
}

pub fn explain(code: i32) -> Option<String> {
    match code {
        c if FINE.contains(&c) => None,
        DOWNLOAD_FAILED => Some("download failed".into()),
        WRONG_SIGNATURE => Some("not signed by its maker, so it was not installed".into()),
        c => Some(format!("error 0x{c:08X}")),
    }
}

// ---------- In the window's process, on a background thread ----------

/// Installs everything and reports to the window. Returns when it is all done.
pub fn run(window: ui::Window, apps: Vec<App>) {
    let (sites, apps): (Vec<App>, Vec<App>) = apps.into_iter().partition(|a| matches!(a.source, Source::Website(_)));

    if apps.iter().any(|a| matches!(a.source, Source::Winget(_))) && !has_winget() {
        window.log("Winget is missing, downloading it from Microsoft ...");
        if let Err(why) = install_winget(&window) {
            window.log(&format!("Could not install winget: {why}"));
            window.finished();
            return;
        }
    }

    let (user, admin): (Vec<App>, Vec<App>) = apps.into_iter().partition(|a| a.user);
    if !admin.is_empty() {
        window.log("Please confirm the admin prompt once.");
        let mut args = format!("{WORKER_FLAG} {}", window.id());
        for app in &admin {
            match &app.source {
                Source::Winget(id) => args += &format!(" {id}"),
                Source::Direct(key) => args += &format!(" direct:{key}"),
                Source::Website(_) => {}
            }
        }
        if sys::run_self_as_admin(&args).is_none() {
            window.log("Admin prompt declined, skipping those programs.");
        }
        // Whatever the helper did not report did not get installed
        window.fail_unreported(admin.iter().map(|a| a.name.clone()).collect());
    }

    for app in &user {
        if let Source::Winget(id) = &app.source {
            window.started(id);
            window.done(id, winget_install(id));
        }
    }

    for app in &sites {
        if let Source::Website(url) = &app.source {
            window.log(&format!("{}: opening the download page, install it by hand", app.name));
            sys::open_website(url);
        }
    }
    window.finished();
}

/// LTSC comes without winget, so fetch it from Microsoft's GitHub.
fn install_winget(window: &ui::Window) -> Result<(), String> {
    let dir = std::env::temp_dir().join(sys::unique_name("winget"));
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let result = install_winget_in(&dir, window);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn install_winget_in(dir: &Path, window: &ui::Window) -> Result<(), String> {
    for name in [WINGET_DEPENDENCIES, WINGET_BUNDLE] {
        let mut file = File::create(dir.join(name)).map_err(|e| e.to_string())?;
        net::download(&format!("{WINGET_RELEASE}{name}"), &mut file, 15_000, |p| window.status(&format!("winget: {p}%")))
            .ok_or("the download failed. Is the internet connected?")?;
    }
    window.status("winget: installing");
    let zip = dir.join(WINGET_DEPENDENCIES);
    let unpacked = sys::run(&sys::system32("tar.exe"), &["-xf", &zip.to_string_lossy(), "-C", &dir.to_string_lossy()]);
    if unpacked != Some(0) {
        return Err("could not unpack its parts".into());
    }
    // A part fails harmlessly if the same or a newer version is already there.
    let folder = dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; \
         Get-ChildItem '{folder}\\x64' -File | ForEach-Object {{ Add-AppxPackage $_.FullName -ErrorAction SilentlyContinue }}; \
         try {{ Add-AppxPackage '{folder}\\{WINGET_BUNDLE}' -ErrorAction Stop }} catch {{ exit 1 }}"
    );
    let powershell = sys::system32(r"WindowsPowerShell\v1.0\powershell.exe");
    let code = sys::run(&powershell, &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script]);
    for _ in 0..50 {
        if has_winget() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(format!("Windows refused it (code {})", code.unwrap_or(-1)))
}

// ---------- The admin helper: our own exe again, without a window ----------

pub fn worker(window: HWND, ids: &[String]) {
    for id in ids {
        ui::report_start(window, id);
        // Checked again here, because this part runs as admin
        let code = match id.strip_prefix("direct:") {
            Some(key) => list::direct(key).map_or(1, |d| install_direct(d, window)),
            None if list::valid_id(id) => winget_install(id),
            None => 1,
        };
        ui::report_done(window, id, code);
    }
}

fn install_direct(d: &Direct, window: HWND) -> i32 {
    if is_installed(d.installed) {
        return 0;
    }
    let folder = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default().join("Temp");
    let path = folder.join(sys::unique_name("exe"));
    let code = download_and_run(d, &path, window);
    let _ = std::fs::remove_file(&path);
    code
}

fn download_and_run(d: &Direct, path: &Path, window: HWND) -> i32 {
    {
        let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) else { return DOWNLOAD_FAILED };
        let progress = |p| ui::report_progress(window, d.key, p);
        if net::download(d.url, &mut file, 15_000, progress).is_none() {
            return DOWNLOAD_FAILED;
        }
    }
    // Keeping the file open like this means nobody can swap it between the check and the start
    let Ok(_lock) = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path) else { return DOWNLOAD_FAILED };
    if sys::valid_signer(path).as_deref() != Some(d.publisher) {
        return WRONG_SIGNATURE;
    }
    sys::run(path, d.args).unwrap_or(1)
}

fn is_installed(name_start: &str) -> bool {
    use winreg::{enums::*, RegKey};
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY].iter().any(|view| {
        root.open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ | view)
            .is_ok_and(|key| {
                key.enum_keys().flatten().any(|sub| {
                    key.open_subkey(sub)
                        .and_then(|s| s.get_value::<String, _>("DisplayName"))
                        .is_ok_and(|n| n.starts_with(name_start))
                })
            })
    })
}
