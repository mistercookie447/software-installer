//! The window. Background work talks to it with WM_COPYDATA, both from our own
//! thread and from the admin helper process.

use crate::install;
use crate::list::{App, Group, Source};
use crate::sys::{self, wide};
use std::collections::HashSet;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// From winuser.h, windows-sys keeps them in a module of their own
const SS_NOPREFIX: u32 = 0x80;
const SS_ENDELLIPSIS: u32 = 0x4000;
const TITLE: &str = "Software Installer";
const MAGIC: usize = 0x50524F47;
const ID_INSTALL: usize = IDOK as usize;
const ID_BASICS: usize = 101;
const ID_ALL: usize = 102;
const ID_NONE: usize = 103;

struct State {
    main: isize,
    panel: isize,
    boxes: Vec<(isize, App)>,
    buttons: Vec<isize>,
    status: isize,
    bar: isize,
    log: isize,
    run: Mutex<Run>,
}

#[derive(Default)]
struct Run {
    busy: bool,
    /// Names, so that every program counts once no matter who reports it
    reported: HashSet<String>,
    failed: Vec<String>,
}

static STATE: OnceLock<State> = OnceLock::new();

fn key(app: &App) -> String {
    match &app.source {
        Source::Winget(id) => id.clone(),
        Source::Direct(key) => format!("direct:{key}"),
        Source::Website(url) => url.clone(),
    }
}

// ---------- Talking to the window ----------

#[derive(Clone, Copy)]
pub struct Window(isize);

impl Window {
    pub fn id(self) -> isize {
        self.0
    }
    pub fn log(self, text: &str) {
        send(self.0 as _, &["log", text]);
    }
    pub fn status(self, text: &str) {
        send(self.0 as _, &["status", text]);
    }
    pub fn started(self, id: &str) {
        report_start(self.0 as _, id);
    }
    pub fn done(self, id: &str, code: i32) {
        report_done(self.0 as _, id, code);
    }
    pub fn fail_unreported(self, names: Vec<String>) {
        send(self.0 as _, &["unreported", &names.join("\t")]);
    }
    pub fn finished(self) {
        send(self.0 as _, &["finished"]);
    }
}

pub fn report_start(window: HWND, id: &str) {
    send(window, &["start", id]);
}
pub fn report_progress(window: HWND, direct_key: &str, percent: u32) {
    send(window, &["progress", &format!("direct:{direct_key}"), &percent.to_string()]);
}
pub fn report_done(window: HWND, id: &str, code: i32) {
    send(window, &["done", id, &code.to_string()]);
}

fn send(window: HWND, parts: &[&str]) {
    let text = parts.join("\n");
    let data = COPYDATASTRUCT { dwData: MAGIC, cbData: text.len() as u32, lpData: text.as_ptr() as _ };
    unsafe {
        SendMessageTimeoutW(window, WM_COPYDATA, 0, &data as *const _ as isize, SMTO_ABORTIFHUNG, 10_000, null_mut());
    }
}

fn receive(s: &State, message: &str) {
    let mut parts = message.splitn(3, '\n');
    let (kind, a, b) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let name = || s.boxes.iter().find(|(_, app)| key(app) == a).map(|(_, app)| app.name.clone());
    match kind {
        "log" => log(s, a),
        "status" => set_text(s.status, a),
        "start" => {
            if let Some(name) = name() {
                set_text(s.status, &format!("{name} ..."));
            }
        }
        "progress" => {
            if let Some(name) = name() {
                let text = if b == "100" { format!("{name}: installing ...") } else { format!("{name}: downloading, {b}%") };
                set_text(s.status, &text);
            }
        }
        "done" => {
            if let (Some(name), Ok(code)) = (name(), b.parse()) {
                result(s, &name, install::explain(code));
            }
        }
        "unreported" => {
            for name in a.split('\t') {
                result(s, name, Some("not installed".into()));
            }
        }
        "finished" => finished(s),
        _ => {}
    }
}

fn result(s: &State, name: &str, problem: Option<String>) {
    let count = {
        let mut run = s.run.lock().unwrap();
        if !run.busy || !run.reported.insert(name.to_string()) {
            return;
        }
        if problem.is_some() {
            run.failed.push(name.to_string());
        }
        run.reported.len()
    };
    match problem {
        None => log(s, &format!("OK: {name}")),
        Some(why) => log(s, &format!("FAILED: {name} ({why})")),
    }
    unsafe { SendMessageW(s.bar as _, PBM_SETPOS, count, 0) };
}

fn finished(s: &State) {
    let failed = {
        let mut run = s.run.lock().unwrap();
        run.busy = false;
        std::mem::take(&mut run.failed)
    };
    set_text(s.status, "");
    unsafe { SendMessageW(s.bar as _, PBM_SETPOS, 0, 0) };
    log(s, &if failed.is_empty() { "Done.".into() } else { format!("Finished, but these failed: {}", failed.join(", ")) });
    enable(s, true);
    unsafe {
        FlashWindow(s.main as _, 1);
        SetFocus(s.buttons[3] as _);
    }
}

fn start(s: &State) {
    let chosen: Vec<App> = s.boxes.iter().filter(|(b, _)| is_checked(*b)).map(|(_, a)| a.clone()).collect();
    if chosen.is_empty() {
        return log(s, "Nothing is ticked.");
    }
    let total = chosen.iter().filter(|a| !matches!(a.source, Source::Website(_))).count();
    *s.run.lock().unwrap() = Run { busy: true, ..Default::default() };
    enable(s, false);
    unsafe { SendMessageW(s.bar as _, PBM_SETRANGE32, 0, total.max(1) as isize) };
    let window = Window(s.main);
    std::thread::spawn(move || install::run(window, chosen));
}

fn enable(s: &State, on: bool) {
    for h in s.buttons.iter().chain([&s.panel]) {
        unsafe { EnableWindow(*h as _, on as i32) };
    }
    for (h, _) in &s.boxes {
        unsafe { EnableWindow(*h as _, on as i32) };
    }
}

fn log(s: &State, text: &str) {
    let line = wide(format!("{text}\r\n"));
    unsafe {
        let end = GetWindowTextLengthW(s.log as _) as usize;
        SendMessageW(s.log as _, EM_SETSEL, end, end as isize);
        SendMessageW(s.log as _, EM_REPLACESEL, 0, line.as_ptr() as isize);
    }
}

fn set_text(h: isize, text: &str) {
    unsafe { SetWindowTextW(h as _, wide(text).as_ptr()) };
}

fn is_checked(h: isize) -> bool {
    unsafe { SendMessageW(h as _, BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
}

fn check(s: &State, which: impl Fn(&App) -> bool) {
    for (h, app) in &s.boxes {
        let state = if which(app) { BST_CHECKED } else { BST_UNCHECKED };
        unsafe { SendMessageW(*h as _, BM_SETCHECK, state as usize, 0) };
    }
}

// ---------- Building the window ----------

struct Builder {
    dpi: i32,
    font: HFONT,
}

impl Builder {
    fn px(&self, n: i32) -> i32 {
        n * self.dpi / 96
    }
    fn text_width(&self, text: &str) -> i32 {
        let text = wide(text);
        unsafe {
            let dc = GetDC(null_mut());
            let old = SelectObject(dc, self.font as _);
            let mut size = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
            SelectObject(dc, old);
            ReleaseDC(null_mut(), dc);
            size.cx
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn child(&self, parent: HWND, class: &str, text: &str, style: u32, ex: u32, r: [i32; 4], id: usize) -> HWND {
        unsafe {
            let h = CreateWindowExW(
                ex, wide(class).as_ptr(), wide(text).as_ptr(), WS_CHILD | WS_VISIBLE | style,
                r[0], r[1], r[2], r[3], parent, id as _, GetModuleHandleW(null()), null(),
            );
            SendMessageW(h, WM_SETFONT, self.font as usize, 1);
            h
        }
    }
}

fn label(app: &App) -> String {
    let suffix = if matches!(app.source, Source::Website(_)) { " (website)" } else { "" };
    // & would become an underline
    app.name.replace('&', "&&") + suffix
}

pub fn show(groups: Vec<Group>, info: &str) {
    unsafe {
        let controls = INITCOMMONCONTROLSEX { dwSize: 8, dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS };
        InitCommonControlsEx(&controls);
        let dpi = GetDpiForSystem() as i32;
        let font = CreateFontW(-13 * dpi / 96, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
        let b = Builder { dpi, font };

        let instance = GetModuleHandleW(null());
        for (name, proc) in [("ProgramsMain", main_proc as _), ("ProgramsPanel", panel_proc as _)] {
            let name = wide(name);
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(std::mem::transmute::<*const (), unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>(proc));
            class.hInstance = instance;
            class.hIcon = LoadIconW(instance, 1 as _);
            class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            class.hbrBackground = (COLOR_BTNFACE + 1) as _;
            class.lpszClassName = name.as_ptr();
            RegisterClassW(&class);
        }

        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as _, 0);
        let (margin, gap, row) = (b.px(12), b.px(8), b.px(22));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        AdjustWindowRectEx(&mut frame, style, 0, 0);
        let (frame_w, frame_h) = (frame.right - frame.left, frame.bottom - frame.top);
        let max_w = work.right - work.left - frame_w - 2 * margin;

        // Groups side by side, wrapping into a new line when the screen is too narrow
        let mut places = Vec::new();
        let (mut x, mut y, mut line_h, mut content_w) = (0, 0, 0, 0);
        for g in &groups {
            let texts = g.apps.iter().map(|a| b.text_width(&label(a)) + b.px(24));
            let w = texts.max().unwrap_or(0).max(b.text_width(&g.name)) + b.px(24);
            let h = b.px(24) + g.apps.len() as i32 * row + b.px(8);
            if x > 0 && x + w > max_w {
                x = 0;
                y += line_h + gap;
                line_h = 0;
            }
            places.push([x, y, w, h]);
            x += w + gap;
            line_h = line_h.max(h);
            content_w = content_w.max(x - gap);
        }
        let content_h = y + line_h;

        // The list scrolls if it is taller than the screen allows
        let button_h = b.px(28);
        let below = gap + button_h + gap + b.px(20) + b.px(4) + b.px(12) + gap + b.px(110) + margin;
        let max_panel_h = (work.bottom - work.top - frame_h - margin - below).max(b.px(120));
        let panel_h = content_h.min(max_panel_h);
        let scrolls = content_h > panel_h;
        let panel_w = (content_w + if scrolls { GetSystemMetrics(SM_CXVSCROLL) + b.px(4) } else { 0 }).max(b.px(480));
        let (client_w, client_h) = (panel_w + 2 * margin, margin + panel_h + below);
        let (win_w, win_h) = (client_w + frame_w, client_h + frame_h);

        let main = CreateWindowExW(
            WS_EX_CONTROLPARENT, wide("ProgramsMain").as_ptr(), wide(TITLE).as_ptr(), style,
            work.left + (work.right - work.left - win_w) / 2, work.top + (work.bottom - work.top - win_h) / 2,
            win_w, win_h, null_mut(), null_mut(), instance, null(),
        );
        // No WS_CLIPCHILDREN here: group boxes do not paint their inside, the panel has to
        let panel_style = if scrolls { WS_VSCROLL } else { 0 };
        let panel = b.child(main, "ProgramsPanel", "", panel_style, WS_EX_CONTROLPARENT, [margin, margin, panel_w, panel_h], 0);
        if scrolls {
            let si = SCROLLINFO {
                cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                nMin: 0, nMax: content_h - 1, nPage: panel_h as u32, nPos: 0, nTrackPos: 0,
            };
            SetScrollInfo(panel, SB_VERT, &si, 1);
        }

        let mut boxes = Vec::new();
        for (g, p) in groups.into_iter().zip(places) {
            for (i, app) in g.apps.into_iter().enumerate() {
                let r = [p[0] + b.px(12), p[1] + b.px(22) + i as i32 * row, p[2] - b.px(20), row];
                let h = b.child(panel, "BUTTON", &label(&app), BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 0, r, 0);
                SendMessageW(h, BM_SETCHECK, app.basic as usize, 0);
                boxes.push((h as isize, app));
            }
            // After its checkboxes, so that it does not cover them
            b.child(panel, "BUTTON", &g.name.replace('&', "&&"), BS_GROUPBOX as u32, 0, p, 0);
        }

        let mut y = margin + panel_h + gap;
        let mut x = margin;
        let mut buttons = Vec::new();
        for (text, id) in [("Basics only", ID_BASICS), ("Everything", ID_ALL), ("Nothing", ID_NONE)] {
            let w = b.text_width(text) + b.px(28);
            buttons.push(b.child(main, "BUTTON", text, WS_TABSTOP, 0, [x, y, w, button_h], id) as isize);
            x += w + gap;
        }
        let w = b.px(120);
        let install_rect = [margin + panel_w - w, y, w, button_h];
        buttons.push(b.child(main, "BUTTON", "Install", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 0, install_rect, ID_INSTALL) as isize);
        y += button_h + gap;
        let status = b.child(main, "STATIC", "", SS_NOPREFIX | SS_ENDELLIPSIS, 0, [margin, y, panel_w, b.px(20)], 0);
        y += b.px(24);
        let bar = b.child(main, "msctls_progress32", "", 0, 0, [margin, y, panel_w, b.px(12)], 0);
        y += b.px(12) + gap;
        let log_style = WS_VSCROLL | WS_TABSTOP | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32;
        let log_box = b.child(main, "EDIT", "", log_style, WS_EX_CLIENTEDGE, [margin, y, panel_w, b.px(110)], 0);

        let _ = STATE.set(State {
            main: main as isize, panel: panel as isize, boxes, buttons, status: status as isize,
            bar: bar as isize, log: log_box as isize, run: Mutex::default(),
        });
        let s = STATE.get().unwrap();
        log(s, info);
        if sys::is_admin() {
            log(s, "Running as admin. Spotify refuses to install like that, better start this normally.");
        }
        ShowWindow(main, SW_SHOWNORMAL);
        SetFocus(s.buttons[3] as _);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(main, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

unsafe extern "system" fn main_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(s) = STATE.get() else { return DefWindowProcW(h, msg, w, l) };
    match msg {
        WM_COMMAND if (w >> 16) as u32 == BN_CLICKED && !s.run.lock().unwrap().busy => {
            match w & 0xFFFF {
                ID_INSTALL => start(s),
                ID_BASICS => check(s, |a| a.basic),
                ID_ALL => check(s, |_| true),
                ID_NONE => check(s, |_| false),
                _ => {}
            }
            0
        }
        WM_COPYDATA => {
            let data = &*(l as *const COPYDATASTRUCT);
            if data.dwData == MAGIC && !data.lpData.is_null() {
                let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                receive(s, &String::from_utf8_lossy(bytes));
            }
            1
        }
        WM_MOUSEWHEEL => SendMessageW(s.panel as _, msg, w, l),
        WM_CLOSE if s.run.lock().unwrap().busy => {
            log(s, "Still running, please wait.");
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

unsafe extern "system" fn panel_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let lines = match msg {
        WM_VSCROLL | WM_MOUSEWHEEL => {
            let mut si: SCROLLINFO = std::mem::zeroed();
            si.cbSize = size_of::<SCROLLINFO>() as u32;
            si.fMask = SIF_ALL;
            if GetScrollInfo(h, SB_VERT, &mut si) == 0 {
                return 0;
            }
            let step = GetDpiForSystem() as i32 * 22 / 96;
            let target = if msg == WM_MOUSEWHEEL {
                si.nPos - (w >> 16) as i16 as i32 * 3 * step / 120
            } else {
                match (w & 0xFFFF) as i32 {
                    SB_LINEUP => si.nPos - step,
                    SB_LINEDOWN => si.nPos + step,
                    SB_PAGEUP => si.nPos - si.nPage as i32,
                    SB_PAGEDOWN => si.nPos + si.nPage as i32,
                    SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos,
                    _ => si.nPos,
                }
            };
            Some((si, target))
        }
        _ => None,
    };
    let Some((mut si, target)) = lines else { return DefWindowProcW(h, msg, w, l) };
    let old = si.nPos;
    si.fMask = SIF_POS;
    si.nPos = target;
    SetScrollInfo(h, SB_VERT, &si, 1);
    GetScrollInfo(h, SB_VERT, &mut si);
    if si.nPos != old {
        ScrollWindowEx(h, 0, old - si.nPos, null(), null(), null_mut(), null_mut(), SW_SCROLLCHILDREN | SW_INVALIDATE | SW_ERASE);
        UpdateWindow(h);
    }
    0
}
