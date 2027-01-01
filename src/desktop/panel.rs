use super::*;
use std::cell::RefCell;
use windows_sys::Win32::{Graphics::Gdi::*, UI::Input::KeyboardAndMouse::GetKeyState};
pub const WIDTH: i32 = 792;
pub const HEIGHT: i32 = 504;
pub const ACT: u32 = WM_APP + 7;
const REFRESH: (i32, i32, i32, i32) = (678, 22, 90, 32);
const NAV: [usize; 7] = [1, 2, 7, 4, 8, 3, 9];
const QUIT_Y: i32 = 472;
const LEFT: i32 = 208;
const RIGHT: i32 = WIDTH - 24;
const ROW_H: i32 = 52;
const STAR_X: i32 = RIGHT - 158;
const PROJECT_WIDTH: i32 = 126;
const PROJECT_X: i32 = STAR_X - PROJECT_WIDTH - 10;
const ROW_TOP: i32 = 206;
const GROUP_GAP: i32 = 10;
const STATS_Y: i32 = 380;
fn nav_y(i: usize) -> i32 {
    84 + i as i32 * 41 + if i >= 4 { 12 } else { 0 }
}
fn split_at(tab: usize) -> usize {
    match tab {
        0 | 3 | updates::TAB => 2,
        1 => 4,
        _ => 3,
    }
}
fn row_y(tab: usize, i: usize) -> i32 {
    ROW_TOP + ROW_H * i as i32 + if i >= split_at(tab) { GROUP_GAP } else { 0 }
}
pub(super) unsafe fn invalidate_stats(h: HWND) {
    invalidate(h, 12, STATS_Y - 15, 158, 56)
}
#[derive(Debug, PartialEq)]
pub(super) enum Repaint {
    None,
    Ping,
    Page,
}

#[derive(Default, PartialEq)]
pub struct View {
    pub dark: bool,
    pub english: bool,
    pub tab: usize,
    pub title: String,
    pub updated: String,
    pub detail: String,
    pub active: bool,
    pub addresses: [String; 2],
    pub refresh: String,
    pub pings: [Probe; 2],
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
impl View {
    // Compare the old fields in place. Both strings and row data move into
    // the new view without an extra copy of the previous snapshot.
    pub(super) fn replace(&mut self, next: View) -> Repaint {
        let ping_changed = self.pings != next.pings;
        self.pings = next.pings;
        if *self != next {
            *self = next;
            Repaint::Page
        } else if ping_changed {
            Repaint::Ping
        } else {
            Repaint::None
        }
    }
}

#[test]
fn repaint_only_the_changed_content() {
    let mut view = View::default();
    assert_eq!(view.replace(View::default()), Repaint::None);
    let new = View {
        pings: [Probe::Reply(5), Probe::NoReply],
        ..Default::default()
    };
    assert_eq!(view.replace(new), Repaint::Ping);
    assert_eq!(view.pings[1], Probe::NoReply);
    let next = View {
        hint: "Offline".into(),
        pings: view.pings,
        ..Default::default()
    };
    assert_eq!(view.replace(next), Repaint::Page);
    assert_eq!(view.hint, "Offline");
}
pub(super) unsafe fn invalidate_ping(h: HWND) {
    invalidate(h, LEFT + 324, 106, RIGHT - LEFT - 324, 36)
}
thread_local! {pub static VIEW:RefCell<View>=RefCell::default();}
fn enabled(v: &View, id: usize) -> bool {
    action_enabled(id, v.busy, v.available)
}
// Mouse movement and partial repaints can scan targets without allocating.
fn buttons(v: &View) -> impl Iterator<Item = (usize, i32, i32, i32, i32)> + '_ {
    let nav = NAV
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, 8, nav_y(i) - 19, 168, 38));
    let (x, y, w, h) = REFRESH;
    let rows = v.rows.iter().enumerate().flat_map(|(i, (id, _, _))| {
        let y = row_y(v.tab, i);
        if *id == updates::PROJECT {
            [
                (updates::PROJECT, PROJECT_X, y + 9, PROJECT_WIDTH, 34),
                (updates::STAR, STAR_X, y + 9, 142, 34),
            ]
        } else if *id == 33 {
            [
                (33, RIGHT - 210, y + 9, 97, 34),
                (35, RIGHT - 113, y + 9, 97, 34),
            ]
        } else {
            [(*id, LEFT, y, RIGHT - LEFT, ROW_H), (0, 0, 0, 0, 0)]
        }
    });
    nav.chain([(5, x, y, w, h)])
        .chain(rows)
        .chain([(6, 8, QUIT_Y - 18, 168, 36)])
        .filter(|&(id, ..)| id != 0 && enabled(v, id))
}
#[test]
fn about_links_have_separate_targets_and_leave_update_controls_in_order() {
    let mut app = App::new(Settings::default(), PathBuf::new());
    app.tab = updates::TAB;
    for english in [false, true] {
        app.c.english = english;
        app.update();
        VIEW.with_borrow(|v| {
            let ids: Vec<_> = buttons(v).map(|b| b.0).collect();
            assert_eq!(
                &ids[NAV.len() + 1..],
                &[updates::PROJECT, updates::STAR, 60, 61, 62, 63, 6]
            );
            assert_eq!(v.rows[0].2, crate::update::CURRENT);
        });
        assert_eq!(hit(PROJECT_X + 48, 232), updates::PROJECT);
        assert_eq!(hit(STAR_X + 70, 232), updates::STAR);
        assert_eq!(hit(STAR_X - 5, 232), 0);
        assert_eq!(hit(240, 232), 0);
        assert_eq!(hit(700, 284), 60);
    }
    app.tab = 2;
    app.update();
    assert_eq!(hit(STAR_X + 70, 232), 30);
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
    if let Some((_, x, y, w, ht)) = buttons(v).find(|b| b.0 == id) {
        invalidate(h, x - 2, y - 2, w + 4, ht + 4);
    }
}
pub fn hit(x: i32, y: i32) -> usize {
    VIEW.with_borrow(|v| {
        buttons(v)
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
        match k {
            0x7b => {
                PostMessageW(h, ACT, 9, 1);
            } // F12: About & updates
            0x74 if enabled(v, 5) => {
                PostMessageW(h, ACT, 5, 1);
            } // F5
            9 | 37..=40 => {
                let items: Vec<_> = buttons(v).collect();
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
        buttons(v)
            .find(|b| b.0 == action)
            .map_or(POINT { x: 32, y: 100 }, |(_, x, y, w, h)| POINT {
                x: x + w - 8,
                y: y + h - 4,
            })
    })
}
// Keep GDI resources local to a single paint, including during a DPI change.
type FontKey = (bool, i32, bool);
struct Canvas {
    dc: HDC,
    english: bool,
    fonts: RefCell<Vec<(FontKey, HFONT)>>,
}
impl Drop for Canvas {
    fn drop(&mut self) {
        for &(_, font) in self.fonts.get_mut().iter() {
            unsafe {
                DeleteObject(font);
            }
        }
    }
}
pub(super) fn rgb(c: u32) -> u32 {
    (c & 255) << 16 | c & 0xff00 | c >> 16
}
impl Canvas {
    fn new(dc: HDC, english: bool) -> Self {
        Self {
            dc,
            english,
            fonts: RefCell::new(Vec::with_capacity(12)),
        }
    }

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
        let latin = self.english || t.is_ascii();
        let key = (latin, size, bold);
        let mut fonts = self.fonts.borrow_mut();
        let font = if let Some((_, font)) = fonts.iter().find(|(k, _)| *k == key) {
            *font
        } else {
            let family = if latin {
                windows_sys::w!("Segoe UI")
            } else {
                windows_sys::w!("Microsoft YaHei UI")
            };
            let make_font = |family| {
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
                    family,
                )
            };
            let mut font = make_font(family);
            if !latin && !font.is_null() {
                let old = SelectObject(self.dc, font);
                let mut glyph = 0u16;
                GetGlyphIndicesW(
                    self.dc,
                    windows_sys::w!("中"),
                    1,
                    &mut glyph,
                    GGI_MARK_NONEXISTING_GLYPHS,
                );
                SelectObject(self.dc, old);
                if glyph == 0xffff || glyph == 0 {
                    let fallback = make_font(windows_sys::w!("Noto Sans CJK SC"));
                    if !fallback.is_null() {
                        DeleteObject(font);
                        font = fallback;
                    }
                }
            }
            if font.is_null() {
                return;
            }
            fonts.push((key, font));
            font
        };
        let old = SelectObject(self.dc, font);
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
    }
    unsafe fn line<const N: usize>(&self, points: &[(i32, i32); N], width: i32, color: u32) {
        let p = CreatePen(PS_SOLID, width, rgb(color));
        let old = SelectObject(self.dc, p);
        let path = points.map(|(x, y)| POINT { x, y });
        Polyline(self.dc, path.as_ptr(), N as i32);
        SelectObject(self.dc, old);
        DeleteObject(p);
    }
    unsafe fn draw(&self, v: &View, bounds: RECT) {
        let tr = |zh, en| if v.english { en } else { zh };
        let hot = |id| v.hover == id || v.pressed == id;
        let ink = |dark, light| if v.dark { dark } else { light };
        let bg = ink(0x202020, 0xf3f3f3);
        let rail = ink(0x1c1c1c, 0xededed);
        let surface = ink(0x2b2b2b, 0xfdfdfd);
        let text = ink(0xf5f5f5, 0x191919);
        let sub = ink(0xbdbdbd, 0x606060);
        let dim = ink(0x868686, 0x858585);
        let accent = ink(0x60cdff, 0x0067c0);
        let rule = ink(0x414141, 0xe1e1e1);
        let border = ink(0x151515, 0xdddddd);
        let hover = ink(0x333333, 0xf6f6f6);
        let warn = ink(0xffbd76, 0xa54200);
        let action = |id, x, y, w| {
            let down = v.pressed == id;
            self.rect(x, y - 16, w, 32, 5, ink(0x232323, 0xcfcfcf));
            let fill = if down {
                ink(0x303030, 0xe9e9e9)
            } else if hot(id) {
                ink(0x434343, 0xf7f7f7)
            } else {
                ink(0x393939, 0xffffff)
            };
            self.rect(x + 1, y - 15, w - 2, 30, 4, fill);
            if !down {
                self.rect(x + 4, y - 15, w - 8, 1, 0, ink(0x515151, 0xffffff))
            }
            fill
        };
        let card = |y, h| {
            self.rect(LEFT, y, RIGHT - LEFT, h, 8, border);
            self.rect(LEFT + 1, y + 1, RIGHT - LEFT - 2, h - 2, 7, surface);
        };
        self.rect(0, 0, WIDTH, HEIGHT, 0, bg);
        self.rect(0, 0, 184, HEIGHT, 0, rail);
        self.line(&[(184, 0), (184, HEIGHT)], 1, ink(0x303030, 0xdedede));
        let tab_names = [
            tr("切换网关", "Switch"),
            tr("网络状态", "Network"),
            tr("偏好设置", "Preferences"),
            tr("诊断", "Diagnostics"),
            tr("自动回退", "Failover"),
            tr("地址设置", "Addresses"),
            tr("关于与更新", "About & updates"),
        ];
        if bounds.left < 184 && bounds.top < 365 {
            if bounds.top < 54 && bounds.left < 48 && bounds.bottom > 22 {
                icons::brand(self.dc, 16, 22);
            }
            self.text("Gateway Switch", 54, 38, 126, 15, true, text, 0);
            for (i, id) in NAV.into_iter().enumerate() {
                let y = nav_y(i);
                let tab = if id >= 7 { id - 3 } else { id - 1 };
                let selected = v.tab == tab;
                let tile = if selected {
                    ink(0x343434, 0xdedede)
                } else if hot(id) {
                    ink(0x292929, 0xe5e5e5)
                } else {
                    rail
                };
                if selected || hot(id) {
                    self.rect(8, y - 19, 168, 38, 5, tile);
                }
                if selected {
                    self.rect(8, y - 9, 3, 18, 2, accent);
                }
                let color = if enabled(v, id) { text } else { dim };
                icons::glyph(
                    self.dc,
                    id,
                    30,
                    y,
                    if selected {
                        accent
                    } else if hot(id) {
                        color
                    } else {
                        sub
                    },
                    tile,
                );
                self.text(tab_names[tab], 53, y, 118, 14, selected, color, 0);
            }
            let divider = (nav_y(3) + nav_y(4)) / 2;
            self.line(&[(19, divider), (164, divider)], 1, rule);
        }
        if bounds.left < 184 && bounds.bottom > 350 {
            let mut stats = v.stats.split('·');
            let cpu = stats
                .next()
                .unwrap_or_default()
                .trim()
                .trim_start_matches("CPU")
                .trim();
            let memory = stats.next().unwrap_or_default().trim();
            for (i, (name, value)) in [
                ("CPU", cpu),
                (tr("内存", "Memory"), memory),
                (
                    tr("版本", "Version"),
                    concat!("v", env!("CARGO_PKG_VERSION")),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let y = STATS_Y + i as i32 * 24;
                self.text(name, 20, y, 63, 12, false, sub, 0);
                self.text(value, 82, y, 81, 12, false, sub, DT_RIGHT);
            }
            self.line(&[(19, 448), (164, 448)], 1, rule);
            let tile = if !v.busy && hot(6) {
                ink(0x333333, 0xdedede)
            } else {
                rail
            };
            if tile != rail {
                self.rect(8, QUIT_Y - 18, 168, 36, 5, tile);
            }
            let color = if v.busy { dim } else { text };
            icons::glyph(self.dc, 6, 30, QUIT_Y, if v.busy { dim } else { sub }, tile);
            self.text(
                tr("退出应用", "Quit app"),
                53,
                QUIT_Y,
                116,
                14,
                false,
                color,
                0,
            );
        }
        if bounds.right > LEFT && bounds.top < 155 {
            let (x, y, w, h) = REFRESH;
            let cy = y + h / 2;
            self.rect(
                LEFT,
                cy - 5,
                10,
                10,
                5,
                if v.active {
                    ink(0x6ccb5f, 0x0e7a0d)
                } else {
                    dim
                },
            );
            self.text(&v.detail, LEFT + 21, cy, 242, 23, true, text, 0);
            let status = |label: &str, y, size| {
                self.text(
                    label,
                    LEFT + 268,
                    y,
                    x - LEFT - 282,
                    size,
                    false,
                    sub,
                    DT_RIGHT,
                );
            };
            if v.updated.is_empty() {
                status(&v.title, cy, 13);
            } else {
                status(&v.title, cy - 9, 13);
                status(&v.updated, cy + 10, 12);
            }
            let fill = action(5, x, cy, w);
            let refresh_ink = if v.busy { dim } else { text };
            let label = if v.english {
                50
            } else {
                v.refresh.chars().count() as i32 * 13 + 2
            };
            let start = x + (w - label - 24) / 2;
            icons::glyph(self.dc, 5, start + 10, cy, refresh_ink, fill);
            self.text(
                &v.refresh,
                start + 24,
                cy,
                label,
                13,
                false,
                refresh_ink,
                DT_CENTER,
            );

            card(72, 76);
            let metrics = [
                (LEFT, 162, tr("本机 IPv4", "Local IPv4")),
                (LEFT + 162, 162, tr("默认网关", "Default gateway")),
                (LEFT + 324, 118, tr("网关 Ping", "Gateway ping")),
                (LEFT + 442, 118, tr("外网 Ping", "Internet ping")),
            ];
            for (i, (left, width, label)) in metrics.into_iter().enumerate() {
                if i > 0 {
                    self.line(&[(left, 89), (left, 131)], 1, rule);
                }
                self.text(label, left + 15, 94, width - 20, 13, false, sub, 0);
                if i < 2 {
                    self.text(
                        &v.addresses[i],
                        left + 15,
                        121,
                        width - 20,
                        16,
                        true,
                        text,
                        0,
                    );
                } else {
                    let p = v.pings[i - 2];
                    let color = match p {
                        Probe::NoReply => warn,
                        Probe::Skipped => dim,
                        _ => text,
                    };
                    self.text(
                        &p.label(v.english),
                        left + 15,
                        121,
                        width - 20,
                        17,
                        true,
                        color,
                        0,
                    );
                }
            }
        }
        if bounds.right > LEFT && bounds.bottom > 155 {
            self.text(tab_names[v.tab], LEFT, 179, 190, 19, true, text, 0);
            self.text(
                &v.hint,
                LEFT + 195,
                180,
                RIGHT - LEFT - 195,
                13,
                false,
                if v.warning { warn } else { sub },
                DT_RIGHT,
            );
            let split = split_at(v.tab);
            card(ROW_TOP, ROW_H * split as i32);
            card(row_y(v.tab, split), ROW_H * (5 - split) as i32);
            for (i, (id, label, value)) in v.rows.iter().enumerate() {
                let id = *id;
                let y = row_y(v.tab, i) + ROW_H / 2;
                let enabled = enabled(v, id);
                let selected = v.selected == Some(id);
                let color = if enabled { text } else { dim };
                if i != 0 && i != split {
                    self.line(
                        &[(LEFT + 1, y - ROW_H / 2), (RIGHT - 1, y - ROW_H / 2)],
                        1,
                        rule,
                    );
                }
                if id == updates::PROJECT {
                    icons::brand(self.dc, LEFT + 16, y - 16);
                    self.text(label, LEFT + 58, y - 9, 226, 15, true, text, 0);
                    self.text(value, LEFT + 58, y + 10, 226, 12, false, sub, 0);

                    let link = if hot(id) { hover } else { surface };
                    self.rect(PROJECT_X, y - 17, PROJECT_WIDTH, 34, 5, link);
                    self.text(
                        tr("GitHub 主页", "GitHub repo"),
                        PROJECT_X + 10,
                        y,
                        84,
                        14,
                        false,
                        accent,
                        DT_CENTER,
                    );
                    icons::glyph(self.dc, icons::EXTERNAL, PROJECT_X + 105, y, accent, link);

                    let tint = if v.pressed == updates::STAR {
                        ink(0x1c3c50, 0xc8e3fa)
                    } else if hot(updates::STAR) {
                        ink(0x284d65, 0xd6ebff)
                    } else {
                        ink(0x233e50, 0xe5f2ff)
                    };
                    self.rect(STAR_X, y - 17, 142, 34, 5, tint);
                    icons::glyph(self.dc, icons::STAR, STAR_X + 20, y, accent, tint);
                    self.text(
                        tr("给项目点 Star", "Star on GitHub"),
                        STAR_X + 32,
                        y,
                        102,
                        13,
                        true,
                        accent,
                        DT_CENTER,
                    );
                    continue;
                }
                if id != 0 && id != 33 && enabled && hot(id) {
                    self.rect(
                        LEFT + 2,
                        y - ROW_H / 2 + 2,
                        RIGHT - LEFT - 4,
                        ROW_H - 4,
                        5,
                        hover,
                    );
                }
                if matches!(id, 50 | 52) {
                    self.text(label, LEFT + 16, y - 10, 248, 14, false, color, 0);
                    let note = match (id, v.checked.contains(&50)) {
                        (50, true) => tr(
                            "连续 3 次失败且主路由可用",
                            "3 failures and main router available",
                        ),
                        (50, false) => tr("开启时需管理员权限", "Requires administrator access"),
                        (_, true) => {
                            tr("旁路连续 3 轮联网成功", "3 successful checks via alternate")
                        }
                        _ => tr("请先开启自动回退", "Enable failover first"),
                    };
                    self.text(note, LEFT + 16, y + 10, 255, 12, false, sub, 0);
                } else {
                    self.text(label, LEFT + 16, y, 195, 14, selected, color, 0);
                }
                match id {
                    0 => self.text(
                        value,
                        LEFT + 214,
                        y,
                        RIGHT - LEFT - 230,
                        14,
                        false,
                        if v.tab == 3 { text } else { sub },
                        DT_RIGHT,
                    ),
                    33 => {
                        let x = RIGHT - 210;
                        self.rect(x, y - 17, 194, 34, 6, ink(0x202020, 0xeaeaea));
                        for (id, x, name, active) in [
                            (33, x, tr("浅色", "Light"), !v.dark),
                            (35, x + 97, tr("深色", "Dark"), v.dark),
                        ] {
                            if active || hot(id) {
                                self.rect(
                                    x + 2,
                                    y - 15,
                                    93,
                                    30,
                                    5,
                                    if active {
                                        ink(0x404040, 0xffffff)
                                    } else {
                                        hover
                                    },
                                );
                            }
                            self.text(
                                name,
                                x,
                                y,
                                97,
                                14,
                                active,
                                if active { accent } else { sub },
                                DT_CENTER,
                            );
                            if active {
                                self.rect(x + 36, y + 12, 25, 2, 1, accent);
                            }
                        }
                    }
                    11 | 24 | 31..=32 | 42 | 50 | 52 | 61..=63 => {
                        let gateway = matches!(id, 50 | 52);
                        let x = LEFT + if gateway { 270 } else { 212 };
                        self.text(
                            value,
                            x,
                            y,
                            RIGHT - x - 74,
                            if gateway { 14 } else { 13 },
                            false,
                            if gateway && enabled { text } else { sub },
                            DT_RIGHT,
                        );
                        let x = RIGHT - 56;
                        let on = v.checked.contains(&id);
                        if on {
                            self.rect(x, y - 10, 40, 20, 10, if enabled { accent } else { dim });
                        } else {
                            self.rect(x, y - 10, 40, 20, 10, sub);
                            self.rect(
                                x + 1,
                                y - 9,
                                38,
                                18,
                                9,
                                if hot(id) { hover } else { surface },
                            );
                        }
                        self.rect(
                            x + if on { 24 } else { 4 },
                            y - 6,
                            12,
                            12,
                            6,
                            if on { ink(0x111111, 0xffffff) } else { sub },
                        );
                    }
                    12..=14 => {
                        self.text(
                            value,
                            429,
                            y,
                            189,
                            14,
                            false,
                            if enabled { sub } else { dim },
                            DT_RIGHT,
                        );
                        if selected && v.pending.is_none() {
                            self.line(&[(656, y), (660, y + 4), (668, y - 5)], 2, accent);
                            self.text(tr("当前配置", "Current"), 677, y, 75, 14, true, accent, 0);
                        } else {
                            let caption = if id != 14 && !v.has_profile {
                                tr("设置", "Set up")
                            } else if selected {
                                v.pending.unwrap_or_default()
                            } else if id == 14 {
                                tr("恢复", "Restore")
                            } else {
                                tr("切换", "Switch")
                            };
                            action(id, 640, y, 112);
                            self.text(
                                caption,
                                640,
                                y,
                                112,
                                14,
                                false,
                                if enabled && selected { accent } else { color },
                                DT_CENTER,
                            );
                        }
                    }
                    43 | 44 | 60 => {
                        action(id, 610, y, 142);
                        self.text(value, 610, y, 142, 14, false, color, DT_CENTER);
                    }
                    _ => {
                        self.text(value, 422, y, 304, 14, false, color, DT_RIGHT);
                        self.line(&[(739, y - 2), (744, y + 3), (749, y - 2)], 2, sub);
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
// Rasterize just the dirty rectangle at the monitor's physical resolution.
// Use a short-lived DIB section, so pixel pages can be unmapped at the end
// of paint instead of being retained in a graphics allocator's heap.
pub unsafe fn paint(h: HWND) {
    let mut ps = zeroed();
    let dest = BeginPaint(h, &mut ps);
    let mut r = zeroed();
    GetClientRect(h, &mut r);
    let dirty = ps.rcPaint;
    let (w, ht) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
    if !dest.is_null() && w > 0 && ht > 0 && r.right > 0 && r.bottom > 0 && foreground(h) {
        let bounds = RECT {
            left: dirty.left * WIDTH / r.right,
            top: dirty.top * HEIGHT / r.bottom,
            right: (dirty.right * WIDTH + r.right - 1) / r.right,
            bottom: (dirty.bottom * HEIGHT + r.bottom - 1) / r.bottom,
        };
        let buffer = CreateCompatibleDC(dest);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -ht,
            biPlanes: 1,
            biBitCount: 32,
            ..zeroed()
        };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dest, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let buffered = !buffer.is_null() && !bmp.is_null() && !bits.is_null();
        let dc = if buffered { buffer } else { dest };
        let old = if buffered {
            SelectObject(dc, bmp)
        } else {
            null_mut()
        };
        let saved = SaveDC(dc);
        SetBkMode(dc, TRANSPARENT as i32);
        SetMapMode(dc, MM_ANISOTROPIC);
        SetWindowExtEx(dc, WIDTH, HEIGHT, null_mut());
        SetViewportExtEx(dc, r.right, r.bottom, null_mut());
        if buffered {
            SetViewportOrgEx(dc, -dirty.left, -dirty.top, null_mut());
        }
        VIEW.with_borrow(|v| Canvas::new(dc, v.english).draw(v, bounds));
        RestoreDC(dc, saved);
        if buffered {
            GdiFlush();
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
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !buffer.is_null() {
            DeleteDC(buffer);
        }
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
        if v.rows.len() != 5
            || buttons(v).any(|(_, x, y, w, h)| x < 0 || y < 0 || x + w > WIDTH || y + h > HEIGHT)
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
        Canvas::new(dc, v.english).draw(v, rect);
        GetPixel(dc, 1, 1) != GetPixel(dc, 220, 10)
            && GetPixel(dc, 220, 10) != GetPixel(dc, 600, 80)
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
    c.auto_return = true;
    let mut app = App::new(c, PathBuf::new());
    app.login = Login::Admin;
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
    // Sample data for the documentation renderer only.
    for (sample, (local, external)) in app.history.iter_mut().zip([
        (1, 18),
        (1, 15),
        (2, 20),
        (2, 17),
        (3, 15),
        (1, 16),
        (2, 23),
        (4, 27),
        (1, 14),
        (1, 12),
        (3, 18),
        (2, 14),
        (2, 18),
        (1, 13),
        (2, 15),
        (1, 12),
    ]) {
        *sample = [Probe::Reply(local), Probe::Reply(external)]
    }
    app.watch.last = Some(failover::Check::Healthy);
    let scale = std::env::var("GWS_DOC_SCALE")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(200);
    assert!(matches!(scale, 100 | 125 | 150 | 175 | 200 | 250 | 300));
    let (w, h) = (WIDTH * scale / 100, HEIGHT * scale / 100);
    std::fs::create_dir_all("target").unwrap();
    for (name, tab, dark, english) in [
        ("switch", 0, true, false),
        ("light", 0, false, false),
        ("network", 1, true, false),
        ("prefs", 2, true, false),
        ("updates", updates::TAB, true, false),
        ("about-light", updates::TAB, false, false),
        ("about-en", updates::TAB, false, true),
        ("diagnostics", 3, true, false),
        ("failover", 4, true, false),
        ("failover-light", 4, false, false),
        ("prefs-light", 2, false, false),
        ("failover-en", 4, false, true),
        ("english", 0, true, true),
        ("timeout-en", 3, false, true),
        ("timeout-zh", 3, true, false),
    ] {
        app.c.english = english;
        app.c.dark = dark;
        app.tab = tab;
        if name.starts_with("timeout-") {
            app.snapshot.gateway = Probe::Reply(0);
            app.snapshot.internet = Probe::NoReply;
            app.history[HISTORY_LEN - 1] = [app.snapshot.gateway, app.snapshot.internet];
            app.c.auto_refresh = false;
            app.ping_at = "12:34:56".into();
        }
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
                Canvas::new(dc, english).draw(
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
