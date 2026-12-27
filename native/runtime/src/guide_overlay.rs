//! Click-through, always-on-top graphical move guide overlay for desktop (Windows).
//!
//! Never moves the mouse or sends input. Highlights the recommended `from` and `to`
//! squares and draws a smooth anti-aliased arrow directly over the detected chessboard.

use chesspilot_core::{board::BoardGeometry, Color};

/// Parses a UCI move (`e2e4`, `e7e8q`) into `(from_col, from_row, to_col, to_row)` in
/// screen-grid coordinates matching `color` at the bottom of the board.
pub fn uci_to_grid(uci: &str, color: Color) -> Option<((usize, usize), (usize, usize))> {
    let bytes = uci.trim().as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let from = square_to_grid(bytes[0], bytes[1], color)?;
    let to = square_to_grid(bytes[2], bytes[3], color)?;
    Some((from, to))
}

fn square_to_grid(file: u8, rank: u8, color: Color) -> Option<(usize, usize)> {
    if !(b'a'..=b'h').contains(&file) || !(b'1'..=b'8').contains(&rank) {
        return None;
    }
    let f = (file - b'a') as usize;
    let r = (rank - b'1') as usize;
    Some(match color {
        Color::White => (f, 7 - r),
        Color::Black => (7 - f, r),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuideSpec {
    pub geometry: BoardGeometry,
    pub color: Color,
    pub uci: String,
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        ffi::c_void,
        mem::size_of,
        ptr::{null, null_mut},
        sync::{Mutex, OnceLock},
        thread,
    };
    use windows_sys::Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
            SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            BLENDFUNCTION, DIB_RGB_COLORS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
                PostMessageW, PostQuitMessage, RegisterClassExW, ShowWindow, TranslateMessage,
                MSG, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_DESTROY, WNDCLASSEXW,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    };

    const WM_GUIDE_UPDATE: u32 = WM_APP + 1;
    const WM_GUIDE_HIDE: u32 = WM_APP + 2;
    const WM_GUIDE_QUIT: u32 = WM_APP + 3;

    // Raw HWND stored as usize so it is Send + Sync across threads.
    struct SharedState {
        hwnd: usize,
        pending: Option<GuideSpec>,
    }

    static STATE: OnceLock<Mutex<SharedState>> = OnceLock::new();

    fn shared() -> &'static Mutex<SharedState> {
        STATE.get_or_init(|| {
            Mutex::new(SharedState {
                hwnd: 0,
                pending: None,
            })
        })
    }

    fn ensure_window() -> Option<HWND> {
        {
            let guard = shared().lock().unwrap_or_else(|e| e.into_inner());
            if guard.hwnd != 0 {
                return Some(guard.hwnd as HWND);
            }
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<Option<usize>>(1);
        let spawned = thread::Builder::new()
            .name("chessassist-guide".into())
            .spawn(move || unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let hinstance = GetModuleHandleW(null());
                let class_name: Vec<u16> = "ChessAssistGuideOverlay\0".encode_utf16().collect();
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class_name.as_ptr(),
                    hIconSm: null_mut(),
                };
                // Ignore error if already registered in this process.
                let _ = RegisterClassExW(&wc);
                let title: Vec<u16> = "ChessAssist Guide\0".encode_utf16().collect();
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null_mut(),
                );
                if hwnd.is_null() {
                    let _ = tx.send(None);
                    return;
                }
                {
                    let mut guard = shared().lock().unwrap_or_else(|e| e.into_inner());
                    guard.hwnd = hwnd as usize;
                }
                let _ = tx.send(Some(hwnd as usize));
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let mut guard = shared().lock().unwrap_or_else(|e| e.into_inner());
                guard.hwnd = 0;
            });
        if spawned.is_err() {
            return None;
        }
        rx.recv().ok().flatten().map(|raw| raw as HWND)
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_GUIDE_UPDATE => {
                let spec = shared()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pending
                    .clone();
                if let Some(spec) = spec {
                    render_guide(hwnd, &spec);
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
                0
            }
            WM_GUIDE_HIDE => {
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_GUIDE_QUIT => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn render_guide(hwnd: HWND, spec: &GuideSpec) {
        let Some((from, to)) = uci_to_grid(&spec.uci, spec.color) else {
            ShowWindow(hwnd, SW_HIDE);
            return;
        };
        let sq = spec.geometry.square_size;
        if !sq.is_finite() || sq < 8.0 {
            ShowWindow(hwnd, SW_HIDE);
            return;
        }
        let width = (sq * 8.0).ceil() as i32;
        let height = (sq * 8.0).ceil() as i32;
        if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
            ShowWindow(hwnd, SW_HIDE);
            return;
        }
        let win_x = spec.geometry.x.floor() as i32;
        let win_y = spec.geometry.y.floor() as i32;

        let mut pixels = vec![0u32; (width as usize) * (height as usize)];
        rasterize_guide(&mut pixels, width as usize, height as usize, sq, from, to);

        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(null_mut(), screen_dc);
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed(); 1],
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !bitmap.is_null() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(
                pixels.as_ptr(),
                bits as *mut u32,
                pixels.len(),
            );
            let old = SelectObject(mem_dc, bitmap);
            let dst_pt = POINT { x: win_x, y: win_y };
            let src_pt = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            // Ensure layered window is sized and positioned precisely on the detected board.
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            windows_sys::Win32::UI::WindowsAndMessaging::UpdateLayeredWindow(
                hwnd,
                screen_dc,
                &dst_pt,
                &size,
                mem_dc,
                &src_pt,
                0 as COLORREF,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
    }

    pub fn show(geometry: BoardGeometry, color: Color, uci: &str) {
        if let Some(hwnd) = ensure_window() {
            {
                let mut guard = shared().lock().unwrap_or_else(|e| e.into_inner());
                guard.pending = Some(GuideSpec {
                    geometry,
                    color,
                    uci: uci.to_string(),
                });
            }
            unsafe {
                PostMessageW(hwnd, WM_GUIDE_UPDATE, 0, 0);
            }
        }
    }

    pub fn hide() {
        let hwnd = {
            let mut guard = shared().lock().unwrap_or_else(|e| e.into_inner());
            guard.pending = None;
            guard.hwnd
        };
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_GUIDE_HIDE, 0, 0);
            }
        }
    }

    pub fn shutdown() {
        let hwnd = {
            let mut guard = shared().lock().unwrap_or_else(|e| e.into_inner());
            guard.pending = None;
            guard.hwnd
        };
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_GUIDE_QUIT, 0, 0);
            }
        }
    }
}

/// Pure-Rust premultiplied-ARGB rasterizer for the graphical move guide (square highlights +
/// smooth anti-aliased arrow). Shared with unit tests on every platform.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn rasterize_guide(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    square_size: f64,
    from: (usize, usize),
    to: (usize, usize),
) {
    // Stockfish sage highlight for source square, warm amber for destination square.
    draw_square_highlight(pixels, width, height, square_size, from, (155, 184, 131), 0.30, 0.90);
    draw_square_highlight(pixels, width, height, square_size, to, (216, 184, 106), 0.34, 0.95);

    let fx = (from.0 as f64 + 0.5) * square_size;
    let fy = (from.1 as f64 + 0.5) * square_size;
    let tx = (to.0 as f64 + 0.5) * square_size;
    let ty = (to.1 as f64 + 0.5) * square_size;
    let dx = tx - fx;
    let dy = ty - fy;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let nx = -uy;
    let ny = ux;

    let shaft_half = (square_size * 0.085).clamp(3.0, 12.0);
    let head_len = (square_size * 0.34).clamp(12.0, 44.0).min(len * 0.55);
    let head_half = (square_size * 0.22).clamp(8.0, 30.0);

    // Pull tip slightly back from destination center and start slightly past source center.
    let tip_x = tx - ux * (square_size * 0.08);
    let tip_y = ty - uy * (square_size * 0.08);
    let base_x = tip_x - ux * head_len;
    let base_y = tip_y - uy * head_len;
    let start_x = fx + ux * (square_size * 0.12);
    let start_y = fy + uy * (square_size * 0.12);

    // Dark outline behind arrow for high contrast over both light and dark squares.
    draw_arrow(
        pixels,
        width,
        height,
        (start_x, start_y),
        (base_x, base_y),
        (tip_x, tip_y),
        (nx, ny),
        shaft_half + 2.0,
        head_half + 2.5,
        (20, 26, 19),
        0.72,
    );
    // Bright sage-gold arrow body.
    draw_arrow(
        pixels,
        width,
        height,
        (start_x, start_y),
        (base_x, base_y),
        (tip_x, tip_y),
        (nx, ny),
        shaft_half,
        head_half,
        (166, 208, 126),
        0.94,
    );
}

fn draw_square_highlight(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    sq: f64,
    (col, row): (usize, usize),
    rgb: (u8, u8, u8),
    fill_alpha: f64,
    border_alpha: f64,
) {
    let x0 = ((col as f64 * sq).floor() as i32).max(0) as usize;
    let y0 = ((row as f64 * sq).floor() as i32).max(0) as usize;
    let x1 = (((col + 1) as f64 * sq).ceil() as usize).min(width);
    let y1 = (((row + 1) as f64 * sq).ceil() as usize).min(height);
    let border = (sq * 0.065).round().clamp(2.0, 6.0) as usize;
    for y in y0..y1 {
        let on_y = y - y0 < border || y1.saturating_sub(y) <= border;
        for x in x0..x1 {
            let on_x = x - x0 < border || x1.saturating_sub(x) <= border;
            let a = if on_x || on_y {
                border_alpha
            } else {
                fill_alpha
            };
            blend_pixel(&mut pixels[y * width + x], rgb, a);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_arrow(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    start: (f64, f64),
    base: (f64, f64),
    tip: (f64, f64),
    normal: (f64, f64),
    shaft_half: f64,
    head_half: f64,
    rgb: (u8, u8, u8),
    alpha: f64,
) {
    let p_left = (base.0 + normal.0 * head_half, base.1 + normal.1 * head_half);
    let p_right = (base.0 - normal.0 * head_half, base.1 - normal.1 * head_half);
    let pad = (head_half + shaft_half + 3.0).ceil();
    let min_x = start.0.min(tip.0).min(p_left.0).min(p_right.0) - pad;
    let max_x = start.0.max(tip.0).max(p_left.0).max(p_right.0) + pad;
    let min_y = start.1.min(tip.1).min(p_left.1).min(p_right.1) - pad;
    let max_y = start.1.max(tip.1).max(p_left.1).max(p_right.1) + pad;

    let x0 = (min_x.floor() as i32).max(0) as usize;
    let y0 = (min_y.floor() as i32).max(0) as usize;
    let x1 = (max_x.ceil() as usize).min(width);
    let y1 = (max_y.ceil() as usize).min(height);

    for y in y0..y1 {
        let py = y as f64 + 0.5;
        for x in x0..x1 {
            let px = x as f64 + 0.5;
            let d_shaft = sd_segment(px, py, start.0, start.1, base.0, base.1) - shaft_half;
            let d_head = sd_triangle(px, py, tip, p_left, p_right);
            let d = d_shaft.min(d_head);
            if d < 1.0 {
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    blend_pixel(&mut pixels[y * width + x], rgb, alpha * coverage);
                }
            }
        }
    }
}

fn sd_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn sd_triangle(px: f64, py: f64, p0: (f64, f64), p1: (f64, f64), p2: (f64, f64)) -> f64 {
    let e0 = (p1.0 - p0.0, p1.1 - p0.1);
    let e1 = (p2.0 - p1.0, p2.1 - p1.1);
    let e2 = (p0.0 - p2.0, p0.1 - p2.1);
    let v0 = (px - p0.0, py - p0.1);
    let v1 = (px - p1.0, py - p1.1);
    let v2 = (px - p2.0, py - p2.1);

    let d0 = sd_segment(px, py, p0.0, p0.1, p1.0, p1.1);
    let d1 = sd_segment(px, py, p1.0, p1.1, p2.0, p2.1);
    let d2 = sd_segment(px, py, p2.0, p2.1, p0.0, p0.1);
    let dist = d0.min(d1).min(d2);

    let cross = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 - a.1 * b.0;
    let orient = cross(e0, (p2.0 - p0.0, p2.1 - p0.1)).signum();
    let inside = orient * cross(e0, v0) >= 0.0
        && orient * cross(e1, v1) >= 0.0
        && orient * cross(e2, v2) >= 0.0;
    if inside {
        -dist
    } else {
        dist
    }
}

/// Alpha-over blend in premultiplied BGRA (Win32 `CreateDIBSection` little-endian `u32`).
fn blend_pixel(dst: &mut u32, rgb: (u8, u8, u8), alpha: f64) {
    let sa = alpha.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let sr = (rgb.0 as f64 / 255.0) * sa;
    let sg = (rgb.1 as f64 / 255.0) * sa;
    let sb = (rgb.2 as f64 / 255.0) * sa;

    let d = *dst;
    let da = ((d >> 24) & 0xff) as f64 / 255.0;
    let dr = ((d >> 16) & 0xff) as f64 / 255.0;
    let dg = ((d >> 8) & 0xff) as f64 / 255.0;
    let db = (d & 0xff) as f64 / 255.0;

    let inv = 1.0 - sa;
    let oa = (sa + da * inv).clamp(0.0, 1.0);
    let or = (sr + dr * inv).clamp(0.0, 1.0);
    let og = (sg + dg * inv).clamp(0.0, 1.0);
    let ob = (sb + db * inv).clamp(0.0, 1.0);

    *dst = (((oa * 255.0).round() as u32) << 24)
        | (((or * 255.0).round() as u32) << 16)
        | (((og * 255.0).round() as u32) << 8)
        | ((ob * 255.0).round() as u32);
}

#[cfg(windows)]
pub use win::{hide, shutdown, show};

#[cfg(not(windows))]
pub fn show(_geometry: BoardGeometry, _color: Color, _uci: &str) {}

#[cfg(not(windows))]
pub fn hide() {}

#[cfg(not(windows))]
pub fn shutdown() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uci_to_grid_respects_board_orientation() {
        assert_eq!(uci_to_grid("e2e4", Color::White), Some(((4, 6), (4, 4))));
        assert_eq!(uci_to_grid("e2e4", Color::Black), Some(((3, 1), (3, 3))));
        assert_eq!(uci_to_grid("e7e8q", Color::White), Some(((4, 1), (4, 0))));
        assert_eq!(uci_to_grid("bad", Color::White), None);
    }

    #[test]
    fn rasterizer_draws_highlights_and_arrow() {
        let sq = 40.0;
        let size = (sq * 8.0) as usize;
        let mut pixels = vec![0u32; size * size];
        rasterize_guide(&mut pixels, size, size, sq, (4, 6), (4, 4));
        // Source square center should be painted.
        let from_center = pixels[(6 * 40 + 20) * size + (4 * 40 + 20)];
        assert!((from_center >> 24) > 0);
        // Midpoint square center (arrow shaft) should be painted.
        let mid_center = pixels[(5 * 40 + 20) * size + (4 * 40 + 20)];
        assert!((mid_center >> 24) > 0);
        // Distant corner square (a8) should stay fully transparent.
        assert_eq!(pixels[20 * size + 20], 0);
    }
}
