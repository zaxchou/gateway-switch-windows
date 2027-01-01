// Generated from Microsoft Fluent UI System Icons. See assets/icons/build.mjs
// and THIRD-PARTY.txt. The launcher, title, tray and rail share one ICO.
use super::*;
use std::cell::RefCell;

pub(super) struct Icon(pub HICON);
impl Icon {
    pub(super) unsafe fn load(px: i32) -> Self {
        Self(LoadImageW(
            GetModuleHandleW(null()),
            1 as _,
            IMAGE_ICON,
            px,
            px,
            0,
        ))
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DestroyIcon(self.0);
            }
        }
    }
}

// Each loaded icon belongs to us. LR_SHARED can return a previously cached
// resource at a different size, making the tray and title icons look blurry.
pub(super) unsafe fn window_icon(h: HWND, dpi: u32) -> Icon {
    let icon = Icon::load(GetSystemMetricsForDpi(SM_CXSMICON, dpi));
    SendMessageW(h, WM_SETICON, ICON_SMALL as usize, icon.0 as isize);
    icon
}

unsafe fn device_width(dc: HDC, x: i32, w: i32) -> i32 {
    let mut points = [POINT { x, y: 0 }, POINT { x: x + w, y: 0 }];
    LPtoDP(dc, points.as_mut_ptr(), 2);
    points[1].x - points[0].x
}

thread_local! {
    static BRAND: RefCell<(i32, Icon)> = const { RefCell::new((0, Icon(null_mut()))) };
}
pub(super) unsafe fn brand(dc: HDC, x: i32, y: i32) {
    let px = device_width(dc, x, 32);
    BRAND.with_borrow_mut(|(cached, icon)| {
        if px != *cached {
            *icon = Icon::load(px);
            *cached = px;
        }
        DrawIconEx(dc, x, y, icon.0, 32, 32, 0, null_mut(), DI_NORMAL);
    });
}

const SIZES: [usize; 7] = [20, 25, 30, 35, 40, 50, 60];
pub(super) const EXTERNAL: usize = 10;
pub(super) const STAR: usize = 11;
const GLYPHS: usize = 11;
static MASKS: &[u8; 119350] = include_bytes!("../../assets/icons/glyphs.a8");

fn mask(id: usize, px: i32) -> (usize, &'static [u8]) {
    let n = *SIZES
        .iter()
        .min_by_key(|&&n| px.abs_diff(n as i32))
        .unwrap();
    let offset = SIZES
        .iter()
        .take_while(|&&s| s < n)
        .map(|s| GLYPHS * s * s)
        .sum::<usize>()
        + (id - 1) * n * n;
    (n, &MASKS[offset..offset + n * n])
}

// Use the exact physical coverage mask at common Windows scaling settings.
// All these controls have solid fills. Blend directly into a short-lived
// top-down DIB, with no persistent bitmap handles or run-time SVG engine.
pub(super) unsafe fn glyph(dc: HDC, id: usize, cx: i32, cy: i32, fg: u32, bg: u32) {
    let (x, y) = (cx - 10, cy - 10);
    let rect = RECT {
        left: x,
        top: y,
        right: x + 20,
        bottom: y + 20,
    };
    if RectVisible(dc, &rect) == 0 {
        return;
    }
    let (n, alpha) = mask(id, device_width(dc, x, 20));
    let mut pixels = [0u32; 60 * 60];
    for (pixel, &a) in pixels.iter_mut().zip(alpha) {
        let a = u32::from(a);
        let channel = |shift: u32| {
            let f = (fg >> shift) & 255;
            let b = (bg >> shift) & 255;
            ((a * f + (255 - a) * b + 127) / 255) << shift
        };
        *pixel = channel(16) | channel(8) | channel(0);
    }
    let n = n as i32;
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: n,
        biHeight: -n,
        biPlanes: 1,
        biBitCount: 32,
        ..zeroed()
    };
    StretchDIBits(
        dc,
        x,
        y,
        20,
        20,
        0,
        0,
        n,
        n,
        pixels.as_ptr().cast(),
        &info,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fluent_coverage_at_each_scale() {
        for px in SIZES {
            for id in 1..=GLYPHS {
                let (n, data) = mask(id, px as i32);
                assert_eq!(n, px);
                assert!(data.contains(&0) && data.iter().any(|&a| a > 220));
                assert!(data.iter().any(|&a| a > 35 && a < 205));
                if id == 5 {
                    assert_eq!(data[n / 2 * n + n / 2], 0);
                    assert!(data[n / 2 * n..n / 2 * n + n / 2].iter().any(|&a| a > 200));
                }
            }
        }
    }
    #[test]
    fn embedded_icon_has_native_small_and_large_frames() {
        unsafe {
            for px in [
                16, 20, 24, 28, 32, 36, 40, 48, 56, 60, 64, 72, 80, 96, 128, 256,
            ] {
                let icon = Icon::load(px);
                let mut info = zeroed();
                assert_ne!(GetIconInfo(icon.0, &mut info), 0, "icon size {px}");
                assert_eq!(info.xHotspot * 2, px as u32);
                DeleteObject(info.hbmMask);
                DeleteObject(info.hbmColor);
            }
        }
    }
}
