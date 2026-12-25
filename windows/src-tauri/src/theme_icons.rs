use abacus_core::application::ThemeMode;
use tauri::image::Image;
use tauri::{AppHandle, Manager, WebviewWindow};

const THEME_SYSTEM_PNG: &[u8] = include_bytes!("../icons/theme-system.png");
const THEME_WARM_PNG: &[u8] = include_bytes!("../icons/theme-warm.png");
const THEME_DARK_PNG: &[u8] = include_bytes!("../icons/theme-dark.png");

/// Returns the pre-rendered 32x32 PNG bytes for the given theme's overlapping rounded-ring icon.
pub const fn theme_tray_png_bytes(theme: ThemeMode) -> &'static [u8] {
    match theme {
        ThemeMode::System => THEME_SYSTEM_PNG,
        ThemeMode::Warm => THEME_WARM_PNG,
        ThemeMode::Dark => THEME_DARK_PNG,
    }
}

/// Palette `(background, ring1, ring2)` aligned with `web/src/theme/tokens.css`.
pub const fn theme_palette(theme: ThemeMode) -> ([u8; 3], [u8; 3], [u8; 3]) {
    match theme {
        ThemeMode::System => ([0xF4, 0xF6, 0xF8], [0x2E, 0x6F, 0x56], [0x5B, 0x8E, 0x7D]),
        ThemeMode::Warm => ([0xFA, 0xF6, 0xEE], [0x2E, 0x6F, 0x56], [0xC9, 0x8A, 0x3B]),
        ThemeMode::Dark => ([0x0E, 0x14, 0x1B], [0x4F, 0xD1, 0xA5], [0x3A, 0xA3, 0x82]),
    }
}

/// Integer-only square root (`floor(sqrt(n))`) to avoid floating-point types in `src-tauri`.
const fn isqrt_i64(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Integer-only rounded-rectangle SDF scaled in `1/1000` logical units (zero floats).
const fn rounded_rect_sdf_milli(
    px: i64,
    py: i64,
    cx: i64,
    cy: i64,
    half_w: i64,
    half_h: i64,
    radius: i64,
) -> i64 {
    let dx = if px >= cx { px - cx } else { cx - px };
    let dy = if py >= cy { py - cy } else { cy - py };
    let qx = dx - (half_w - radius);
    let qy = dy - (half_h - radius);
    let ox = if qx > 0 { qx } else { 0 };
    let oy = if qy > 0 { qy } else { 0 };
    let outside = isqrt_i64(ox * ox + oy * oy);
    let max_q = if qx > qy { qx } else { qy };
    let inside = if max_q < 0 { max_q } else { 0 };
    outside + inside - radius
}

/// Renders an anti-aliased RGBA overlapping rounded-ring icon using pure integer 4x4 supersampling.
pub fn render_theme_rgba(theme: ThemeMode, size: u32) -> Vec<u8> {
    let side = size.max(1);
    let side_i = i64::from(side);
    let (bg, ring1, ring2) = theme_palette(theme);
    let mut out = vec![0_u8; (side * side * 4) as usize];
    let sub: i64 = 4;
    let denom = side_i * sub;

    for y in 0..side_i {
        for x in 0..side_i {
            let mut r_acc: i64 = 0;
            let mut g_acc: i64 = 0;
            let mut b_acc: i64 = 0;
            let mut a_acc: i64 = 0;

            for sy in 0..sub {
                let py = ((y * sub + sy) * 2 + 1) * 14_000 / denom;
                for sx in 0..sub {
                    let px = ((x * sub + sx) * 2 + 1) * 14_000 / denom;
                    let d_bg =
                        rounded_rect_sdf_milli(px, py, 14_000, 14_000, 13_000, 13_000, 6_000);
                    if d_bg <= 0 {
                        let mut cr = i64::from(bg[0]);
                        let mut cg = i64::from(bg[1]);
                        let mut cb = i64::from(bg[2]);

                        let r1_raw =
                            rounded_rect_sdf_milli(px, py, 10_500, 12_000, 6_200, 6_200, 2_800);
                        let d1 = r1_raw.abs() - 1_250;
                        if d1 <= 0 {
                            cr = i64::from(ring1[0]);
                            cg = i64::from(ring1[1]);
                            cb = i64::from(ring1[2]);
                        }

                        let r2_raw =
                            rounded_rect_sdf_milli(px, py, 17_500, 16_000, 6_200, 6_200, 2_800);
                        let d2 = r2_raw.abs() - 1_250;
                        if d2 <= 0 {
                            // 78% opacity blend over ring1/background
                            cr = (cr * 22 + i64::from(ring2[0]) * 78) / 100;
                            cg = (cg * 22 + i64::from(ring2[1]) * 78) / 100;
                            cb = (cb * 22 + i64::from(ring2[2]) * 78) / 100;
                        }

                        r_acc += cr;
                        g_acc += cg;
                        b_acc += cb;
                        a_acc += 1;
                    }
                }
            }

            let idx = ((y * side_i + x) * 4) as usize;
            if a_acc > 0 {
                out[idx] = (r_acc / a_acc) as u8;
                out[idx + 1] = (g_acc / a_acc) as u8;
                out[idx + 2] = (b_acc / a_acc) as u8;
                out[idx + 3] = ((a_acc * 255) / (sub * sub)) as u8;
            }
        }
    }

    out
}

pub fn build_theme_window_icon(theme: ThemeMode) -> Image<'static> {
    let size = 64_u32;
    let rgba = render_theme_rgba(theme, size);
    Image::new_owned(rgba, size, size)
}

pub fn apply_window_icon(window: &WebviewWindow, theme: ThemeMode) {
    let icon = build_theme_window_icon(theme);
    let _ = window.set_icon(icon);
}

pub fn apply_theme_icons(app: &AppHandle, theme: ThemeMode) {
    for label in ["main", "quick-entry"] {
        if let Some(win) = app.get_webview_window(label) {
            apply_window_icon(&win, theme);
        }
    }
}
