#![windows_subsystem = "windows"]
//! Makes Windows trust all programs signed with the herrhebeler.de certificate.
//! Started again when it is already trusted, it offers to remove it.

#[cfg(windows)]
#[path = "../cert.rs"]
mod cert;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "../sys.rs"]
mod sys;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let Some(certificate) = cert::own() else {
        ask("This copy is not signed or was changed. Please download it again from www.herrhebeler.de/download", MB_ICONERROR);
        std::process::exit(1);
    };
    // The second start, as admin
    match std::env::args().nth(1).as_deref() {
        Some("--install") => std::process::exit(!certificate.install() as i32),
        Some("--remove") => std::process::exit(!certificate.remove() as i32),
        _ => {}
    }

    let remove = certificate.is_trusted();
    let question = if remove {
        format!("The certificate of {} is already installed.\n\nRemove it from this PC?", cert::NAME)
    } else {
        format!(
            "This makes Windows trust every program signed by {}, on this PC and for all users.\n\n\
             Only do this if you know and trust the person behind it. \
             It is only good for programs, not for websites, and you can remove it by starting this again.\n\n\
             Certificate: {}\n\nInstall it?",
            cert::NAME,
            certificate.thumbprint()
        )
    };
    if ask(&question, MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) != IDYES {
        return;
    }
    let answer = sys::run_self_as_admin(if remove { "--remove" } else { "--install" });
    match answer {
        None => ask("Admin prompt declined, nothing was changed.", MB_ICONINFORMATION),
        Some(0) if remove => ask("Certificate removed.", MB_ICONINFORMATION),
        Some(0) => ask("Certificate installed.", MB_ICONINFORMATION),
        Some(_) => ask("That did not work, Windows refused it.", MB_ICONERROR),
    };
}

#[cfg(windows)]
fn ask(text: &str, style: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW;
    let title = sys::wide("herrhebeler.de certificate");
    unsafe { MessageBoxW(std::ptr::null_mut(), sys::wide(text).as_ptr(), title.as_ptr(), style) }
}
