// Shared modal windows. EDIT and BUTTON keep native focus, keyboard, paste
// and accessibility behavior. All GDI objects live only for the modal call.
use super::*;
use panel::rgb;
use std::cell::Cell;
use windows_sys::Win32::UI::{
    Controls::{DRAWITEMSTRUCT, EM_GETLINECOUNT, ODS_FOCUS, ODS_SELECTED},
    Input::KeyboardAndMouse::{GetFocus, SetFocus},
};

const WIDTH_DIP: i32 = 472;
const FAILOVER_ONLY: i32 = 208;
struct Dialog<'a> {
    c: &'a Settings,
    heading: &'a str,
    body: &'a str,
    primary: &'a str,
    secondary: Option<&'a str>,
    cancel: bool,
    adapter: Option<&'a Adapter>,
    result: Cell<Option<Profile>>,
    surface: HBRUSH,
    field: HBRUSH,
    font: HFONT,
    title: HFONT,
}

impl Drop for Dialog<'_> {
    fn drop(&mut self) {
        for handle in [self.surface, self.field, self.font, self.title] {
            if !handle.is_null() {
                unsafe {
                    DeleteObject(handle);
                }
            }
        }
    }
}

unsafe fn scale(h: HWND, n: i32) -> i32 {
    let dpi = if h.is_null() {
        GetDpiForSystem()
    } else {
        GetDpiForWindow(h)
    } as i32;
    (n * if dpi == 0 { 96 } else { dpi } + 48) / 96
}

impl<'a> Dialog<'a> {
    unsafe fn new(
        owner: HWND,
        c: &'a Settings,
        heading: &'a str,
        body: &'a str,
        primary: &'a str,
        cancel: bool,
    ) -> Self {
        let family = if c.english {
            "Segoe UI"
        } else if panel::chinese_menu_label(owner) == "简体中文" {
            "Microsoft YaHei UI"
        } else {
            "Noto Sans CJK SC"
        };
        let font = |size, weight| {
            CreateFontW(
                -scale(owner, size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                wide(family).as_ptr(),
            )
        };
        Self {
            c,
            heading,
            body,
            primary,
            secondary: None,
            cancel,
            adapter: None,
            result: Cell::new(None),
            surface: CreateSolidBrush(rgb(if c.dark { 0x262626 } else { 0xffffff })),
            field: CreateSolidBrush(rgb(if c.dark { 0x353535 } else { 0xf6f6f6 })),
            font: font(14, 400),
            title: font(19, 600),
        }
    }

    unsafe fn show(&self, owner: HWND) -> bool {
        self.choice(owner) == IDOK
    }

    unsafe fn choice(&self, owner: HWND) -> i32 {
        let id = if self.adapter.is_some() { 101 } else { 102 };
        let r = DialogBoxParamW(
            GetModuleHandleW(null()),
            id as _,
            owner,
            Some(proc),
            self as *const Self as isize,
        );
        if r == -1 {
            // Resource creation failure must never count as confirmation.
            super::alert(
                owner,
                &format!(
                    "{}\n{}",
                    self.c.text("无法打开对话框", "Cannot open dialog"),
                    std::io::Error::last_os_error()
                ),
            );
        }
        r as i32
    }

    fn ink(&self, dark: u32, light: u32) -> u32 {
        rgb(if self.c.dark { dark } else { light })
    }

    unsafe fn init(&self, h: HWND) {
        theme(h, self.c.dark);
        let p = |n| scale(h, n);
        let set = |id, t: &str| SetDlgItemTextW(h, id, wide(t).as_ptr());
        let place = |id, x, y, w, ht| {
            let child = GetDlgItem(h, id);
            let font = if id == 201 { self.title } else { self.font };
            SendMessageW(child, WM_SETFONT, font as usize, 0);
            MoveWindow(child, p(x), p(y), p(w), p(ht), 0);
        };
        let tr = |z, e| self.c.text(z, e);
        set(201, self.heading);
        place(201, 24, 17, 424, 32);
        let footer = if let Some(a) = self.adapter {
            SetWindowTextW(
                h,
                wide(tr(
                    "地址设置 · Gateway Switch",
                    "Addresses · Gateway Switch",
                ))
                .as_ptr(),
            );
            for (i, label) in [
                tr("本机静态 IPv4", "Static IPv4 address"),
                tr("前缀长度（1–30）", "Prefix length (1–30)"),
                tr("主路由", "Main router"),
                tr("旁路网关", "Alternate gateway"),
            ]
            .into_iter()
            .enumerate()
            {
                let n = i as i32;
                let y = 64 + n * 48;
                set(202 + n, label);
                place(202 + n, 24, y, 176, 34);
                place(301 + n, 211, y + 6, 226, 23);
            }
            set(206, self.body);
            place(206, 24, 260, 424, 48);
            if let Some(profile) = self.c.profile(&a.guid) {
                set(301, &profile.address.to_string());
                set(302, &profile.prefix.to_string());
                set(303, &profile.main.to_string());
                set(304, &profile.alternate.to_string());
            } else if let Some((_, prefix)) = a.addresses.first() {
                set(302, &prefix.to_string());
            }
            320
        } else {
            // A read-only native edit allows copying addresses and scrolling
            // a long activity log. Measure at the actual dialog DPI.
            let text = self.body.replace("\r\n", "\n").replace('\n', "\r\n");
            let edit = GetDlgItem(h, 207);
            place(207, 24, 61, 424, 300);
            set(207, &text);
            // Let EDIT determine the actual line breaks for the current
            // language, font and DPI rather than approximating text width.
            let lines = SendMessageW(edit, EM_GETLINECOUNT, 0, 0) as i32;
            let dc = GetDC(edit);
            let old = SelectObject(dc, self.font);
            let mut metrics = zeroed();
            GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old);
            ReleaseDC(edit, dc);
            let dpi = GetDpiForWindow(h).max(1) as i32;
            let needed = (lines * metrics.tmHeight.max(p(14)) * 96 + dpi - 1) / dpi + 8;
            let ht = needed.clamp(34, 300);
            if needed > ht {
                SetWindowLongPtrW(
                    edit,
                    GWL_STYLE,
                    GetWindowLongPtrW(edit, GWL_STYLE) | (WS_VSCROLL | WS_TABSTOP) as isize,
                );
            }
            place(207, 24, 61, 424, ht);
            61 + ht + 17
        };
        set(IDOK, self.primary);
        set(IDCANCEL, tr("取消", "Cancel"));
        if !self.cancel {
            ShowWindow(GetDlgItem(h, IDCANCEL), SW_HIDE);
        }
        if let Some(label) = self.secondary {
            set(FAILOVER_ONLY, label);
            place(IDOK, 24, footer + 16, 162, 34);
            place(FAILOVER_ONLY, 194, footer + 16, 148, 34);
            place(IDCANCEL, 350, footer + 16, 98, 34);
        } else {
            if self.adapter.is_none() {
                ShowWindow(GetDlgItem(h, FAILOVER_ONLY), SW_HIDE);
            }
            place(
                IDOK,
                if self.cancel { 188 } else { 322 },
                footer + 16,
                126,
                34,
            );
            place(IDCANCEL, 322, footer + 16, 126, 34);
        }
        let mut r: RECT = zeroed();
        let mut client: RECT = zeroed();
        GetWindowRect(h, &mut r);
        GetClientRect(h, &mut client);
        let w = p(WIDTH_DIP) + r.right - r.left - client.right;
        let ht = p(footer + 66) + r.bottom - r.top - client.bottom;
        let owner = GetWindow(h, GW_OWNER);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut mi);
        let work = mi.rcWork;
        let mut anchor = work;
        if !owner.is_null() && foreground(owner) {
            GetWindowRect(owner, &mut anchor);
        }
        let x = ((anchor.left + anchor.right - w) / 2)
            .min(work.right - w)
            .max(work.left);
        let y = ((anchor.top + anchor.bottom - ht) / 2)
            .min(work.bottom - ht)
            .max(work.top);
        SetWindowPos(h, null_mut(), x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);
        if self.adapter.is_none() {
            let default = if self.cancel { IDCANCEL } else { IDOK };
            SendMessageW(h, DM_SETDEFID, default as usize, 0);
            SetFocus(GetDlgItem(h, default));
        }
    }

    unsafe fn paint(&self, h: HWND) {
        let mut ps = zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mut r = zeroed();
        GetClientRect(h, &mut r);
        FillRect(dc, &r, self.surface);
        let p = |n| scale(h, n);
        r.top = r.bottom - p(66);
        fill(dc, r, self.ink(0x202020, 0xf3f3f3));
        r.bottom = r.top + p(1);
        fill(dc, r, self.ink(0x383838, 0xe5e5e5));
        if self.adapter.is_some() {
            for i in 0..4 {
                let y = 64 + i * 48;
                let focused = GetFocus() == GetDlgItem(h, 301 + i);
                let mut bounds = RECT {
                    left: p(200),
                    top: p(y),
                    right: p(448),
                    bottom: p(y + 34),
                };
                rounded(dc, &bounds, p(5), self.field);
                bounds.top = bounds.bottom - p(if focused { 2 } else { 1 });
                bounds.left += p(2);
                bounds.right -= p(2);
                fill(
                    dc,
                    bounds,
                    if focused {
                        self.ink(0x60cdff, 0x0067c0)
                    } else {
                        self.ink(0x939393, 0x858585)
                    },
                );
            }
        }
        EndPaint(h, &ps);
    }

    unsafe fn button(&self, d: &DRAWITEMSTRUCT) {
        let p = |n| scale(d.hwndItem, n);
        let primary = d.CtlID == IDOK as u32;
        let down = d.itemState & ODS_SELECTED != 0;
        let color = match (primary, down) {
            (true, false) => self.ink(0x60cdff, 0x0067c0),
            (true, true) => self.ink(0x45afd9, 0x005292),
            (false, false) => self.ink(0x393939, 0xffffff),
            (false, true) => self.ink(0x454545, 0xe3e3e3),
        };
        let dc = d.hDC;
        let mut r = d.rcItem;
        fill(dc, r, self.ink(0x202020, 0xf3f3f3));
        let brush = CreateSolidBrush(color);
        rounded(dc, &r, p(5), brush);
        DeleteObject(brush);
        let old = SelectObject(dc, self.font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(
            dc,
            if primary {
                self.ink(0x121212, 0xffffff)
            } else {
                self.ink(0xf5f5f5, 0x191919)
            },
        );
        let mut buf = [0u16; 80];
        GetWindowTextW(d.hwndItem, buf.as_mut_ptr(), 80);
        DrawTextW(
            dc,
            buf.as_mut_ptr(),
            -1,
            &mut r,
            DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        if d.itemState & ODS_FOCUS != 0 {
            InflateRect(&mut r, -p(3), -p(3));
            DrawFocusRect(dc, &r);
        }
    }
}

unsafe fn fill(dc: HDC, r: RECT, color: u32) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, &r, brush);
    DeleteObject(brush);
}
unsafe fn rounded(dc: HDC, r: &RECT, radius: i32, brush: HBRUSH) {
    let old = SelectObject(dc, brush);
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    RoundRect(
        dc,
        r.left,
        r.top,
        r.right + 1,
        r.bottom + 1,
        2 * radius,
        2 * radius,
    );
    SelectObject(dc, pen);
    SelectObject(dc, old);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l);
        let d = &*(l as *const Dialog);
        d.init(h);
        return d.adapter.is_some() as isize;
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Dialog;
    if ptr.is_null() {
        return 0;
    }
    let d = &*ptr;
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            d.paint(h);
            1
        }
        WM_CTLCOLORDLG => d.surface as isize,
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = w as HDC;
            let id = GetDlgCtrlID(l as HWND);
            let field = (301..=304).contains(&id);
            SetTextColor(
                dc,
                if id == 206 {
                    d.ink(0xbdbdbd, 0x606060)
                } else {
                    d.ink(0xf5f5f5, 0x191919)
                },
            );
            SetBkColor(
                dc,
                if field {
                    d.ink(0x353535, 0xf6f6f6)
                } else {
                    d.ink(0x262626, 0xffffff)
                },
            );
            if field {
                d.field as isize
            } else {
                d.surface as isize
            }
        }
        WM_DRAWITEM if l != 0 => {
            d.button(&*(l as *const DRAWITEMSTRUCT));
            1
        }
        WM_CLOSE => {
            EndDialog(h, 0);
            1
        }
        WM_COMMAND => match w as u16 as i32 {
            IDCANCEL => {
                EndDialog(h, 0);
                1
            }
            FAILOVER_ONLY if d.secondary.is_some() => {
                EndDialog(h, FAILOVER_ONLY as isize);
                1
            }
            IDOK => {
                if d.adapter.is_some() {
                    let get = |id| {
                        let mut buf = [0u16; 64];
                        let len = GetDlgItemTextW(h, id, buf.as_mut_ptr(), 64) as usize;
                        if len == 63 {
                            return String::new();
                        }
                        String::from_utf16_lossy(&buf[..len]).trim().to_owned()
                    };
                    let Some(profile) = Profile::parse(&get(301), &get(302), &get(303), &get(304))
                    else {
                        d.c.info(h,d.c.text("请检查地址","Check addresses"), d.c.text("请输入同一网段的三个不同 IPv4 主机地址，前缀为 1–30。请避开网络地址和广播地址。",
            "Use three distinct IPv4 hosts in one subnet, prefix 1–30. Avoid network and broadcast addresses."));
                        return 1;
                    };
                    d.result.set(Some(profile));
                }
                EndDialog(h, 1);
                1
            }
            301..=304 if matches!((w >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) => {
                InvalidateRect(h, null(), 0);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

impl Settings {
    pub(super) unsafe fn confirm_protection(
        &self,
        h: HWND,
        a: &Adapter,
        from_preferences: bool,
    ) -> Option<watch::Protection> {
        let p = self.profile(&a.guid)?;
        let tr = |z, e| self.text(z, e);
        let msg = format!("{}   ·   #{}\n{}    {}\n{}    {}\n\n{}", a.name, a.index,
            tr("旁路网关", "Alternate gateway"), p.alternate,
            tr("回退后的网关和 DNS", "Backup gateway and DNS"), p.main,
            tr("旁路连续 3 次检测失败且主路由可用时，自动切到主路由。恢复后自动切回需单独开启。\n\n同时开启自启后，程序会复制到 Program Files，创建当前账户的登录任务。每次登录后整个应用以管理员身份运行，无需再次授权，不保存密码。",
               "After 3 failed checks, switch to the main router if available. Automatic return is optional.\n\nSign-in setup copies the app to Program Files and creates a scheduled task for your account. The entire app runs as administrator at sign-in without another prompt. No password is stored."));
        let heading = tr(
            "开启自动回退和登录自启？",
            "Enable failover and start at sign-in?",
        );
        let mut d = Dialog::new(
            h,
            self,
            heading,
            &msg,
            tr("开启回退和自启", "Enable both"),
            true,
        );
        if !from_preferences {
            d.secondary = Some(tr("仅开启回退", "Failover only"));
        }
        match d.choice(h) {
            IDOK => Some(watch::Protection::WithStartup),
            FAILOVER_ONLY if !from_preferences => Some(watch::Protection::Only),
            _ => None,
        }
    }

    pub(super) unsafe fn confirm(&self, h: HWND, heading: &str, msg: &str, action: &str) -> bool {
        Dialog::new(h, self, heading, msg, action, true).show(h)
    }
    pub(super) unsafe fn alert(&self, h: HWND, msg: &str) {
        self.info(h, self.text("提示", "Notice"), msg);
    }
    pub(super) unsafe fn info(&self, h: HWND, heading: &str, msg: &str) {
        Dialog::new(h, self, heading, msg, self.text("确定", "OK"), false).show(h);
    }

    pub(super) unsafe fn addresses(&self, h: HWND, a: &Adapter) -> Option<Profile> {
        let heading = format!("{}   ·   #{}", a.name, a.index);
        let body = self.text(
            "请使用为本机预留的地址。保存后，请到「切换网关」确认应用。",
            "Use an address reserved for this PC. Saving does not apply network changes.",
        );
        let mut d = Dialog::new(h, self, &heading, body, self.text("保存", "Save"), true);
        d.adapter = Some(a);
        d.show(h);
        d.result.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    #[test]
    fn directions_and_dns_come_from_the_protected_profile() {
        let mut app = App::new(Settings::default(), PathBuf::new());
        app.c.watch_guid = "protected".into();
        app.c.watch_name = "Ethernet".into();
        app.c.adapter = "other".into();
        app.c.auto_return = true;
        app.c.profiles.insert("protected".into(), EXAMPLE);
        app.c.profiles.insert(
            "other".into(),
            Profile {
                main: GW_ALT,
                alternate: GW_MAIN,
                ..EXAMPLE
            },
        );
        app.tab = watch::TAB;
        for english in [false, true] {
            app.c.english = english;
            for follow in [false, true] {
                app.c.dns_by_adapter.insert("protected".into(), follow);
                let dns = if follow { GW_ALT } else { GW_MAIN }.to_string();
                app.update();
                VIEW.with_borrow(|v| {
                    assert_eq!(v.rows[0].2, GW_MAIN.to_string());
                    assert_eq!(v.rows[3].2, GW_ALT.to_string());
                    assert!(v.rows[4].2.ends_with(&dns));
                });
                let prompt = app.c.failback_prompt().unwrap();
                let mut lines = prompt.lines();
                assert_eq!(lines.next(), Some("Ethernet"));
                assert!(lines.next().unwrap().ends_with(&GW_MAIN.to_string()));
                assert!(lines.next().unwrap().ends_with(&GW_ALT.to_string()));
                assert!(lines.next().unwrap().ends_with(&dns));
            }
        }
        app.c.profiles.remove("protected");
        assert!(app.c.failback_prompt().is_none());
    }

    // Exercise real modal windows with synthetic data. The timer runs on this
    // test's own GUI thread and never interacts with other applications.
    thread_local! { static FOCUS:Cell<i32>=const{Cell::new(0)}; }
    unsafe extern "system" fn dismiss(_: HWND, _: u32, id: usize, _: u32) {
        use std::io::Write;
        KillTimer(null_mut(), id);
        let h = GetActiveWindow();
        if h.is_null() {
            return;
        }
        let edit = !GetDlgItem(h, 301).is_null();
        FOCUS.set(GetDlgCtrlID(GetFocus()));
        let dc = GetDC(h);
        let mut r = zeroed();
        GetClientRect(h, &mut r);
        let mut label = [0u16; 64];
        GetDlgItemTextW(h, IDOK, label.as_mut_ptr(), 64);
        let suffix = if label[0] < 128 { "-en" } else { "" };
        let name = if edit {
            "addresses"
        } else if IsWindowVisible(GetDlgItem(h, FAILOVER_ONLY)) != 0 {
            "protection"
        } else {
            "failback"
        };
        let theme = if GetPixel(dc, 4, 4) & 255 < 128 {
            "dark"
        } else {
            "light"
        };
        let mut data = format!("P6\n{} {}\n255\n", r.right, r.bottom).into_bytes();
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
        let old = SelectObject(mem, bmp);
        BitBlt(mem, 0, 0, r.right, r.bottom, dc, 0, 0, SRCCOPY);
        for y in 0..r.bottom {
            for x in 0..r.right {
                data.extend_from_slice(&GetPixel(mem, x, y).to_le_bytes()[..3]);
            }
        }
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(h, dc);
        if let Ok(mut f) = std::fs::File::create(format!("target/{name}-{theme}{suffix}.ppm")) {
            let _ = f.write_all(&data);
        }
        PostMessageW(GetFocus(), WM_KEYDOWN, if edit { 27 } else { 13 }, 0);
    }
    unsafe extern "system" fn choose_protection(_: HWND, _: u32, id: usize, _: u32) {
        KillTimer(null_mut(), id);
        let h = GetActiveWindow();
        if h.is_null() {
            return;
        }
        let only = GetDlgItem(h, FAILOVER_ONLY);
        let action = if IsWindowVisible(only) != 0 {
            only
        } else {
            GetDlgItem(h, IDOK)
        };
        PostMessageW(action, BM_CLICK, 0, 0);
    }

    #[test]
    #[ignore = "requires an interactive desktop"]
    fn modal_keyboard_and_themes() {
        let mut c = Settings::default();
        c.watch_name = "Ethernet".into();
        c.watch_guid = "demo".into();
        c.profiles.insert("demo".into(), EXAMPLE);
        let a = Adapter {
            guid: c.watch_guid.clone(),
            name: c.watch_name.clone(),
            index: 4,
            ..Default::default()
        };
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            for (dark, english) in [(true, false), (false, false), (false, true)] {
                c.english = english;
                c.dark = dark;
                assert_ne!(SetTimer(null_mut(), 0, 450, Some(dismiss)), 0);
                assert!(c.addresses(null_mut(), &a).is_none());
                assert_eq!(FOCUS.get(), 301);
                assert_ne!(SetTimer(null_mut(), 0, 450, Some(dismiss)), 0);
                assert!(!c.confirm(
                    null_mut(),
                    c.text("恢复后切回旁路网关？", "Return to the alternate gateway?"),
                    &c.failback_prompt().unwrap(),
                    c.text("开启自动切回", "Enable failback")
                ));
                assert_eq!(FOCUS.get(), IDCANCEL);
                assert_ne!(SetTimer(null_mut(), 0, 450, Some(dismiss)), 0);
                assert_eq!(c.confirm_protection(null_mut(), &a, false), None);
                assert_eq!(FOCUS.get(), IDCANCEL);
                for (preferences, result) in [
                    (false, watch::Protection::Only),
                    (true, watch::Protection::WithStartup),
                ] {
                    assert_ne!(SetTimer(null_mut(), 0, 100, Some(choose_protection)), 0);
                    assert_eq!(
                        c.confirm_protection(null_mut(), &a, preferences),
                        Some(result)
                    );
                }
            }
        }
    }
}
