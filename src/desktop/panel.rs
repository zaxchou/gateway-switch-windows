use super::*;
use std::cell::RefCell;
use windows_sys::Win32::{Graphics::Gdi::*, UI::Input::KeyboardAndMouse::GetKeyState};
pub const WIDTH: i32 = 832;
pub const HEIGHT: i32 = 584;
pub const ACT: u32 = WM_APP + 7;
#[derive(Default)]
pub struct View {
    pub dark: bool,
    pub english: bool,
    pub tab: usize,
    pub title: String,
    pub detail: String,
    pub active: bool,
    pub signal: String,
    pub refresh: String,
    pub hint: String,
    pub warning: bool,
    pub selected: Option<usize>,
    pub pending: Option<&'static str>,
    pub checked: Vec<usize>,
    pub busy: bool,
    pub available: bool,
    pub has_profile: bool,
    pub rows: Vec<(usize, String, String)>,
    pub stats: String,
    pub focus: usize,
    pub hover: usize,
    pub pressed: usize,
}
thread_local! {pub static VIEW:RefCell<View>=RefCell::default();}
fn enabled(v: &View, id: usize) -> bool {
    action_enabled(id, v.busy, v.available)
}
fn buttons(v: &View) -> Vec<(usize, i32, i32, i32, i32)> {
    let mut items: Vec<_> = (0..4)
        .map(|i| (i + 1, 14, 102 + i as i32 * 52, 168, 44))
        .collect();
    items.push((7, 14, 310, 168, 44));
    if enabled(v, 8) {
        items.push((8, 14, 362, 168, 44));
    }
    if enabled(v, 5) {
        items.push((5, 248, 145, 112, 37));
    }
    for (i, (id, _, _)) in v.rows.iter().enumerate() {
        let y = 268 + 58 * i as i32;
        if *id != 0 && enabled(v, *id) {
            items.push((*id, 224, y, 580, 58));
        }
    }
    if enabled(v, 6) {
        items.push((6, 14, 523, 168, 42));
    }
    items
}
pub unsafe fn invalidate(h: HWND, x: i32, y: i32, w: i32, ht: i32) {
    let mut r = zeroed();
    GetClientRect(h, &mut r);
    let dirty = RECT {
        left: x * r.right / WIDTH,
        top: y * r.bottom / HEIGHT,
        right: (x + w) * r.right / WIDTH + 1,
        bottom: (y + ht) * r.bottom / HEIGHT + 1,
    };
    InvalidateRect(h, &dirty, 0);
}
pub unsafe fn invalidate_button(h: HWND, v: &View, id: usize) {
    if let Some((_, x, y, w, ht)) = buttons(v).into_iter().find(|b| b.0 == id) {
        invalidate(h, x - 2, y - 2, w + 4, ht + 4);
    }
}
pub fn hit(x: i32, y: i32) -> usize {
    VIEW.with_borrow(|v| {
        buttons(v)
            .into_iter()
            .find(|&(_, a, b, w, h)| x >= a && y >= b && x < a + w && y < b + h)
            .map_or(0, |p| p.0)
    })
}
pub unsafe fn key(h: HWND, k: usize) {
    if k == 27 {
        PostMessageW(h, WM_CLOSE, 0, 0);
        return;
    }
    VIEW.with_borrow_mut(|v| {
        let items = buttons(v);
        match k {
            9 | 37..=40 => {
                let back = k == 37 || k == 38 || (k == 9 && GetKeyState(16) < 0);
                let ix = items.iter().position(|a| a.0 == v.focus);
                let n = items.len();
                v.focus = items[match ix {
                    Some(i) => (if back { i + n - 1 } else { i + 1 }) % n,
                    None => {
                        if back {
                            n - 1
                        } else {
                            0
                        }
                    }
                }]
                .0;
                InvalidateRect(h, null(), 0);
            }
            13 | 32 if v.focus != 0 => {
                PostMessageW(h, ACT, v.focus, 1);
            }
            _ => (),
        }
    });
}
// Native popup menus use the system font, not the canvas CJK fallback.
pub unsafe fn chinese_menu_label(h: HWND) -> &'static str {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..zeroed()
    };
    let fallback = "Chinese (Simplified)";
    if SystemParametersInfoW(
        SPI_GETNONCLIENTMETRICS,
        metrics.cbSize,
        (&mut metrics as *mut NONCLIENTMETRICSW).cast(),
        0,
    ) == 0
    {
        return fallback;
    }
    let font = CreateFontIndirectW(&metrics.lfMenuFont);
    if font.is_null() {
        return fallback;
    }
    let dc = GetDC(h);
    if dc.is_null() {
        DeleteObject(font);
        return fallback;
    }
    let old = SelectObject(dc, font);
    let mut glyphs = [0u16; 4];
    let count = GetGlyphIndicesW(
        dc,
        wide("简体中文").as_ptr(),
        4,
        glyphs.as_mut_ptr(),
        GGI_MARK_NONEXISTING_GLYPHS,
    );
    SelectObject(dc, old);
    DeleteObject(font);
    ReleaseDC(h, dc);
    if count == 4 && glyphs.into_iter().all(|g| g != 0 && g != 0xffff) {
        "简体中文"
    } else {
        fallback
    }
}
pub fn anchor(action: usize) -> POINT {
    VIEW.with_borrow(|v| {
        buttons(v).into_iter().find(|b| b.0 == action).map_or(
            POINT { x: 32, y: 100 },
            |(_, x, y, w, h)| POINT {
                x: x + w - 8,
                y: y + h - 4,
            },
        )
    })
}
struct Canvas {
    dc: HDC,
    english: bool,
}
fn rgb(c: u32) -> u32 {
    (c & 255) << 16 | c & 0xff00 | c >> 16
}
impl Canvas {
    unsafe fn rect(&self, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32) {
        let b = CreateSolidBrush(rgb(color));
        let prev = SelectObject(self.dc, b);
        let pen = SelectObject(self.dc, GetStockObject(NULL_PEN));
        RoundRect(self.dc, x, y, x + w + 1, y + h + 1, r * 2, r * 2);
        SelectObject(self.dc, pen);
        SelectObject(self.dc, prev);
        DeleteObject(b);
    }
    #[allow(clippy::too_many_arguments)]
    unsafe fn text(
        &self,
        t: &str,
        x: i32,
        y: i32,
        w: i32,
        size: i32,
        bold: bool,
        color: u32,
        align: u32,
    ) {
        let family = if self.english {
            "Segoe UI"
        } else {
            "Microsoft YaHei UI"
        };
        let make_font = |family: &str| {
            CreateFontW(
                -size,
                0,
                0,
                0,
                if bold { 600 } else { 400 },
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
        let mut font = make_font(family);
        let old = SelectObject(self.dc, font);
        if !self.english {
            let mut glyph = 0u16;
            GetGlyphIndicesW(self.dc, wide("中").as_ptr(), 1, &mut glyph, 1);
            if glyph == 0xffff || glyph == 0 {
                let fallback = make_font("Noto Sans CJK SC");
                SelectObject(self.dc, fallback);
                DeleteObject(font);
                font = fallback;
            }
        }
        SetTextColor(self.dc, rgb(color));
        let mut rect = RECT {
            left: x,
            top: y - 18,
            right: x + w,
            bottom: y + 18,
        };
        DrawTextW(
            self.dc,
            wide(t).as_ptr(),
            -1,
            &mut rect,
            align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(self.dc, old);
        DeleteObject(font);
    }
    unsafe fn line(&self, points: &[(i32, i32)], width: i32, color: u32) {
        let p = CreatePen(PS_SOLID, width, rgb(color));
        let old = SelectObject(self.dc, p);
        let path: Vec<_> = points.iter().map(|&(x, y)| POINT { x, y }).collect();
        Polyline(self.dc, path.as_ptr(), path.len() as i32);
        SelectObject(self.dc, old);
        DeleteObject(p);
    }
    unsafe fn icon(&self, id: usize, x: i32, y: i32, color: u32) {
        let line = |a: &[(i32, i32)]| {
            let pts: Vec<_> = a.iter().map(|&(i, j)| (i + x, j + y)).collect();
            self.line(&pts, 2, color);
        };
        match id {
            1 => {
                line(&[(-9, -4), (8, -4), (4, -8)]);
                line(&[(9, 4), (-8, 4), (-4, 8)]);
            }
            2 => {
                line(&[(0, -5), (0, 2), (-7, 2), (-7, 5)]);
                line(&[(0, 2), (7, 2), (7, 5)]);
                for (a, b) in [(0, -6), (-7, 6), (7, 6)] {
                    self.rect(x + a - 3, y + b - 3, 6, 6, 2, color);
                }
            }
            3 => {
                for (k, dx) in [-4, 4, -3].iter().enumerate() {
                    let y = y - 7 + k as i32 * 7;
                    self.rect(x - 9, y - 1, 18, 2, 1, color);
                    self.rect(x + dx - 3, y - 3, 6, 6, 3, color);
                }
            }
            4 => {
                line(&[(-9, -8), (-9, 8), (10, 8)]);
                line(&[(-5, 2), (-1, -3), (3, 0), (9, -7)]);
            }
            8 => {
                line(&[(-10, -8), (10, -8), (10, 8), (-10, 8), (-10, -8)]);
                line(&[(-4, 0), (4, 0)]);
                line(&[(0, -4), (0, 4)]);
            }
            7 => {
                line(&[
                    (0, -10),
                    (9, -6),
                    (8, 2),
                    (5, 7),
                    (0, 10),
                    (-5, 7),
                    (-8, 2),
                    (-9, -6),
                    (0, -10),
                ]);
                line(&[(-4, 0), (-1, 3), (4, -3)]);
            }
            6 => {
                line(&[(0, -8), (-8, -8), (-8, 8), (0, 8)]);
                line(&[(-2, 0), (10, 0)]);
                line(&[(5, -5), (10, 0), (5, 5)]);
            }
            _ => (),
        }
    }
    unsafe fn draw(&self, v: &View, bounds: RECT) {
        let (bg, rail, fg, sub, accent, tint, rule, hover, soft, switch) = if v.dark {
            (
                0x151b21, 0x0e141a, 0xf8f6f1, 0xb4b4be, 0x62dfcb, 0x163937, 0x2b363f, 0x272830,
                0x202b33, 0x595d69,
            )
        } else {
            (
                0xffffff, 0xf3f7f7, 0x25242b, 0x686972, 0x00796e, 0xd8f4ee, 0xe9e8e6, 0xf8f7f5,
                0xf3f2ef, 0xb2b4bf,
            )
        };
        let tr = |a, b| if v.english { b } else { a };
        let hot = |id| v.hover == id || v.pressed == id;
        self.rect(0, 0, WIDTH, HEIGHT, 0, bg);
        self.rect(0, 0, 195, HEIGHT, 0, rail);
        self.line(&[(195, 0), (195, HEIGHT)], 1, rule);
        let nav = [
            tr("切换网关", "Switch"),
            tr("网络状态", "Network"),
            tr("偏好设置", "Preferences"),
            tr("诊断", "Diagnostics"),
            tr("自动回退", "Failover"),
            tr("地址设置", "Addresses"),
        ];
        if bounds.left < 196 && bounds.top < 408 {
            self.rect(22, 29, 38, 38, 12, 0x0c9188);
            self.line(&[(30, 43), (51, 43), (45, 37)], 3, 0xffffff);
            self.line(&[(52, 53), (31, 53), (37, 59)], 3, 0xffffff);
            self.text("Gateway", 71, 40, 116, 21, true, fg, 0);
            self.text("S W I T C H", 72, 61, 110, 11, true, accent, 0);
            for (i, label) in nav.iter().enumerate() {
                let y = 124 + 52 * i as i32;
                let sel = v.tab == i;
                let action = if i >= watch::TAB { i + 3 } else { i + 1 };
                let ink = if sel {
                    accent
                } else if hot(action) {
                    fg
                } else {
                    sub
                };
                if sel || hot(action) {
                    self.rect(14, y - 22, 168, 44, 11, if sel { tint } else { rule });
                }
                self.icon(action, 39, y, ink);
                self.text(label, 63, y, 114, 15, sel, ink, 0);
            }
        }
        if bounds.left < 196 && bounds.bottom > 410 {
            self.text("IPv4", 27, 434, 100, 12, true, sub, 0);
            self.text(
                env!("CARGO_PKG_VERSION"),
                108,
                434,
                60,
                12,
                false,
                sub,
                DT_RIGHT,
            );
            let mut stats = v.stats.split('·');
            let cpu = stats
                .next()
                .unwrap_or_default()
                .trim()
                .trim_start_matches("CPU")
                .trim();
            let memory = stats.next().unwrap_or_default().trim();
            for (i, (label, value)) in [("CPU", cpu), (tr("内存", "Memory"), memory)]
                .iter()
                .enumerate()
            {
                let y = 464 + i as i32 * 25;
                self.text(label, 27, y, 66, 13, false, sub, 0);
                self.text(value, 88, y, 80, 13, false, fg, DT_RIGHT);
            }
            self.rect(24, 511, 146, 1, 0, rule);
            if !v.busy && hot(6) {
                self.rect(14, 523, 168, 42, 10, tint)
            }
            let quit_ink = if v.busy {
                switch
            } else if hot(6) {
                accent
            } else {
                sub
            };
            self.icon(6, 39, 544, quit_ink);
            self.text(
                tr("退出应用", "Quit app"),
                63,
                544,
                115,
                14,
                false,
                quit_ink,
                0,
            );
        }
        if bounds.right > 222 && bounds.top < 210 {
            landscape::draw(self.dc, v.dark);
            self.rect(249, 48, 8, 8, 4, if v.active { 0x8ff5c6 } else { 0xffcf89 });
            self.text(&v.title, 266, 52, 345, 14, true, 0xfff7ea, 0);
            self.text(&v.detail, 247, 86, 302, 26, true, 0xffffff, 0);
            self.text(&v.signal, 249, 118, 365, 14, false, 0xffeee7, 0);
            self.rect(
                248,
                145,
                112,
                37,
                19,
                if v.busy {
                    0x94abae
                } else if hot(5) {
                    0xbff5ed
                } else {
                    0xf4fffc
                },
            );
            let ring: Vec<_> = (0..=22)
                .map(|i| {
                    let t = 0.4 + i as f64 * 0.24;
                    (
                        275 + (7. * t.cos()).round() as i32,
                        163 + (7. * t.sin()).round() as i32,
                    )
                })
                .collect();
            self.line(&ring, 2, 0x154643);
            self.line(&[(276, 159), (281, 159), (281, 154)], 2, 0x154643);
            self.text(&v.refresh, 286, 163, 64, 14, true, 0x154643, DT_CENTER);
        }
        if bounds.right > 222 && bounds.bottom > 213 {
            self.text(nav[v.tab], 225, 237, 205, 20, true, fg, 0);
            self.text(
                &v.hint,
                434,
                238,
                369,
                13,
                false,
                if v.warning {
                    if v.dark {
                        0xffb387
                    } else {
                        0xb5441d
                    }
                } else {
                    sub
                },
                DT_RIGHT,
            );
            self.rect(224, 266, 580, 292, 16, rule);
            self.rect(225, 267, 578, 290, 15, bg);
            for (i, (id, label, value)) in v.rows.iter().enumerate() {
                let id = *id;
                let y = 297 + 58 * i as i32;
                if i > 0 {
                    self.line(&[(247, y - 29), (779, y - 29)], 1, rule)
                }
                let enabled = enabled(v, id);
                if id != 0 && enabled && hot(id) {
                    self.rect(228, y - 27, 572, 53, 11, hover)
                }
                let selected = v.selected == Some(id);
                let ink = if !enabled {
                    switch
                } else if selected {
                    accent
                } else {
                    fg
                };
                self.text(label, 248, y, 210, 15, selected, ink, 0);
                match id {
                    0 => self.text(value, 440, y, 338, 15, false, sub, DT_RIGHT),
                    11 | 24 | 31..=33 | 42 | 50 => {
                        let checked = v.checked.contains(&id);
                        self.text(value, 453, y, 265, 14, false, sub, DT_RIGHT);
                        self.rect(
                            737,
                            y - 12,
                            42,
                            24,
                            12,
                            if checked && enabled { 0x0c9188 } else { switch },
                        );
                        self.rect(if checked { 758 } else { 740 }, y - 9, 18, 18, 9, 0xffffff);
                    }
                    12..=14 => {
                        self.text(
                            value,
                            450,
                            y,
                            188,
                            15,
                            false,
                            if enabled { sub } else { switch },
                            DT_RIGHT,
                        );
                        self.rect(
                            660,
                            y - 17,
                            119,
                            34,
                            10,
                            if selected || (hot(id) && enabled) {
                                tint
                            } else {
                                soft
                            },
                        );
                        let text = if id != 14 && !v.has_profile {
                            tr("设置", "Set up")
                        } else if selected {
                            v.pending.unwrap_or(tr("当前配置", "Current"))
                        } else if id == 14 {
                            tr("恢复", "Restore")
                        } else {
                            tr("切换", "Switch")
                        };
                        self.text(
                            text,
                            660,
                            y,
                            119,
                            14,
                            true,
                            if !enabled {
                                switch
                            } else if selected || hot(id) {
                                accent
                            } else {
                                fg
                            },
                            DT_CENTER,
                        );
                    }
                    43 | 44 => {
                        self.rect(612, y - 17, 167, 34, 10, if hot(id) { tint } else { soft });
                        self.text(
                            value,
                            612,
                            y,
                            167,
                            14,
                            true,
                            if hot(id) { accent } else { fg },
                            DT_CENTER,
                        );
                    }
                    _ => {
                        self.text(
                            value,
                            455,
                            y,
                            299,
                            15,
                            false,
                            if hot(id) { accent } else { fg },
                            DT_RIGHT,
                        );
                        self.line(&[(767, y - 2), (772, y + 3), (777, y - 2)], 2, sub);
                    }
                }
            }
        }
        for (id, x, y, w, h) in buttons(v) {
            if v.focus == id {
                let p = CreatePen(PS_SOLID, 2, rgb(accent));
                let old = SelectObject(self.dc, p);
                let brush = SelectObject(self.dc, GetStockObject(NULL_BRUSH));
                RoundRect(self.dc, x + 2, y + 2, x + w - 2, y + h - 2, 14, 14);
                SelectObject(self.dc, brush);
                SelectObject(self.dc, old);
                DeleteObject(p);
            }
        }
    }
}
// Supersample at low DPI to keep the small line icons and type smooth.
pub unsafe fn paint(h: HWND) {
    let mut ps = zeroed();
    let dest = BeginPaint(h, &mut ps);
    let mut r = zeroed();
    GetClientRect(h, &mut r);
    if r.right > 0 && r.bottom > 0 {
        let dc = CreateCompatibleDC(dest);
        let dirty = ps.rcPaint;
        let (w, ht) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
        if w <= 0 || ht <= 0 {
            DeleteDC(dc);
            EndPaint(h, &ps);
            return;
        }
        let bounds = RECT {
            left: dirty.left * WIDTH / r.right,
            top: dirty.top * HEIGHT / r.bottom,
            right: dirty.right * WIDTH / r.right,
            bottom: dirty.bottom * HEIGHT / r.bottom,
        };
        let scale = if r.right < WIDTH * 2 { 2 } else { 1 };
        let (sw, sh) = (w * scale, ht * scale);
        let mut bits = null_mut();
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: sw,
            biHeight: -sh,
            biPlanes: 1,
            biBitCount: 32,
            ..zeroed()
        };
        let bmp = CreateDIBSection(dest, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !bmp.is_null() && !dc.is_null() {
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            SetMapMode(dc, MM_ANISOTROPIC);
            SetWindowExtEx(dc, WIDTH, HEIGHT, null_mut());
            SetViewportExtEx(dc, r.right * scale, r.bottom * scale, null_mut());
            SetViewportOrgEx(dc, -dirty.left * scale, -dirty.top * scale, null_mut());
            VIEW.with_borrow(|v| {
                Canvas {
                    dc,
                    english: v.english,
                }
                .draw(v, bounds)
            });
            GdiFlush();
            if scale == 2 {
                let px = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (sw * sh) as usize);
                let w = w as usize;
                for i in 0..ht as usize {
                    for j in 0..w {
                        let k = i * w * 4 + 2 * j;
                        let (a, b, c, d) = (px[k], px[k + 1], px[k + w * 2], px[k + w * 2 + 1]);
                        let avg = |mask| ((a & mask) + (b & mask) + (c & mask) + (d & mask)) >> 2;
                        px[i * w + j] =
                            (avg(0xff00ffu32) & 0xff00ffu32) | (avg(0xff00u32) & 0xff00u32);
                    }
                }
                info.bmiHeader.biWidth = w as i32;
                info.bmiHeader.biHeight = -ht;
            }
            SetDIBitsToDevice(
                dest,
                dirty.left,
                dirty.top,
                w as u32,
                ht as u32,
                0,
                0,
                0,
                ht as u32,
                bits,
                &info,
                DIB_RGB_COLORS,
            );
            SelectObject(dc, old);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    EndPaint(h, &ps);
}

// Draw into a memory device context without showing a window or applying a plan.
pub unsafe fn smoke() -> bool {
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
    ReleaseDC(null_mut(), screen);
    let old = SelectObject(dc, bmp);
    let ok = VIEW.with_borrow(|v| {
        let items = buttons(v);
        if v.rows.len() != 5
            || items
                .iter()
                .any(|&(_, x, y, w, h)| x < 0 || y < 0 || x + w > WIDTH || y + h > HEIGHT)
        {
            return false;
        }
        let rect = RECT {
            left: 0,
            top: 0,
            right: WIDTH,
            bottom: HEIGHT,
        };
        SetBkMode(dc, TRANSPARENT as i32);
        Canvas {
            dc,
            english: v.english,
        }
        .draw(v, rect);
        GetPixel(dc, 1, 1) != GetPixel(dc, 220, 10)
            && GetPixel(dc, 220, 10) != GetPixel(dc, 600, 64)
    });
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    ok
}

// Generate documentation from the actual renderer without querying a real adapter.
// Write plain RGB images to target/ so they never carry personal metadata.
#[cfg(test)]
#[test]
#[ignore = "optional documentation export, requires a Windows display"]
fn render_documentation() {
    let mut c = Settings::default();
    c.profiles.insert("demo".into(), EXAMPLE);
    c.watch_guid = "demo".into();
    let mut app = App::new(c, PathBuf::new());
    app.login = Login::Off;
    app.stats = "— · —".into();
    app.snapshot = Snapshot {
        list: vec![Adapter {
            guid: "demo".into(),
            name: "Ethernet".into(),
            desc: "Gigabit Ethernet".into(),
            index: 4,
            wired: true,
            up: true,
            addresses: vec![(EXAMPLE.address, EXAMPLE.prefix)],
            gateways: vec![EXAMPLE.alternate],
            dns: vec![EXAMPLE.main],
            automatic_dns: Some(false),
            ..Default::default()
        }],
        gateway: Probe::Reply(1),
        internet: Probe::Reply(12),
        outgoing: Some(EXAMPLE.address),
    };
    app.watch.last = Some(failover::Check::Healthy);
    let (w, h) = (WIDTH * 2, HEIGHT * 2);
    std::fs::create_dir_all("target").unwrap();
    for (name, tab, dark, english) in [
        ("switch", 0, true, false),
        ("light", 0, false, false),
        ("network", 1, true, false),
        ("prefs", 2, true, false),
        ("diagnostics", 3, true, false),
        ("failover", 4, true, false),
        ("english", 0, true, true),
    ] {
        app.c.english = english;
        app.c.dark = dark;
        app.tab = tab;
        app.update();
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let mut bits = null_mut();
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..zeroed()
            };
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bits.is_null() && !dc.is_null() && !bmp.is_null());
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            SetMapMode(dc, MM_ANISOTROPIC);
            SetWindowExtEx(dc, WIDTH, HEIGHT, null_mut());
            SetViewportExtEx(dc, w, h, null_mut());
            VIEW.with_borrow(|v| {
                Canvas { dc, english }.draw(
                    v,
                    RECT {
                        left: 0,
                        top: 0,
                        right: WIDTH,
                        bottom: HEIGHT,
                    },
                )
            });
            GdiFlush();
            let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
            for pixel in std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize)
                .as_chunks::<4>()
                .0
            {
                out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            std::fs::write(format!("target/{name}.ppm"), out).unwrap();
        }
    }
}
