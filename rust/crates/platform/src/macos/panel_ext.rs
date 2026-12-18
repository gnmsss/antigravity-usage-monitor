use std::ptr::NonNull;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSApplication, NSColor, NSEvent, NSFloatingWindowLevel, NSScreen, NSStatusWindowLevel, NSView,
    NSWindow, NSWindowCollectionBehavior,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGColorSpace,
    CGContext, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::{NSString, NSUserDefaults};
use raw_window_handle::RawWindowHandle;

use crate::geometry::compute_panel_origin;
use crate::{PanelAnchor, ScreenRect};

/// Returns `true` when macOS is using Light appearance (`AppleInterfaceStyle` is not `"Dark"`).
pub fn is_system_light_app_theme() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("AppleInterfaceStyle");
    match defaults.stringForKey(&key) {
        Some(style) => !style.to_string().eq_ignore_ascii_case("dark"),
        None => true,
    }
}

/// Primary screen height in Cocoa points (used to convert between Cocoa bottom-left screen Y
/// and cross-platform top-left screen Y coordinates).
pub(crate) fn primary_screen_height(mtm: MainThreadMarker) -> f64 {
    let screens = NSScreen::screens(mtm);
    if !screens.is_empty() {
        screens.objectAtIndex(0).frame().size.height
    } else if let Some(main) = NSScreen::mainScreen(mtm) {
        main.frame().size.height
    } else {
        1080.0
    }
}

pub(crate) fn cocoa_rect_to_top_left(rect: CGRect, primary_h: f64) -> ScreenRect {
    let left = rect.origin.x.round() as i32;
    let top = (primary_h - (rect.origin.y + rect.size.height)).round() as i32;
    let right = (rect.origin.x + rect.size.width).round() as i32;
    let bottom = (primary_h - rect.origin.y).round() as i32;
    ScreenRect::new(left, top, right, bottom)
}

pub(crate) fn top_left_to_cocoa_rect(
    x: i32,
    y: i32,
    w: f64,
    h: f64,
    primary_h: f64,
) -> CGRect {
    let cocoa_y = primary_h - (y as f64) - h;
    CGRect::new(CGPoint::new(x as f64, cocoa_y), CGSize::new(w, h))
}

pub fn nswindow_from_raw(raw: RawWindowHandle) -> Option<Retained<NSWindow>> {
    match raw {
        RawWindowHandle::AppKit(handle) => {
            let view_ptr = handle.ns_view.as_ptr().cast::<NSView>();
            let view = unsafe { view_ptr.as_ref()? };
            view.window()
        }
        _ => None,
    }
}

pub fn primary_work_area() -> ScreenRect {
    let Some(mtm) = MainThreadMarker::new() else {
        return ScreenRect::new(0, 25, 1440, 900);
    };
    let primary_h = primary_screen_height(mtm);
    let screens = NSScreen::screens(mtm);
    if !screens.is_empty() {
        cocoa_rect_to_top_left(screens.objectAtIndex(0).visibleFrame(), primary_h)
    } else if let Some(main) = NSScreen::mainScreen(mtm) {
        cocoa_rect_to_top_left(main.visibleFrame(), primary_h)
    } else {
        ScreenRect::new(0, 25, 1440, 900)
    }
}

pub fn monitor_work_area_for_point(x: i32, y: i32) -> ScreenRect {
    let Some(mtm) = MainThreadMarker::new() else {
        return ScreenRect::new(0, 25, 1440, 900);
    };
    let primary_h = primary_screen_height(mtm);
    let screens = NSScreen::screens(mtm);
    for screen in screens.iter() {
        let frame_tl = cocoa_rect_to_top_left(screen.frame(), primary_h);
        if x >= frame_tl.left && x < frame_tl.right && y >= frame_tl.top && y < frame_tl.bottom {
            return cocoa_rect_to_top_left(screen.visibleFrame(), primary_h);
        }
    }
    primary_work_area()
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    let mtm = MainThreadMarker::new()?;
    let primary_h = primary_screen_height(mtm);
    let pt = NSEvent::mouseLocation();
    Some((pt.x.round() as i32, (primary_h - pt.y).round() as i32))
}

pub fn get_window_rect(raw: RawWindowHandle) -> Option<ScreenRect> {
    let mtm = MainThreadMarker::new()?;
    let win = nswindow_from_raw(raw)?;
    let primary_h = primary_screen_height(mtm);
    Some(cocoa_rect_to_top_left(win.frame(), primary_h))
}

pub fn move_window(raw: RawWindowHandle, x: i32, y: i32) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };
    let primary_h = primary_screen_height(mtm);
    let cur = win.frame();
    let next = top_left_to_cocoa_rect(x, y, cur.size.width, cur.size.height, primary_h);
    // Use `setFrameOrigin` so dragging repositions the compositor window directly without
    // forcing a redundant synchronous AppKit view redraw on every drag step.
    win.setFrameOrigin(next.origin);
}

pub fn set_window_rect(raw: RawWindowHandle, x: i32, y: i32, w: f32, h: f32) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };
    let primary_h = primary_screen_height(mtm);
    let rect = top_left_to_cocoa_rect(x, y, w as f64, h as f64, primary_h);
    win.setFrame_display(rect, true);
}

/// Configures a GPUI `WindowKind::PopUp` `NSPanel` to float above full-screen Spaces
/// (`NSStatusWindowLevel` + `CanJoinAllSpaces | FullScreenAuxiliary | Transient`) and
/// anchors it cleanly below the macOS menu bar item or beside the floating widget.
pub fn configure_and_position_panel(
    raw: RawWindowHandle,
    anchor: PanelAnchor,
    width_dip: f32,
    height_dip: f32,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };

    win.setLevel(NSStatusWindowLevel);
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Transient,
    );
    win.setOpaque(false);
    win.setHasShadow(true);
    win.setMovable(false);
    if let Some(dark) = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua) } {
        win.setAppearance(Some(&dark));
    }

    let (probe_x, probe_y) = match anchor {
        PanelAnchor::TaskbarDock(r) | PanelAnchor::FloatingWidget(r) => {
            (r.center_x(), r.center_y())
        }
        PanelAnchor::TrayPoint { x, y } => (x, y),
    };
    let work = monitor_work_area_for_point(probe_x, probe_y);
    let (x, y) = compute_panel_origin(
        anchor,
        work,
        width_dip.round() as i32,
        height_dip.round() as i32,
        6,
    );
    let primary_h = primary_screen_height(mtm);
    let frame = top_left_to_cocoa_rect(x, y, width_dip as f64, height_dip as f64, primary_h);
    win.setFrame_display(frame, true);
    win.makeKeyAndOrderFront(None);
    let app = NSApplication::sharedApplication(mtm);
    app.activate();
}

/// Resizes the macOS drop-down panel while keeping its top Y anchored beneath the menu bar.
pub fn adjust_panel_height_keep_top(raw: RawWindowHandle, width_dip: f32, new_h_dip: f32) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };
    let primary_h = primary_screen_height(mtm);
    let old = cocoa_rect_to_top_left(win.frame(), primary_h);
    let work = monitor_work_area_for_point(old.center_x(), old.center_y());
    let new_h = new_h_dip.round() as i32;
    let clamped_y = old
        .top
        .clamp(work.top + 4, (work.bottom - new_h - 4).max(work.top));
    let frame = top_left_to_cocoa_rect(
        old.left,
        clamped_y,
        width_dip as f64,
        new_h_dip as f64,
        primary_h,
    );
    win.setFrame_display(frame, true);
}

/// Configures a GPUI transparent floating ball/capsule window on macOS so it floats
/// non-intrusively across all Spaces and full-screen windows.
pub fn configure_floating_window(raw: RawWindowHandle) {
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };
    win.setLevel(NSFloatingWindowLevel);
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Transient,
    );
    win.setOpaque(false);
    let clear = NSColor::clearColor();
    win.setBackgroundColor(Some(&clear));
    win.setHasShadow(false);
    win.setMovable(false);
}

/// Syncs dark/light `NSAppearance` for standard macOS Dashboard and Settings windows.
pub fn set_window_dark_appearance(raw: RawWindowHandle, dark_mode: bool) {
    let Some(win) = nswindow_from_raw(raw) else {
        return;
    };
    let name = unsafe {
        if dark_mode {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    if let Some(app) = NSAppearance::appearanceNamed(name) {
        win.setAppearance(Some(&app));
    }
}

/// Captures an own-process macOS `NSWindow` snapshot without requiring Screen Recording TCC:
/// first uses same-process `CGWindowListCreateImage(kCGWindowListOptionIncludingWindow, win_id)`
/// (captures Metal `CAMetalLayer` GPUI content directly), with `NSView::bitmapImageRepForCachingDisplayInRect`
/// as fallback.
pub fn capture_window_png(raw: RawWindowHandle, path: &std::path::Path) -> anyhow::Result<()> {
    let view = match raw {
        RawWindowHandle::AppKit(handle) => {
            let ptr = handle.ns_view.as_ptr().cast::<NSView>();
            unsafe { ptr.as_ref() }
        }
        _ => None,
    }
    .ok_or_else(|| anyhow::anyhow!("raw window handle is not AppKit NSView"))?;

    if let Some(win) = view.window() {
        let win_num = win.windowNumber();
        if win_num > 0 {
            if let Ok(()) = capture_own_window_cgimage(win_num as u32, path) {
                return Ok(());
            }
        }
    }

    let bounds = view.bounds();
    let rep = view
        .bitmapImageRepForCachingDisplayInRect(bounds)
        .ok_or_else(|| anyhow::anyhow!("bitmapImageRepForCachingDisplayInRect returned nil"))?;
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);

    let w = rep.pixelsWide().max(0) as usize;
    let h = rep.pixelsHigh().max(0) as usize;
    let stride = rep.bytesPerRow().max(0) as usize;
    let spp = rep.samplesPerPixel().max(0) as usize;
    let data_ptr = rep.bitmapData();
    anyhow::ensure!(
        !data_ptr.is_null() && w > 0 && h > 0 && (spp == 3 || spp == 4),
        "unexpected NSBitmapImageRep format ({w}x{h}, spp={spp})"
    );

    let mut rgba = vec![0u8; w * h * 4];
    unsafe {
        for y in 0..h {
            let row = std::slice::from_raw_parts(data_ptr.add(y * stride), w * spp);
            for x in 0..w {
                let d = (y * w + x) * 4;
                let s = x * spp;
                rgba[d] = row[s];
                rgba[d + 1] = row[s + 1];
                rgba[d + 2] = row[s + 2];
                rgba[d + 3] = if spp == 4 { row[s + 3] } else { 255 };
            }
        }
    }
    crate::screenshot::write_rgba_png(path, w as u32, h as u32, &rgba)
}

fn capture_own_window_cgimage(window_id: u32, path: &std::path::Path) -> anyhow::Result<()> {
    type CgWindowListCreateImageFn = unsafe extern "C" fn(
        screen_bounds: CGRect,
        list_option: u32,
        window_id: u32,
        image_option: u32,
    ) -> Option<NonNull<CGImage>>;

    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr()) };
    anyhow::ensure!(
        !sym.is_null(),
        "CGWindowListCreateImage symbol unavailable on this macOS version"
    );
    let create_image: CgWindowListCreateImageFn = unsafe { std::mem::transmute(sym) };

    // CGRectNull = origin (Inf, Inf), size (0, 0)
    let rect_null = CGRect::new(
        CGPoint::new(f64::INFINITY, f64::INFINITY),
        CGSize::new(0.0, 0.0),
    );
    const K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW: u32 = 1 << 3;
    const K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING: u32 = 1 << 0;
    const K_CG_WINDOW_IMAGE_BEST_RESOLUTION: u32 = 1 << 3;

    let raw_img = unsafe {
        create_image(
            rect_null,
            K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW,
            window_id,
            K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING | K_CG_WINDOW_IMAGE_BEST_RESOLUTION,
        )
    }
    .ok_or_else(|| anyhow::anyhow!("CGWindowListCreateImage returned NULL for window {window_id}"))?;
    let cg_img = unsafe { CFRetained::from_raw(raw_img) };

    let w = CGImage::width(Some(&cg_img));
    let h = CGImage::height(Some(&cg_img));
    anyhow::ensure!(w > 0 && h > 0, "empty CGImage ({w}x{h})");

    let space = CGColorSpace::new_device_rgb()
        .ok_or_else(|| anyhow::anyhow!("CGColorSpace::new_device_rgb failed"))?;
    let cg_ctx = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or_else(|| anyhow::anyhow!("CGBitmapContextCreate failed"))?;

    CGContext::draw_image(
        Some(&cg_ctx),
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64)),
        Some(&cg_img),
    );

    let stride = CGBitmapContextGetBytesPerRow(Some(&cg_ctx));
    let data_ptr = CGBitmapContextGetData(Some(&cg_ctx)) as *const u8;
    anyhow::ensure!(!data_ptr.is_null() && stride >= w * 4, "invalid CGContext buffer");

    let mut rgba = vec![0u8; w * h * 4];
    unsafe {
        for y in 0..h {
            let row = std::slice::from_raw_parts(data_ptr.add(y * stride), w * 4);
            let dst = y * w * 4;
            for x in 0..w {
                let s = x * 4;
                let a = row[s + 3];
                if a == 0 {
                    rgba[dst + s] = 0;
                    rgba[dst + s + 1] = 0;
                    rgba[dst + s + 2] = 0;
                    rgba[dst + s + 3] = 0;
                } else if a == 255 {
                    rgba[dst + s..dst + s + 4].copy_from_slice(&row[s..s + 4]);
                } else {
                    let af = a as f32 / 255.0;
                    rgba[dst + s] = ((row[s] as f32) / af).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + s + 1] = ((row[s + 1] as f32) / af).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + s + 2] = ((row[s + 2] as f32) / af).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + s + 3] = a;
                }
            }
        }
    }

    crate::screenshot::write_rgba_png(path, w as u32, h as u32, &rgba)
}
