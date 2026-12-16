use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSApplication, NSAttributedStringNSStringDrawing,
    NSCellImagePosition, NSColor, NSEventMask, NSEventType, NSFont, NSFontAttributeName,
    NSFontWeightBold, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext,
    NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSView,
    NSWorkspace,
};
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetBytesPerRow,
    CGBitmapContextGetData, CGBitmapContextGetHeight, CGBitmapContextGetWidth, CGColorSpace,
    CGContext, CGGradient, CGGradientDrawingOptions, CGImageAlphaInfo,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSDictionary,
    NSDistributedNotificationCenter, NSObject, NSObjectProtocol, NSPoint, NSSize,
    NSString, NSTimer,
};
use usage_core::TaskbarMetrics;

use crate::macos::panel_ext::{cocoa_rect_to_top_left, primary_screen_height};
use crate::{NativeHostState, PanelAnchor, PlatformEvent, ScreenRect};

const TAG_TOGGLE_PANEL: isize = 1001;
const TAG_REFRESH_NOW: isize = 1002;
const TAG_SYNC_QUOTA_NOW: isize = 1003;
const TAG_OPEN_SETTINGS: isize = 1004;
const TAG_OPEN_DASHBOARD: isize = 1005;
const TAG_QUIT: isize = 1099;

pub(crate) struct MacMenuBarState {
    pub host_state: Arc<Mutex<NativeHostState>>,
    pub event_tx: async_channel::Sender<PlatformEvent>,
    pub spin_angle: f64,
    pub breath_phase: f64,
    pub anim_interval: f64,
    pub last_anchor: PanelAnchor,
}

pub(crate) struct HandlerIvars {
    inner: RefCell<MacMenuBarState>,
    status_item: RefCell<Option<Retained<NSStatusItem>>>,
    anim_timer: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AntigravityUsageMacStatusHandler"]
    #[ivars = HandlerIvars]
    pub(crate) struct MacStatusBarHandler;

    unsafe impl NSObjectProtocol for MacStatusBarHandler {}

    impl MacStatusBarHandler {
        #[unsafe(method(handleStatusClick:))]
        fn handle_status_click(&self, _sender: Option<&AnyObject>) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let app = NSApplication::sharedApplication(mtm);
            let is_right_click = app
                .currentEvent()
                .is_some_and(|ev| ev.r#type() == NSEventType::RightMouseUp);

            let anchor = self.current_status_anchor(mtm);
            self.ivars().inner.borrow_mut().last_anchor = anchor;

            if is_right_click {
                self.popup_menu_from_status_item(mtm);
                return;
            }

            let tx = self.ivars().inner.borrow().event_tx.clone();
            let _ = tx.try_send(PlatformEvent::TogglePanel(anchor));
        }

        #[unsafe(method(handleMenuAction:))]
        fn handle_menu_action(&self, sender: Option<&NSMenuItem>) {
            let Some(item) = sender else {
                return;
            };
            let tag = item.tag();
            let (tx, anchor) = {
                let st = self.ivars().inner.borrow();
                (st.event_tx.clone(), st.last_anchor)
            };
            let ev = match tag {
                TAG_TOGGLE_PANEL => Some(PlatformEvent::TogglePanel(anchor)),
                TAG_OPEN_DASHBOARD => Some(PlatformEvent::OpenDashboard),
                TAG_REFRESH_NOW => Some(PlatformEvent::RefreshNow),
                TAG_SYNC_QUOTA_NOW => Some(PlatformEvent::SyncOfficialQuotaNow),
                TAG_OPEN_SETTINGS => Some(PlatformEvent::OpenSettings),
                TAG_QUIT => Some(PlatformEvent::QuitApp),
                _ => None,
            };
            if let Some(ev) = ev {
                let _ = tx.try_send(ev);
            }
        }

        #[unsafe(method(handleAnimTick:))]
        fn handle_anim_tick(&self, _timer: Option<&NSTimer>) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let reduce_motion = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
            let state = self.snapshot_state();
            {
                let mut inner = self.ivars().inner.borrow_mut();
                if state.is_syncing && !reduce_motion {
                    inner.spin_angle =
                        (inner.spin_angle + std::f64::consts::TAU / 28.0) % std::f64::consts::TAU;
                } else {
                    inner.spin_angle = 0.0;
                }
                let active_agents = if state.metrics.show_running_agents {
                    state.metrics.running_agents
                } else {
                    0
                };
                if active_agents > 0 && !reduce_motion {
                    let step = std::f64::consts::TAU * (inner.anim_interval / 2.0);
                    inner.breath_phase = (inner.breath_phase + step) % std::f64::consts::TAU;
                } else {
                    inner.breath_phase = std::f64::consts::PI;
                }
            }
            self.render_status_item(mtm);
        }

        #[unsafe(method(handleThemeChanged:))]
        fn handle_theme_changed(&self, _notif: Option<&AnyObject>) {
            if let Some(mtm) = MainThreadMarker::new() {
                self.render_status_item(mtm);
            }
        }
    }
);

impl MacStatusBarHandler {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        host_state: Arc<Mutex<NativeHostState>>,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(HandlerIvars {
            inner: RefCell::new(MacMenuBarState {
                host_state,
                event_tx,
                spin_angle: 0.0,
                breath_phase: std::f64::consts::PI,
                anim_interval: 0.0,
                last_anchor: PanelAnchor::TrayPoint { x: 1000, y: 24 },
            }),
            status_item: RefCell::new(None),
            anim_timer: RefCell::new(None),
        });
        let handler: Retained<Self> = unsafe { msg_send![super(this), init] };
        handler.install_status_item(mtm);
        handler
    }

    fn snapshot_state(&self) -> NativeHostState {
        self.ivars()
            .inner
            .borrow()
            .host_state
            .lock()
            .map(|g| g.clone())
            .expect("macOS native host state lock")
    }

    fn install_status_item(&self, mtm: MainThreadMarker) {
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            let this_obj: &AnyObject = self;
            unsafe {
                button.setTarget(Some(this_obj));
                button.setAction(Some(sel!(handleStatusClick:)));
            }
            let _ = button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            let empty = NSString::from_str("");
            button.setTitle(&empty);
            button.setImagePosition(NSCellImagePosition::ImageOnly);
        }

        *self.ivars().status_item.borrow_mut() = Some(item);

        // Observe macOS appearance switches to keep dark/light menu bar contrast crisp.
        let center = NSDistributedNotificationCenter::defaultCenter();
        let notif_name = NSString::from_str("AppleInterfaceThemeChangedNotification");
        let this_obj: &AnyObject = self;
        unsafe {
            center.addObserver_selector_name_object(
                this_obj,
                sel!(handleThemeChanged:),
                Some(&*notif_name),
                None,
            );
        }

        self.sync_state_on_main(mtm);
    }

    pub(crate) fn sync_state_on_main(&self, mtm: MainThreadMarker) {
        let state = self.snapshot_state();
        if let Some(ref item) = *self.ivars().status_item.borrow() {
            item.setVisible(state.taskbar_dock_enabled);
        }
        self.sync_animation_timer(&state);
        self.render_status_item(mtm);
        self.update_accessibility_label(mtm, &state.metrics);
    }

    fn sync_animation_timer(&self, state: &NativeHostState) {
        let reduce_motion = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let active_agents = if state.metrics.show_running_agents {
            state.metrics.running_agents
        } else {
            0
        };
        let spinning = state.is_syncing && !reduce_motion;
        let breathing = active_agents > 0 && !reduce_motion;
        let needs_timer = state.taskbar_dock_enabled && (spinning || breathing);

        if needs_timer {
            let target_interval = if spinning { 0.05 } else { 0.10 };
            let cur_interval = self.ivars().inner.borrow().anim_interval;
            if self.ivars().anim_timer.borrow().is_some()
                && (cur_interval - target_interval).abs() < 1e-4
            {
                return;
            }
            if let Some(old) = self.ivars().anim_timer.borrow_mut().take() {
                old.invalidate();
            }
            self.ivars().inner.borrow_mut().anim_interval = target_interval;
            let this_obj: &AnyObject = self;
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    target_interval,
                    this_obj,
                    sel!(handleAnimTick:),
                    None,
                    true,
                )
            };
            *self.ivars().anim_timer.borrow_mut() = Some(timer);
        } else {
            if let Some(old) = self.ivars().anim_timer.borrow_mut().take() {
                old.invalidate();
            }
            let mut inner = self.ivars().inner.borrow_mut();
            inner.anim_interval = 0.0;
            inner.spin_angle = 0.0;
            inner.breath_phase = std::f64::consts::PI;
        }
    }

    fn is_dark_menu_bar(&self, mtm: MainThreadMarker) -> bool {
        let item_ref = self.ivars().status_item.borrow();
        let Some(button) = item_ref.as_ref().and_then(|item| item.button(mtm)) else {
            return true;
        };
        let eff = button.effectiveAppearance();
        let (dark_name, light_name) = unsafe { (NSAppearanceNameDarkAqua, NSAppearanceNameAqua) };
        let names = NSArray::from_slice(&[dark_name, light_name]);
        match eff.bestMatchFromAppearancesWithNames(&names) {
            Some(best) => best.to_string() != light_name.to_string(),
            None => true,
        }
    }

    fn current_status_anchor(&self, mtm: MainThreadMarker) -> PanelAnchor {
        let item_ref = self.ivars().status_item.borrow();
        if let Some(button) = item_ref.as_ref().and_then(|item| item.button(mtm)) {
            if let Some(win) = button.window() {
                let in_win = button.convertRect_toView(button.bounds(), None);
                let screen_rect = win.convertRectToScreen(in_win);
                let primary_h = primary_screen_height(mtm);
                return PanelAnchor::TaskbarDock(cocoa_rect_to_top_left(screen_rect, primary_h));
            }
        }
        PanelAnchor::TaskbarDock(ScreenRect::new(1000, 0, 1120, 24))
    }

    fn render_status_item(&self, mtm: MainThreadMarker) {
        let state = self.snapshot_state();
        let is_dark = self.is_dark_menu_bar(mtm);
        let (spin_angle, breath_phase) = {
            let inner = self.ivars().inner.borrow();
            (inner.spin_angle, inner.breath_phase)
        };
        let active_agents = if state.metrics.show_running_agents {
            state.metrics.running_agents
        } else {
            0
        };
        let reduce_motion = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let phase = if active_agents > 0 && !reduce_motion {
            breath_phase
        } else {
            std::f64::consts::PI
        };

        if let Some(img) = render_menu_bar_image(
            &state.metrics,
            spin_angle,
            active_agents,
            phase,
            is_dark,
        ) {
            if let Some(button) = self
                .ivars()
                .status_item
                .borrow()
                .as_ref()
                .and_then(|item| item.button(mtm))
            {
                button.setImage(Some(&img));
            }
        }
    }

    fn update_accessibility_label(&self, mtm: MainThreadMarker, metrics: &TaskbarMetrics) {
        let Some(button) = self
            .ivars()
            .status_item
            .borrow()
            .as_ref()
            .and_then(|item| item.button(mtm))
        else {
            return;
        };
        let mut parts = vec!["Antigravity Usage Monitor".to_string()];
        if metrics.show_running_agents && metrics.running_agents > 0 {
            parts.push(format!("{} 个运行中 Agent", metrics.running_agents));
        }
        for col in &metrics.columns {
            parts.push(format!("{} {}", col.top_label, col.value));
        }
        let label = NSString::from_str(&parts.join(", "));
        button.setAccessibilityLabel(Some(&label));
    }

    fn build_context_menu(&self, mtm: MainThreadMarker, state: &NativeHostState) -> Retained<NSMenu> {
        let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Antigravity"));

        let add_item = |title: &str, tag: isize| {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str(title),
                    Some(sel!(handleMenuAction:)),
                    &NSString::from_str(""),
                )
            };
            let this_obj: &AnyObject = self;
            unsafe {
                item.setTarget(Some(this_obj));
            }
            item.setTag(tag);
            menu.addItem(&item);
        };

        add_item(
            if state.panel_visible {
                "隐藏概览弹窗"
            } else {
                "打开概览弹窗"
            },
            TAG_TOGGLE_PANEL,
        );
        add_item("打开详情仪表盘...", TAG_OPEN_DASHBOARD);
        add_item("立即刷新数据", TAG_REFRESH_NOW);
        add_item("后台同步官方配额", TAG_SYNC_QUOTA_NOW);
        add_item("打开设置中心...", TAG_OPEN_SETTINGS);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item("退出 Antigravity Usage Monitor", TAG_QUIT);

        menu
    }

    fn popup_menu_from_status_item(&self, mtm: MainThreadMarker) {
        let state = self.snapshot_state();
        let menu = self.build_context_menu(mtm, &state);
        if let Some(button) = self
            .ivars()
            .status_item
            .borrow()
            .as_ref()
            .and_then(|item| item.button(mtm))
        {
            let b = button.bounds();
            let view: &NSView = &button;
            let _ = menu.popUpMenuPositioningItem_atLocation_inView(
                None,
                NSPoint::new(0.0, b.size.height + 4.0),
                Some(view),
            );
        }
    }

    pub(crate) fn show_context_menu_at_on_main(
        &self,
        mtm: MainThreadMarker,
        x: i32,
        y: i32,
        anchor: PanelAnchor,
    ) {
        self.ivars().inner.borrow_mut().last_anchor = anchor;
        let state = self.snapshot_state();
        let menu = self.build_context_menu(mtm, &state);
        let primary_h = primary_screen_height(mtm);
        let cocoa_pt = NSPoint::new(x as f64, primary_h - y as f64);
        let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, cocoa_pt, None);
    }

    pub(crate) fn shutdown_on_main(&self) {
        if let Some(timer) = self.ivars().anim_timer.borrow_mut().take() {
            timer.invalidate();
        }
        let center = NSDistributedNotificationCenter::defaultCenter();
        let this_obj: &AnyObject = self;
        unsafe {
            center.removeObserver_name_object(this_obj, None, None);
        }
        if let Some(item) = self.ivars().status_item.borrow_mut().take() {
            let bar = NSStatusBar::systemStatusBar();
            bar.removeStatusItem(&item);
        }
    }
}

fn srgb_ns_color(hex: u32, alpha: f64) -> Retained<NSColor> {
    let r = ((hex >> 16) & 0xFF) as f64 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f64 / 255.0;
    let b = (hex & 0xFF) as f64 / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

fn make_attr_string(text: &str, font: &NSFont, color: &NSColor) -> Retained<NSAttributedString> {
    let ns_text = NSString::from_str(text);
    let keys: [&NSAttributedStringKey; 2] =
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let font_obj: &AnyObject = font;
    let color_obj: &AnyObject = color;
    let vals: [&AnyObject; 2] = [font_obj, color_obj];
    let dict = NSDictionary::from_slices(&keys, &vals);
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &ns_text, Some(&dict)) }
}

/// 1:1 Retina (`@2x`) vector port of `Sources/AntigravityUsageMonitor/MenuBarRenderer.swift`:
/// 4-point Antigravity star (30° tilt + sync spin), nonlinear breathing dot + active agent count,
/// and dark/light menu-bar adaptive single-row or multi-column dual-row typography.
fn render_menu_bar_context(
    metrics: &TaskbarMetrics,
    spin_angle_rad: f64,
    running_agent_count: u32,
    breathing_phase: f64,
    is_dark_menu_bar: bool,
) -> Option<(CFRetained<CGContext>, CGFloat, CGFloat)> {
    let height: CGFloat = 22.0;
    let icon_size: CGFloat = 15.0;
    let left_pad: CGFloat = 4.0;
    let right_pad: CGFloat = 4.0;
    let show_agents = running_agent_count > 0;

    let raw_pulse = (1.0 - breathing_phase.cos()) * 0.5;
    let breath = raw_pulse.powf(1.35);

    let agent_color = if is_dark_menu_bar {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.557, 0.753, 1.000, 0.74 + 0.26 * breath)
    } else {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.114, 0.306, 0.847, 0.78 + 0.22 * breath)
    };

    let (semibold, bold) = unsafe { (NSFontWeightSemibold, NSFontWeightBold) };
    let single_val_font = NSFont::monospacedDigitSystemFontOfSize_weight(12.5, semibold);
    let single_agent_font = NSFont::monospacedDigitSystemFontOfSize_weight(11.0, bold);
    let multi_top_font = NSFont::systemFontOfSize_weight(7.0, semibold);
    let multi_val_font = NSFont::monospacedDigitSystemFontOfSize_weight(10.5, semibold);
    let multi_agent_font = NSFont::monospacedDigitSystemFontOfSize_weight(10.5, bold);

    let cols = &metrics.columns;

    // Layout measurements
    let (total_width, single_mode): (CGFloat, bool) = if cols.len() == 1 {
        let col = &cols[0];
        let color = srgb_ns_color(
            if is_dark_menu_bar {
                col.dark_hex
            } else {
                col.light_hex
            },
            1.0,
        );
        let val_str = make_attr_string(&col.value, &single_val_font, &color);
        let val_sz = val_str.size();
        if show_agents {
            let agent_str = make_attr_string(
                &running_agent_count.to_string(),
                &single_agent_font,
                &agent_color,
            );
            let agent_sz = agent_str.size();
            let w = (left_pad + icon_size + 4.0 + 9.0 + 1.0 + agent_sz.width + 9.5 + val_sz.width + right_pad).ceil();
            (w.max(24.0), true)
        } else {
            let w = (left_pad + icon_size + 5.0 + val_sz.width + right_pad).ceil();
            (w.max(24.0), true)
        }
    } else {
        let icon_gap = if cols.is_empty() && !show_agents {
            0.0
        } else {
            7.0
        };
        let col_gap = 9.0;
        let top_color = if is_dark_menu_bar {
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.55)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.62)
        };
        let agent_sec_w = if show_agents {
            let s = make_attr_string(
                &running_agent_count.to_string(),
                &multi_agent_font,
                &agent_color,
            );
            let cw = s.size().width.max(11.0).ceil();
            cw + if cols.is_empty() { 0.0 } else { 10.0 }
        } else {
            0.0
        };
        let mut cols_w = 0.0;
        for (idx, col) in cols.iter().enumerate() {
            let t = make_attr_string(&col.top_label, &multi_top_font, &top_color);
            let v_col = srgb_ns_color(
                if is_dark_menu_bar {
                    col.dark_hex
                } else {
                    col.light_hex
                },
                1.0,
            );
            let v = make_attr_string(&col.value, &multi_val_font, &v_col);
            let w = t.size().width.max(v.size().width).ceil();
            cols_w += w;
            if idx + 1 < cols.len() {
                cols_w += col_gap;
            }
        }
        let w = (left_pad + icon_size + icon_gap + agent_sec_w + cols_w + right_pad)
            .ceil()
            .max(24.0);
        (w, false)
    };

    let scale: CGFloat = 2.0;
    let px_w = (total_width * scale).ceil() as usize;
    let px_h = (height * scale).ceil() as usize;
    let color_space = CGColorSpace::new_device_rgb()?;
    let cg_ctx = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            px_w,
            px_h,
            8,
            px_w * 4,
            Some(&color_space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?
    };
    CGContext::scale_ctm(Some(&cg_ctx), scale, scale);

    let prev_ns_ctx = NSGraphicsContext::currentContext();
    let ns_ctx = NSGraphicsContext::graphicsContextWithCGContext_flipped(&cg_ctx, false);
    NSGraphicsContext::setCurrentContext(Some(&ns_ctx));

    draw_four_point_star(
        &cg_ctx,
        left_pad + icon_size / 2.0,
        height / 2.0,
        icon_size / 2.0,
        spin_angle_rad,
        is_dark_menu_bar,
    );

    if single_mode {
        let col = &cols[0];
        let v_col = srgb_ns_color(
            if is_dark_menu_bar {
                col.dark_hex
            } else {
                col.light_hex
            },
            1.0,
        );
        let val_str = make_attr_string(&col.value, &single_val_font, &v_col);
        let val_sz = val_str.size();

        if show_agents {
            let agent_str = make_attr_string(
                &running_agent_count.to_string(),
                &single_agent_font,
                &agent_color,
            );
            let agent_sz = agent_str.size();
            let mut x = left_pad + icon_size + 4.0;
            draw_breathing_dot(&cg_ctx, x + 4.5, height / 2.0, breath, is_dark_menu_bar);
            x += 9.0 + 1.0;
            agent_str.drawAtPoint(CGPoint::new(x, (height - agent_sz.height) / 2.0));
            x += agent_sz.width + 9.5;
            val_str.drawAtPoint(CGPoint::new(x, (height - val_sz.height) / 2.0));
        } else {
            let x = left_pad + icon_size + 5.0;
            val_str.drawAtPoint(CGPoint::new(x, (height - val_sz.height) / 2.0));
        }
    } else {
        let icon_gap = if cols.is_empty() && !show_agents {
            0.0
        } else {
            7.0
        };
        let mut x = left_pad + icon_size + icon_gap;

        if show_agents {
            let agent_str = make_attr_string(
                &running_agent_count.to_string(),
                &multi_agent_font,
                &agent_color,
            );
            let agent_sz = agent_str.size();
            let agent_col_w = agent_sz.width.max(11.0).ceil();
            draw_breathing_dot(&cg_ctx, x + agent_col_w / 2.0, 15.5, breath, is_dark_menu_bar);
            agent_str.drawAtPoint(CGPoint::new(x + (agent_col_w - agent_sz.width) / 2.0, 0.5));
            x += agent_col_w + if cols.is_empty() { 0.0 } else { 10.0 };
        }

        let top_color = if is_dark_menu_bar {
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.55)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.62)
        };
        for col in cols {
            let top_str = make_attr_string(&col.top_label, &multi_top_font, &top_color);
            let top_sz = top_str.size();
            let v_col = srgb_ns_color(
                if is_dark_menu_bar {
                    col.dark_hex
                } else {
                    col.light_hex
                },
                1.0,
            );
            let val_str = make_attr_string(&col.value, &multi_val_font, &v_col);
            let val_sz = val_str.size();
            let w = top_sz.width.max(val_sz.width).ceil();

            top_str.drawAtPoint(CGPoint::new(x + (w - top_sz.width) / 2.0, 12.0));
            val_str.drawAtPoint(CGPoint::new(x + (w - val_sz.width) / 2.0, 0.5));
            x += w + 9.0;
        }
    }

    ns_ctx.flushGraphics();
    NSGraphicsContext::setCurrentContext(prev_ns_ctx.as_deref());

    Some((cg_ctx, total_width, height))
}

fn render_menu_bar_image(
    metrics: &TaskbarMetrics,
    spin_angle_rad: f64,
    running_agent_count: u32,
    breathing_phase: f64,
    is_dark_menu_bar: bool,
) -> Option<Retained<NSImage>> {
    let (cg_ctx, total_width, height) = render_menu_bar_context(
        metrics,
        spin_angle_rad,
        running_agent_count,
        breathing_phase,
        is_dark_menu_bar,
    )?;
    let cg_image = CGBitmapContextCreateImage(Some(&cg_ctx))?;
    let image = NSImage::initWithCGImage_size(
        NSImage::alloc(),
        &cg_image,
        NSSize::new(total_width, height),
    );
    image.setTemplate(false);
    Some(image)
}

/// Renders the exact 2x Retina macOS menu bar bitmap directly from the offscreen `CGBitmapContext`
/// (bypassing macOS TCC Screen Recording permissions) and writes a padded menu-bar preview PNG.
pub fn export_menu_bar_png(
    path: &std::path::Path,
    metrics: &TaskbarMetrics,
    is_light_menu_bar: bool,
) -> anyhow::Result<()> {
    let active_agents = if metrics.show_running_agents {
        metrics.running_agents
    } else {
        0
    };
    let (cg_ctx, _w_pt, _h_pt) = render_menu_bar_context(
        metrics,
        0.0,
        active_agents,
        std::f64::consts::PI,
        !is_light_menu_bar,
    )
    .ok_or_else(|| anyhow::anyhow!("failed to render macOS menu bar offscreen bitmap"))?;

    let px_w = CGBitmapContextGetWidth(Some(&cg_ctx));
    let px_h = CGBitmapContextGetHeight(Some(&cg_ctx));
    let stride = CGBitmapContextGetBytesPerRow(Some(&cg_ctx));
    let data_ptr = CGBitmapContextGetData(Some(&cg_ctx)) as *const u8;
    anyhow::ensure!(
        !data_ptr.is_null() && px_w > 0 && px_h > 0 && stride >= px_w * 4,
        "invalid CGBitmapContext dimensions ({px_w}x{px_h}, stride={stride})"
    );

    let mut premul_rgba = vec![0u8; px_w * px_h * 4];
    unsafe {
        for y in 0..px_h {
            let src_row = std::slice::from_raw_parts(data_ptr.add(y * stride), px_w * 4);
            let dst_off = y * px_w * 4;
            premul_rgba[dst_off..dst_off + px_w * 4].copy_from_slice(src_row);
        }
    }

    let bg_rgb = if is_light_menu_bar {
        (0xEC, 0xEE, 0xF2)
    } else {
        (0x1E, 0x20, 0x28)
    };
    let (out_w, out_h, out_rgba) = crate::screenshot::composite_premultiplied_rgba_on_backdrop(
        &premul_rgba,
        px_w as u32,
        px_h as u32,
        28,
        6,
        bg_rgb,
    );
    crate::screenshot::write_rgba_png(path, out_w, out_h, &out_rgba)
}

fn draw_breathing_dot(
    ctx: &CGContext,
    cx: CGFloat,
    cy: CGFloat,
    breath: f64,
    is_dark_menu_bar: bool,
) {
    CGContext::save_g_state(Some(ctx));
    let center = CGPoint::new(cx, cy);
    let Some(space) = CGColorSpace::new_device_rgb() else {
        CGContext::restore_g_state(Some(ctx));
        return;
    };

    if is_dark_menu_bar {
        let bloom_r = 2.4 + 2.1 * breath;
        let bloom_a = 0.06 + 0.44 * breath;
        let comps: [CGFloat; 8] = [0.310, 0.549, 1.000, bloom_a, 0.310, 0.549, 1.000, 0.0];
        let locs: [CGFloat; 2] = [0.0, 1.0];
        if let Some(grad) =
            unsafe { CGGradient::with_color_components(Some(&space), comps.as_ptr(), locs.as_ptr(), 2) }
        {
            CGContext::draw_radial_gradient(
                Some(ctx),
                Some(&grad),
                center,
                0.0,
                center,
                bloom_r,
                CGGradientDrawingOptions::empty(),
            );
        }

        let ring_r = 2.05 + 1.15 * breath;
        CGContext::set_rgb_stroke_color(Some(ctx), 0.478, 0.722, 1.000, 0.10 + 0.34 * breath);
        CGContext::set_line_width(Some(ctx), 0.7);
        CGContext::stroke_ellipse_in_rect(
            Some(ctx),
            CGRect::new(
                CGPoint::new(cx - ring_r, cy - ring_r),
                CGSize::new(ring_r * 2.0, ring_r * 2.0),
            ),
        );

        let core_r = 1.90 + 0.35 * breath;
        let r = 0.310 + (0.780 - 0.310) * breath;
        let g = 0.549 + (0.878 - 0.549) * breath;
        CGContext::set_rgb_fill_color(Some(ctx), r, g, 1.000, 0.30 + 0.70 * breath);
        CGContext::fill_ellipse_in_rect(
            Some(ctx),
            CGRect::new(
                CGPoint::new(cx - core_r, cy - core_r),
                CGSize::new(core_r * 2.0, core_r * 2.0),
            ),
        );
    } else {
        let bloom_r = 2.2 + 1.9 * breath;
        let bloom_a = 0.08 + 0.30 * breath;
        let comps: [CGFloat; 8] = [0.145, 0.388, 0.922, bloom_a, 0.145, 0.388, 0.922, 0.0];
        let locs: [CGFloat; 2] = [0.0, 1.0];
        if let Some(grad) =
            unsafe { CGGradient::with_color_components(Some(&space), comps.as_ptr(), locs.as_ptr(), 2) }
        {
            CGContext::draw_radial_gradient(
                Some(ctx),
                Some(&grad),
                center,
                0.0,
                center,
                bloom_r,
                CGGradientDrawingOptions::empty(),
            );
        }

        let ring_r = 2.05 + 1.10 * breath;
        CGContext::set_rgb_stroke_color(Some(ctx), 0.114, 0.306, 0.847, 0.16 + 0.34 * breath);
        CGContext::set_line_width(Some(ctx), 0.75);
        CGContext::stroke_ellipse_in_rect(
            Some(ctx),
            CGRect::new(
                CGPoint::new(cx - ring_r, cy - ring_r),
                CGSize::new(ring_r * 2.0, ring_r * 2.0),
            ),
        );

        let core_r = 1.90 + 0.35 * breath;
        let r = 0.114 + (0.231 - 0.114) * breath;
        let g = 0.306 + (0.510 - 0.306) * breath;
        let b = 0.847 + (0.965 - 0.847) * breath;
        CGContext::set_rgb_fill_color(Some(ctx), r, g, b, 0.55 + 0.45 * breath);
        CGContext::fill_ellipse_in_rect(
            Some(ctx),
            CGRect::new(
                CGPoint::new(cx - core_r, cy - core_r),
                CGSize::new(core_r * 2.0, core_r * 2.0),
            ),
        );
    }

    CGContext::restore_g_state(Some(ctx));
}

fn draw_four_point_star(
    ctx: &CGContext,
    cx: CGFloat,
    cy: CGFloat,
    r: CGFloat,
    spin_angle: f64,
    is_dark_menu_bar: bool,
) {
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), cx, cy);
    let base_tilt = 30.0_f64.to_radians();
    CGContext::rotate_ctm(Some(ctx), -(base_tilt + spin_angle));

    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), 0.0, r);
    CGContext::add_quad_curve_to_point(Some(ctx), r * 0.14, r * 0.14, r, 0.0);
    CGContext::add_quad_curve_to_point(Some(ctx), r * 0.14, -r * 0.14, 0.0, -r);
    CGContext::add_quad_curve_to_point(Some(ctx), -r * 0.14, -r * 0.14, -r, 0.0);
    CGContext::add_quad_curve_to_point(Some(ctx), -r * 0.14, r * 0.14, 0.0, r);
    CGContext::close_path(Some(ctx));
    CGContext::clip(Some(ctx));

    if let Some(space) = CGColorSpace::new_device_rgb() {
        let comps: [CGFloat; 12] = if is_dark_menu_bar {
            [
                0.48, 0.72, 1.00, 1.0, // highlight
                0.31, 0.55, 1.00, 1.0, // Antigravity blue
                0.45, 0.38, 0.98, 1.0, // indigo tail
            ]
        } else {
            [
                0.23, 0.51, 0.96, 1.0, // light bar highlight
                0.15, 0.39, 0.92, 1.0, // cobalt
                0.31, 0.27, 0.90, 1.0, // deep indigo
            ]
        };
        let locs: [CGFloat; 3] = [0.0, 0.55, 1.0];
        if let Some(grad) =
            unsafe { CGGradient::with_color_components(Some(&space), comps.as_ptr(), locs.as_ptr(), 3) }
        {
            CGContext::draw_linear_gradient(
                Some(ctx),
                Some(&grad),
                CGPoint::new(-r, r),
                CGPoint::new(r, -r),
                CGGradientDrawingOptions::empty(),
            );
        }
    }

    CGContext::restore_g_state(Some(ctx));
}
