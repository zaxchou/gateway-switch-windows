mod dialogs;
mod icons;
mod panel;
mod profile;
mod updates;
mod watch;
use crate::{
    apply::{self, Failure},
    failover,
    registry::Login,
    settings::Settings,
    startup,
    state::*,
    win::{self, wide, Probe, Snapshot},
};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};
const UI_TIMER: usize = 1;
const ICON_DPI: u32 = WM_APP + 10;
const UI_RESTORED: u32 = WM_APP + 9;
const READY: u32 = WM_APP + 8;
mod model;
use panel::{ACT, HEIGHT, VIEW, WIDTH};
use std::{
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::GetUserDefaultUILanguage,
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{Com::*, LibraryLoader::GetModuleHandleW, ProcessStatus::*, Threading::*},
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
};
const TRAY: u32 = WM_APP + 1;
const READD: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
const POWER: u32 = WM_APP + 4;
const MENU: u32 = WM_APP + 5;
const CLOSE: u32 = WM_APP + 6;
// Keep mouse, keyboard and tray controls consistent with the dispatch guard.
fn action_enabled(id: usize, busy: bool, available: bool) -> bool {
    match id {
        5 | 6 | 8 | 10 | 24 | 30 | 50..=52 | 60..=63 => !busy,
        11..=14 => !busy && available,
        _ => true,
    }
}
unsafe fn alert(h: HWND, msg: &str) {
    MessageBoxW(
        h,
        wide(msg).as_ptr(),
        wide("Gateway Switch").as_ptr(),
        MB_ICONINFORMATION,
    );
}
const HISTORY_LEN: usize = 16;
type PingHistory = [[Probe; 2]; HISTORY_LEN];
enum Event {
    Update(u64, bool, updates::ResultEvent),
    Checked(u64, Instant, failover::Check, Option<Adapter>),
    Read(u64, std::io::Result<Snapshot>, String),
    Applied(Result<(), Failure>),
}
struct App {
    c: Settings,
    watch: watch::Watch,
    updates: updates::Updates,
    path: PathBuf,
    tab: usize,
    login: Login,
    sample: (Instant, u64),
    stats: String,
    snapshot: Snapshot,
    ping_at: String,
    history: PingHistory,
    generation: u64,
    reading: bool,
    busy: bool,
    failed: bool,
    last: Instant,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    log: Vec<String>,
}
impl App {
    unsafe fn measure(&mut self) {
        let mut mem: PROCESS_MEMORY_COUNTERS = zeroed();
        let h = GetCurrentProcess();
        let (mut c, mut e, mut k, mut u) = (zeroed(), zeroed(), zeroed(), zeroed());
        if K32GetProcessMemoryInfo(h, &mut mem, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) == 0
            || GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0
        {
            return;
        }
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) + f.dwLowDateTime as u64;
        let ticks = t(k) + t(u);
        let cpu = if self.sample.1 == 0 {
            "—".into()
        } else {
            format!(
                "{:.2}%",
                ticks.saturating_sub(self.sample.1) as f64
                    / 100000.
                    / self.sample.0.elapsed().as_secs_f64().max(0.001)
            )
        };
        self.sample = (Instant::now(), ticks);
        self.stats = format!(
            "CPU  {cpu}     ·     {:.1} MiB",
            mem.WorkingSetSize as f64 / 1048576.
        );
    }
}
unsafe fn theme(h: HWND, dark: bool) {
    let enable = dark as i32;
    DwmSetWindowAttribute(h, 20, (&enable as *const i32).cast(), 4);
}
use std::sync::atomic::{AtomicU32, Ordering};
static RESTART: AtomicU32 = AtomicU32::new(0);
unsafe fn pointer_target(h: HWND, l: isize) -> usize {
    let mut r = zeroed();
    GetClientRect(h, &mut r);
    panel::hit(
        (l as i16 as i32) * WIDTH / r.right.max(1),
        ((l >> 16) as i16 as i32) * HEIGHT / r.bottom.max(1),
    )
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: usize, l: isize) -> isize {
    match m {
        TRAY => {
            match l as u32 {
                WM_LBUTTONUP => {
                    PostMessageW(h, SHOW, 0, 0);
                }
                WM_RBUTTONUP => {
                    PostMessageW(h, MENU, 0, 0);
                }
                _ => (),
            }
            0
        }
        WM_SIZE => {
            // The watchdog uses its own timer and must survive hide/minimize.
            if w == SIZE_MINIMIZED as usize {
                KillTimer(h, UI_TIMER);
            } else if IsWindowVisible(h) != 0 {
                start_ui_timer(h);
                PostMessageW(h, UI_RESTORED, 0, 0);
            }
            DefWindowProcW(h, m, w, l)
        }
        WM_PAINT => {
            panel::paint(h);
            0
        }
        WM_ERASEBKGND => 1,
        WM_KEYDOWN => {
            panel::key(h, w);
            0
        }
        0x02A3 => {
            // WM_MOUSELEAVE
            VIEW.with_borrow_mut(|v| {
                panel::invalidate_button(h, v, v.hover);
                panel::invalidate_button(h, v, v.pressed);
                v.hover = 0;
                v.pressed = 0;
            });
            0
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let id = pointer_target(h, l);
            if m == WM_MOUSEMOVE {
                TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                });
            }
            if m == WM_LBUTTONDOWN {
                VIEW.with_borrow_mut(|v| {
                    panel::invalidate_button(h, v, v.focus);
                    v.pressed = id;
                    v.focus = 0;
                });
            }
            if m == WM_LBUTTONUP && id != 0 && VIEW.with_borrow(|v| v.pressed == id) {
                PostMessageW(h, ACT, id, 0);
            }
            VIEW.with_borrow_mut(|v| {
                if m == WM_LBUTTONUP {
                    panel::invalidate_button(h, v, v.pressed);
                    v.pressed = 0;
                }
                if v.hover != id {
                    panel::invalidate_button(h, v, v.hover);
                    panel::invalidate_button(h, v, id);
                    v.hover = id;
                }
            });
            if id != 0 {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            }
            0
        }
        WM_CLOSE => {
            PostMessageW(h, CLOSE, 0, 0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_POWERBROADCAST => {
            if matches!(w, 4 | 7 | 18) {
                PostMessageW(h, POWER, w, 0);
            }
            1
        }
        WM_DPICHANGED => {
            PostMessageW(h, ICON_DPI, 0, 0);
            let r = &*(l as *const RECT);
            SetWindowPos(
                h,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            0
        }
        _ if m != 0 && m == RESTART.load(Ordering::Relaxed) => {
            PostMessageW(h, READD, 0, 0);
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }
}
unsafe fn start_ui_timer(h: HWND) {
    SetTimer(h, UI_TIMER, 2000, None);
}
unsafe fn foreground(h: HWND) -> bool {
    IsWindowVisible(h) != 0 && IsIconic(h) == 0
}
unsafe fn reveal(h: HWND) {
    ShowWindow(h, SW_RESTORE);
    SetForegroundWindow(h);
    start_ui_timer(h);
}
unsafe fn tray_menu(h: HWND, app: &App) {
    let menu = CreatePopupMenu();
    let c = &app.c;
    for (i, label) in [
        (0, app.title()),
        (1, c.text("打开窗口", "Open Gateway Switch")),
        (12, c.text("旁路网关", "Alternate gateway")),
        (13, c.text("主路由", "Main router")),
        (14, c.text("恢复 DHCP", "Restore DHCP")),
        (6, c.text("退出应用", "Quit")),
    ] {
        if i == 6 {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        AppendMenuW(
            menu,
            if i == 0 || !action_enabled(i, app.busy, app.current().is_some()) {
                MF_GRAYED
            } else {
                0
            },
            i,
            wide(label).as_ptr(),
        );
    }
    let mut p = zeroed();
    GetCursorPos(&mut p);
    SetForegroundWindow(h);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        p.x,
        p.y,
        0,
        h,
        null(),
    ) as usize;
    DestroyMenu(menu);
    if cmd == 1 {
        PostMessageW(h, SHOW, 0, 0);
    } else if cmd > 0 {
        PostMessageW(h, ACT, cmd, 0);
    }
}
pub fn run() {
    unsafe {
        if std::env::args_os().any(|a| a == "--selftest" || a == "--ui-smoke") {
            diagnose();
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(launch) = watch::wait_for_previous() else {
            alert(
                null_mut(),
                "请用当前登录的管理员账户授权。\nUse the signed-in administrator account.",
            );
            return;
        };
        let name = wide("GatewaySwitchNative");
        let mutex = CreateMutexW(null(), 0, wide("Local\\GatewaySwitchNative").as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            let existing = FindWindowW(name.as_ptr(), null());
            if !existing.is_null() {
                PostMessageW(existing, SHOW, 0, 0);
            } else if mutex.is_null() {
                alert(null_mut(), "Gateway Switch could not initialize.");
            }
            return;
        }
        let Some(path) = config_path() else {
            alert(null_mut(), "LOCALAPPDATA unavailable");
            return;
        };
        let english = GetUserDefaultUILanguage() & 1023 != 4;
        let c = match Settings::load(&path, english) {
            Ok(c) => c,
            Err(e) => {
                let msg = if english {
                    "Cannot read settings. Rename the file to reset."
                } else {
                    "无法读取配置。请重命名该文件以重置设置。"
                };
                alert(null_mut(), &format!("{msg}\n{}\n{e}", path.display()));
                return;
            }
        };
        let scheduled = std::env::args_os()
            .nth(1)
            .is_some_and(|a| a == startup::ARG);
        if scheduled && c.watch_guid.is_empty() && IsUserAnAdmin() != 0 {
            let msg = c.text(
                "自动回退未开启。是否移除管理员启动任务？",
                "Failover is off. Remove the administrator sign-in task?",
            );
            if c.confirm(
                null_mut(),
                c.text("移除管理员启动任务？", "Remove sign-in task?"),
                msg,
                c.text("移除", "Remove"),
            ) {
                if let Err(e) = startup::remove_admin() {
                    c.alert(null_mut(), &e.to_string());
                }
            }
            return;
        }
        if scheduled && IsUserAnAdmin() == 0 {
            c.alert(
                null_mut(),
                c.text(
                    "管理员启动未生效，请检查自动回退和计划任务。",
                    "Check failover and the sign-in task.",
                ),
            );
            return;
        }
        let resumed = launch != watch::Launch::Normal;
        let minimized = std::env::args_os().any(|a| a == "--minimized");
        if !c.watch_guid.is_empty()
            && !resumed
            && IsUserAnAdmin() == 0
            && watch::elevate(&if minimized || c.hidden {
                watch::Launch::Minimized
            } else {
                watch::Launch::Resume
            })
        {
            CloseHandle(mutex);
            return;
        }
        let instance = GetModuleHandleW(null());
        let icon = LoadIconW(instance, 1 as _);
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            lpfnWndProc: Some(proc),
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let dpi = GetDpiForSystem();
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: WIDTH * dpi as i32 / 96,
            bottom: HEIGHT * dpi as i32 / 96,
        };
        AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi);
        let mut area = RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        };
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let border_x = rect.right - rect.left - WIDTH * dpi as i32 / 96;
        let border_y = rect.bottom - rect.top - HEIGHT * dpi as i32 / 96;
        let scale = (dpi as f64 / 96.)
            .min((aw - border_x - 12) as f64 / WIDTH as f64)
            .min((ah - border_y - 12) as f64 / HEIGHT as f64);
        let (w, ht) = (
            (WIDTH as f64 * scale) as i32 + border_x,
            (HEIGHT as f64 * scale) as i32 + border_y,
        );
        let h = CreateWindowExW(
            0,
            name.as_ptr(),
            wide("Gateway Switch").as_ptr(),
            style,
            area.left + (aw - w) / 2,
            area.top + (ah - ht) / 2,
            w,
            ht,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if h.is_null() {
            c.alert(h, c.text("无法打开窗口", "Could not open window"));
            return;
        }
        theme(h, c.dark);
        // A non-elevated second launch can only ask to reveal the window.
        ChangeWindowMessageFilterEx(h, SHOW, MSGFLT_ALLOW, null_mut());
        RESTART.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Ordering::Relaxed,
        );
        let mut small = icons::window_icon(h, GetDpiForWindow(h));
        let mut tray = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: TRAY,
            hIcon: if small.0.is_null() { icon } else { small.0 },
            ..zeroed()
        };
        let mut app = App::new(c, path);
        app.schedule(h);
        app.schedule_updates(h, 75_000);
        if resumed && !minimized {
            app.tab = if matches!(
                launch,
                watch::Launch::Setup {
                    from_preferences: true,
                    ..
                }
            ) {
                2
            } else {
                watch::TAB
            };
            app.login = startup::status(!app.c.watch_guid.is_empty());
        }
        if let watch::Launch::Setup {
            guid,
            from_preferences,
        } = launch
        {
            // Recheck the selection after UAC. An automatic selection can change
            // while the desktop is locked or an adapter is disconnected.
            app.snapshot.list = win::adapters().unwrap_or_default();
            if app.c.watch_guid.is_empty() && app.current().is_some_and(|a| a.guid == guid) {
                app.enable_watch(h, from_preferences);
            } else {
                app.c.alert(
                    h,
                    app.c.text(
                        "网卡或监测设置已变化，请重新确认。",
                        "Adapter or failover settings changed. Please try again.",
                    ),
                );
            }
        }
        app.refresh(h);
        // Interactive setup must return to its page after UAC. Regular launches
        // and update restarts respect the tray preference without flashing a window.
        if (resumed || !app.c.hidden) && !minimized {
            app.measure();
            app.update();
            reveal(h)
        }
        let mut msg = zeroed();
        let mut attached = false;
        let mut tray_dirty = true;
        loop {
            // Mouse, paint and statistics messages do not change the tray data.
            if tray_dirty || !attached {
                tray_dirty = false;
                let tip = app.tray_tip();
                if let Some(msg) = app.watch.notice.take() {
                    watch::notify(&tray, &msg)
                }
                let mut next = [0; 128];
                for (a, b) in next[..127].iter_mut().zip(tip.encode_utf16()) {
                    *a = b;
                }
                if !attached || tray.szTip != next {
                    tray.szTip = next;
                    attached =
                        Shell_NotifyIconW(if attached { NIM_MODIFY } else { NIM_ADD }, &tray) != 0;
                    if !attached && IsWindowVisible(h) == 0 {
                        app.update();
                        reveal(h)
                    }
                }
            }
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }
            // Apply clicks before hit-testing the next queued mouse event.
            // A posted action would otherwise run after an already queued click.
            if msg.hwnd == h && msg.message == WM_LBUTTONUP {
                let id = pointer_target(h, msg.lParam);
                if id != 0 && VIEW.with_borrow(|v| v.pressed == id) {
                    VIEW.with_borrow_mut(|v| v.pressed = 0);
                    msg.message = ACT;
                    msg.wParam = id;
                    msg.lParam = 0;
                }
            }
            match msg.message {
                SHOW => {
                    if app.tab == 2 || app.tab == watch::TAB {
                        app.login = startup::status(!app.c.watch_guid.is_empty());
                    }
                    app.measure();
                    app.refresh(h);
                    app.update();
                    reveal(h);
                }
                ICON_DPI => {
                    small = icons::window_icon(h, GetDpiForWindow(h));
                    tray.hIcon = if small.0.is_null() { icon } else { small.0 };
                    if attached {
                        Shell_NotifyIconW(NIM_MODIFY, &tray);
                    }
                }
                UI_RESTORED => {}
                MENU => tray_menu(h, &app),
                READD => attached = false,
                CLOSE => {
                    if (app.c.quit_on_close || !attached) && !app.busy {
                        break;
                    }
                    if !attached {
                        continue;
                    }
                    ShowWindow(h, SW_HIDE);
                    KillTimer(h, UI_TIMER);
                    // Keep the live snapshot for tray commands, not its formatted page.
                    VIEW.with_borrow_mut(|v| *v = panel::View::default());
                }
                POWER => {
                    if msg.wParam == 4 {
                        KillTimer(h, watch::TIMER);
                        app.watch.invalidate();
                        app.invalidate_read();
                    } else {
                        app.schedule(h);
                        app.refresh(h)
                    }
                }
                READY => {}
                ACT => {
                    if !app.act(h, msg.wParam) {
                        break;
                    }
                    VIEW.with_borrow_mut(|v| {
                        if msg.lParam == 0 {
                            v.focus = 0;
                        }
                        v.hover = 0;
                    });
                }
                WM_TIMER if msg.wParam == updates::TIMER => app.check_update(h, true),
                WM_TIMER if msg.wParam == watch::TIMER => app.check_gateway(h),
                WM_TIMER if msg.wParam == UI_TIMER => {
                    if foreground(h) {
                        app.measure();
                        if app.c.auto_refresh
                            && app.last.elapsed() >= Duration::from_secs(6)
                            && !app.reading
                        {
                            app.refresh(h)
                        }
                    }
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    continue;
                }
            }
            // A modal dialog or popup can consume READY in its nested message loop.
            // Also drain the channel when returning from an action or timer.
            let received = app.receive(h);
            if app.updates.restarting {
                break;
            }
            let full = received
                || !matches!(msg.message, WM_TIMER | READY)
                || (matches!(msg.wParam, watch::TIMER | updates::TIMER) && msg.message == WM_TIMER);
            // A transient "checking" label is useful in the window. Publish only
            // the completed status to the shell, avoiding two writes per poll.
            tray_dirty =
                received || !matches!(msg.message, WM_TIMER | READY | UI_RESTORED | MENU | CLOSE);
            if !foreground(h) {
                continue;
            }
            if full {
                let change = app.update();
                // Interactive actions can also clear focus or a pressed button.
                match (msg.message, change) {
                    (READY | WM_TIMER | UI_RESTORED, panel::Repaint::None) => (),
                    (READY | WM_TIMER, panel::Repaint::Ping) => panel::invalidate_ping(h),
                    _ => {
                        InvalidateRect(h, null(), 0);
                    }
                }
            } else if VIEW.with_borrow(|v| v.stats != app.stats) {
                VIEW.with_borrow_mut(|v| v.stats.clone_from(&app.stats));
                panel::invalidate_stats(h);
            }
        }
        Shell_NotifyIconW(NIM_DELETE, &tray);
        DestroyWindow(h);
        CloseHandle(mutex);
    }
}

fn config_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("GatewaySwitch/settings.json"))
}

fn diagnose() {
    let smoke = std::env::args_os().any(|a| a == "--ui-smoke");
    let name = if smoke {
        "gwswitch_rs_ui_smoke.txt"
    } else {
        "gwswitch_rs_selftest.txt"
    };
    let outcome = (|| -> std::io::Result<String> {
        let path = config_path().ok_or_else(|| std::io::Error::other("Missing LOCALAPPDATA"))?;
        let c = Settings::load(&path, false)?;
        if smoke {
            let mut app = App::new(c, path);
            for dark in [false, true] {
                app.c.dark = dark;
                for tab in [0, 1, 2, 3, 4, updates::TAB] {
                    app.tab = tab;
                    app.update();
                    if !unsafe { panel::smoke() } {
                        return Err(std::io::Error::other("Layout or render failed"));
                    }
                }
            }
            Ok("6 tabs x 2 themes\nsmoke: DONE".to_owned())
        } else {
            let state = win::read(&c.adapter, c.show_all)?;
            // A report may be attached to a public issue. Do not dump paths,
            // interface identifiers, addresses, DNS servers or network names.
            Ok(format!(
                "Gateway Switch {}\nadmin: {}\nadapters: {}\nactive: {}\nselected: {}\nselftest: DONE",
                env!("CARGO_PKG_VERSION"),
                unsafe { IsUserAnAdmin() != 0 },
                state.list.len(),
                state.list.iter().filter(|a| a.up).count(),
                select(&state.list, &c.adapter, c.show_all).is_some()
            ))
        }
    })();
    let ok = outcome.is_ok();
    let saved = std::fs::write(
        std::env::temp_dir().join(name),
        outcome.unwrap_or_else(|e| format!("Check failed ({:?})", e.kind())),
    );
    std::process::exit(if ok && saved.is_ok() { 0 } else { 1 });
}
