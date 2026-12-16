use std::f32::consts::TAU;

use usage_core::{NotificationSeverity, TaskbarMetrics};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO, WM_USER,
};

pub const WM_TRAY_CALLBACK: u32 = WM_USER + 101;
const TRAY_UID: u32 = 1;

pub struct SystemTrayIcon {
    owner_hwnd: HWND,
    hicon: Option<HICON>,
    installed: bool,
}

impl SystemTrayIcon {
    pub fn new(owner_hwnd: HWND, metrics: &TaskbarMetrics) -> Self {
        let mut tray = Self {
            owner_hwnd,
            hicon: None,
            installed: false,
        };
        tray.install_or_update(metrics);
        tray
    }

    pub fn install_or_update(&mut self, metrics: &TaskbarMetrics) {
        let new_icon = render_star_ring_hicon(
            metrics.primary_fraction as f32,
            metrics.top_level.dark_rgb_hex(),
            metrics.running_agents > 0,
        );

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.owner_hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_TIP | NIF_ICON,
            uCallbackMessage: WM_TRAY_CALLBACK,
            ..Default::default()
        };

        if let Some(icon) = new_icon {
            nid.hIcon = icon;
        } else if let Some(prev) = self.hicon {
            nid.hIcon = prev;
        }

        write_wide_buf(&mut nid.szTip, &metrics.tooltip);

        unsafe {
            let ok = if self.installed {
                Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
            } else {
                Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
            };
            if !ok && self.installed {
                // Explorer may have restarted; try re-adding cleanly.
                self.installed = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            } else if ok {
                self.installed = true;
            }
        }

        if let Some(icon) = new_icon {
            if let Some(old) = self.hicon.replace(icon) {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    pub fn reinstall(&mut self, metrics: &TaskbarMetrics) {
        self.installed = false;
        self.install_or_update(metrics);
    }

    /// Displays a native Windows Toast / Action Center notification anchored to this tray icon.
    /// Works identically for unpackaged portable `.exe` and installed MSI/NSIS builds.
    pub fn show_notification(&self, title: &str, body: &str, severity: NotificationSeverity) {
        if !self.installed {
            return;
        }
        let info_flags = match severity {
            NotificationSeverity::Info => NIIF_INFO,
            NotificationSeverity::Warning => NIIF_WARNING,
            NotificationSeverity::Critical => NIIF_ERROR,
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.owner_hwnd,
            uID: TRAY_UID,
            uFlags: NIF_INFO,
            dwInfoFlags: info_flags,
            ..Default::default()
        };
        write_wide_buf(&mut nid.szInfoTitle, title);
        write_wide_buf(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if self.installed {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.owner_hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.installed = false;
        }
        if let Some(old) = self.hicon.take() {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }
}

impl Drop for SystemTrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

fn write_wide_buf(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let max_len = dst.len().saturating_sub(1);
    for (slot, ch) in dst.iter_mut().take(max_len).zip(text.encode_utf16()) {
        *slot = ch;
    }
}

/// Renders a crisp 32x32 anti-aliased RGBA `HICON` with a subtle dark disc,
/// a quota progress ring, the 4-point Antigravity Blue star, and an active agent dot.
fn render_star_ring_hicon(fraction: f32, ring_hex: u32, has_active_agents: bool) -> Option<HICON> {
    const SIZE: i32 = 32;
    let ring_r = ((ring_hex >> 16) & 0xFF) as f32;
    let ring_g = ((ring_hex >> 8) & 0xFF) as f32;
    let ring_b = (ring_hex & 0xFF) as f32;

    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    let center = (SIZE as f32) * 0.5;
    let clamped_frac = fraction.clamp(0.0, 1.0);

    for py in 0..SIZE {
        for px in 0..SIZE {
            let fx = (px as f32) + 0.5 - center;
            let fy = (py as f32) + 0.5 - center;
            let dist = (fx * fx + fy * fy).sqrt();

            let mut out_r = 0.0f32;
            let mut out_g = 0.0f32;
            let mut out_b = 0.0f32;
            let mut out_a = 0.0f32;

            // 1. Subtle circular dark backdrop
            let bg_cov = smoothstep(15.2, 14.1, dist);
            if bg_cov > 0.0 {
                blend_over(
                    &mut out_r,
                    &mut out_g,
                    &mut out_b,
                    &mut out_a,
                    22.0,
                    25.0,
                    34.0,
                    bg_cov * 0.92,
                );
            }

            // 2. Progress ring (r = 12.2..14.4)
            let ring_outer = smoothstep(14.6, 13.7, dist);
            let ring_inner = smoothstep(11.3, 12.2, dist);
            let ring_cov = ring_outer * ring_inner;
            if ring_cov > 0.0 {
                // Track
                blend_over(
                    &mut out_r,
                    &mut out_g,
                    &mut out_b,
                    &mut out_a,
                    255.0,
                    255.0,
                    255.0,
                    ring_cov * 0.16,
                );

                // Sweep starting from 12 o'clock clockwise
                let mut angle = fx.atan2(-fy);
                if angle < 0.0 {
                    angle += TAU;
                }
                if angle <= clamped_frac * TAU {
                    blend_over(
                        &mut out_r,
                        &mut out_g,
                        &mut out_b,
                        &mut out_a,
                        ring_r,
                        ring_g,
                        ring_b,
                        ring_cov * 0.96,
                    );
                }
            }

            // 3. 4-point Antigravity star in brand blue (#4F8CFF -> #7CB1FF highlight)
            // Superellipse astroid: (|x|/R)^0.58 + (|y|/R)^0.58 <= 1
            let star_radius = 8.4;
            let ax = (fx.abs() / star_radius).powf(0.58);
            let ay = (fy.abs() / star_radius).powf(0.58);
            let star_metric = ax + ay;
            let star_cov = smoothstep(1.07, 0.92, star_metric);
            if star_cov > 0.0 {
                let grad = ((fy + star_radius) / (2.0 * star_radius)).clamp(0.0, 1.0);
                let sr = 124.0 * (1.0 - grad) + 79.0 * grad;
                let sg = 180.0 * (1.0 - grad) + 140.0 * grad;
                let sb = 255.0;
                blend_over(
                    &mut out_r, &mut out_g, &mut out_b, &mut out_a, sr, sg, sb, star_cov,
                );
            }

            // 4. Tiny live green indicator dot at top-right if agents are active
            if has_active_agents {
                let dx = fx - 9.5;
                let dy = fy + 9.5;
                let d_dot = (dx * dx + dy * dy).sqrt();
                let dot_cov = smoothstep(3.4, 2.4, d_dot);
                if dot_cov > 0.0 {
                    blend_over(
                        &mut out_r, &mut out_g, &mut out_b, &mut out_a, 108.0, 192.0, 139.0,
                        dot_cov,
                    );
                }
            }

            let idx = ((py * SIZE + px) * 4) as usize;
            // BGRA premultiplied for 32bpp Win32 icon DIB
            let a = out_a.clamp(0.0, 1.0);
            pixels[idx] = (out_b * a).round().clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = (out_g * a).round().clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = (out_r * a).round().clamp(0.0, 255.0) as u8;
            pixels[idx + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    unsafe {
        let screen_dc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm_color) = CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        };
        let _ = ReleaseDC(None, screen_dc);

        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            return None;
        }

        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());

        let mask_bytes = vec![0u8; ((SIZE * SIZE) / 8) as usize];
        let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, Some(mask_bytes.as_ptr() as *const _));

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info).ok();

        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
        hicon
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(clippy::too_many_arguments)]
fn blend_over(
    dst_r: &mut f32,
    dst_g: &mut f32,
    dst_b: &mut f32,
    dst_a: &mut f32,
    src_r: f32,
    src_g: f32,
    src_b: f32,
    src_a: f32,
) {
    let out_a = src_a + *dst_a * (1.0 - src_a);
    if out_a > 1e-5 {
        *dst_r = (src_r * src_a + *dst_r * *dst_a * (1.0 - src_a)) / out_a;
        *dst_g = (src_g * src_a + *dst_g * *dst_a * (1.0 - src_a)) / out_a;
        *dst_b = (src_b * src_a + *dst_b * *dst_a * (1.0 - src_a)) / out_a;
        *dst_a = out_a;
    }
}
