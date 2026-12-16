use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use usage_core::{FloatingWidgetMode, NotificationSeverity};
use zbus::names::BusName;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Str, Structure, Variant, interface};

use crate::bar_json::format_compact_bar_label;
use crate::{NativeHostState, PanelAnchor, PlatformEvent};

pub const SNI_PATH: &str = "/StatusNotifierItem";
pub const MENU_PATH: &str = "/MenuBar";
pub const SNI_INTERFACE: &str = "org.kde.StatusNotifierItem";
pub const MENU_INTERFACE: &str = "com.canonical.dbusmenu";

const MENU_TOGGLE_PANEL: i32 = 1;
const MENU_OPEN_DASHBOARD: i32 = 2;
const MENU_REFRESH_NOW: i32 = 3;
const MENU_SYNC_QUOTA: i32 = 4;
const MENU_OPEN_SETTINGS: i32 = 5;
const MENU_SEP_1: i32 = 10;
const MENU_TOGGLE_FLOATING: i32 = 11;
const MENU_FLOATING_BALL: i32 = 12;
const MENU_FLOATING_CAPSULE: i32 = 13;
const MENU_FLOATING_AUTO_HIDE: i32 = 14;
const MENU_SEP_2: i32 = 20;
const MENU_QUIT: i32 = 99;

/// Renders a crisp 32x32 ARGB32 (big-endian network byte order per SNI specification)
/// Antigravity 4-point star icon with an optional active-agent breathing dot badge.
pub fn render_sni_icon_argb32(running_agents: u32) -> (i32, i32, Vec<u8>) {
    let size: usize = 32;
    let mut data = vec![0u8; size * size * 4];
    let cx = (size as f32 - 1.0) * 0.5;
    let cy = (size as f32 - 1.0) * 0.5;
    let radius = 12.5_f32;
    let tilt = 30.0_f32.to_radians();
    let cos_t = tilt.cos();
    let sin_t = tilt.sin();

    for py in 0..size {
        for px in 0..size {
            let dx = px as f32 - cx;
            let dy = py as f32 - cy;
            // Rotate into star local frame
            let rx = dx * cos_t + dy * sin_t;
            let ry = -dx * sin_t + dy * cos_t;

            // Astroid / 4-point star implicit curve: (|x|/r)^0.58 + (|y|/r)^0.58 <= 1
            let ax = (rx.abs() / radius).powf(0.58);
            let ay = (ry.abs() / radius).powf(0.58);
            let dist = ax + ay;

            let mut alpha = if dist <= 0.92 {
                1.0_f32
            } else if dist <= 1.04 {
                ((1.04 - dist) / 0.12).clamp(0.0, 1.0)
            } else {
                0.0_f32
            };

            let mut r = 0x4F_u8;
            let mut g = 0x8C_u8;
            let mut b = 0xFF_u8;

            if alpha > 0.0 {
                let t = ((dx + dy) / (2.0 * radius) + 0.5).clamp(0.0, 1.0);
                r = (122.0 + (115.0 - 122.0) * t).round() as u8;
                g = (184.0 + (97.0 - 184.0) * t).round() as u8;
                b = (255.0 + (250.0 - 255.0) * t).round() as u8;
            }

            // Active agent indicator dot in bottom-right corner
            if running_agents > 0 {
                let bdx = px as f32 - 25.0;
                let bdy = py as f32 - 25.0;
                let bdist = (bdx * bdx + bdy * bdy).sqrt();
                if bdist <= 4.5 {
                    let dot_a = if bdist <= 3.6 {
                        1.0
                    } else {
                        ((4.5 - bdist) / 0.9).clamp(0.0, 1.0)
                    };
                    if dot_a > alpha {
                        alpha = dot_a;
                    }
                    r = 0x6C;
                    g = 0xC0;
                    b = 0x8B;
                }
            }

            let a_u8 = (alpha * 255.0).round() as u8;
            // SNI IconPixmap uses premultiplied or straight ARGB32 big-endian (A, R, G, B)
            let off = (py * size + px) * 4;
            data[off] = a_u8;
            data[off + 1] = r;
            data[off + 2] = g;
            data[off + 3] = b;
        }
    }

    (size as i32, size as i32, data)
}

pub struct StatusNotifierItemService {
    state: Arc<Mutex<NativeHostState>>,
    event_tx: async_channel::Sender<PlatformEvent>,
}

impl StatusNotifierItemService {
    pub fn new(
        state: Arc<Mutex<NativeHostState>>,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> Self {
        Self { state, event_tx }
    }

    fn snapshot(&self) -> NativeHostState {
        self.state
            .lock()
            .map(|g| g.clone())
            .expect("linux SNI state lock")
    }
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItemService {
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".to_string()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        "antigravity-usage-monitor".to_string()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        "Antigravity Usage Monitor".to_string()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".to_string()
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let st = self.snapshot();
        let active = if st.metrics.show_running_agents {
            st.metrics.running_agents
        } else {
            0
        };
        vec![render_sni_icon_argb32(active)]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        Vec::new()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("valid dbus menu path")
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        let st = self.snapshot();
        (
            String::new(),
            Vec::new(),
            "Antigravity Usage Monitor".to_string(),
            st.metrics.tooltip,
        )
    }

    /// GNOME / Ubuntu AppIndicator extension reads `X-Ayatana-Label` to render live compact
    /// metrics directly in the top bar next to the tray icon.
    #[zbus(property(emits_changed_signal = "false"), name = "X-Ayatana-Label")]
    fn x_ayatana_label(&self) -> String {
        let st = self.snapshot();
        if !st.taskbar_dock_enabled {
            return String::new();
        }
        format_compact_bar_label(&st.metrics)
    }

    #[zbus(property(emits_changed_signal = "false"), name = "X-Ayatana-Label-Guide")]
    fn x_ayatana_label_guide(&self) -> String {
        "5H 100% · WK 100% · $99.9".to_string()
    }

    fn activate(&self, x: i32, y: i32) {
        let _ = self
            .event_tx
            .try_send(PlatformEvent::TogglePanel(PanelAnchor::TrayPoint { x, y }));
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.event_tx.try_send(PlatformEvent::RefreshNow);
    }

    fn context_menu(&self, x: i32, y: i32) {
        let _ = self
            .event_tx
            .try_send(PlatformEvent::TogglePanel(PanelAnchor::TrayPoint { x, y }));
    }

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

pub struct DBusMenuService {
    state: Arc<Mutex<NativeHostState>>,
    event_tx: async_channel::Sender<PlatformEvent>,
    revision: Arc<AtomicU32>,
    supports_floating: bool,
}

impl DBusMenuService {
    pub fn new(
        state: Arc<Mutex<NativeHostState>>,
        event_tx: async_channel::Sender<PlatformEvent>,
        revision: Arc<AtomicU32>,
        supports_floating: bool,
    ) -> Self {
        Self {
            state,
            event_tx,
            revision,
            supports_floating,
        }
    }

    fn snapshot(&self) -> NativeHostState {
        self.state
            .lock()
            .map(|g| g.clone())
            .expect("linux dbusmenu state lock")
    }

    fn make_item_props(
        label: &str,
        toggle_type: Option<&str>,
        toggle_state: Option<i32>,
    ) -> HashMap<String, OwnedVariant> {
        let mut props = HashMap::new();
        props.insert("label".to_string(), OwnedVariant::from(Str::from(label)));
        props.insert("enabled".to_string(), OwnedVariant::from(true));
        props.insert("visible".to_string(), OwnedVariant::from(true));
        if let Some(tt) = toggle_type {
            props.insert(
                "toggle-type".to_string(),
                OwnedVariant::from(Str::from(tt)),
            );
        }
        if let Some(ts) = toggle_state {
            props.insert("toggle-state".to_string(), OwnedVariant::from(ts));
        }
        props
    }

    fn make_sep_props() -> HashMap<String, OwnedVariant> {
        let mut props = HashMap::new();
        props.insert(
            "type".to_string(),
            OwnedVariant::from(Str::from("separator")),
        );
        props.insert("visible".to_string(), OwnedVariant::from(true));
        props
    }

    fn item_variant(id: i32, props: HashMap<String, OwnedVariant>) -> Option<OwnedVariant> {
        let children: Vec<OwnedVariant> = Vec::new();
        let st = Structure::from((id, props, children));
        OwnedVariant::try_from(st).ok()
    }

    fn build_root_layout(&self) -> (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>) {
        let state = self.snapshot();
        let mut children: Vec<OwnedVariant> = Vec::new();

        let push = |list: &mut Vec<OwnedVariant>, id: i32, props: HashMap<String, OwnedVariant>| {
            if let Some(v) = Self::item_variant(id, props) {
                list.push(v);
            }
        };

        push(
            &mut children,
            MENU_TOGGLE_PANEL,
            Self::make_item_props(
                if state.panel_visible {
                    "隐藏概览弹窗"
                } else {
                    "打开概览弹窗"
                },
                None,
                None,
            ),
        );
        push(
            &mut children,
            MENU_OPEN_DASHBOARD,
            Self::make_item_props("打开详情仪表盘...", None, None),
        );
        push(
            &mut children,
            MENU_REFRESH_NOW,
            Self::make_item_props("立即刷新数据", None, None),
        );
        push(
            &mut children,
            MENU_SYNC_QUOTA,
            Self::make_item_props("后台同步官方配额", None, None),
        );
        push(
            &mut children,
            MENU_OPEN_SETTINGS,
            Self::make_item_props("打开设置中心...", None, None),
        );

        if self.supports_floating {
            push(&mut children, MENU_SEP_1, Self::make_sep_props());
            push(
                &mut children,
                MENU_TOGGLE_FLOATING,
                Self::make_item_props(
                    if state.floating_widget_enabled {
                        "隐藏桌面悬浮层"
                    } else {
                        "显示桌面悬浮层"
                    },
                    None,
                    None,
                ),
            );
            push(
                &mut children,
                MENU_FLOATING_BALL,
                Self::make_item_props(
                    "悬浮球模式",
                    Some("radio"),
                    Some(if state.floating_mode == FloatingWidgetMode::Ball {
                        1
                    } else {
                        0
                    }),
                ),
            );
            push(
                &mut children,
                MENU_FLOATING_CAPSULE,
                Self::make_item_props(
                    "悬浮胶囊模式",
                    Some("radio"),
                    Some(if state.floating_mode == FloatingWidgetMode::Capsule {
                        1
                    } else {
                        0
                    }),
                ),
            );
            push(
                &mut children,
                MENU_FLOATING_AUTO_HIDE,
                Self::make_item_props(
                    "贴边自动半隐藏",
                    Some("checkmark"),
                    Some(if state.floating_auto_hide { 1 } else { 0 }),
                ),
            );
        }

        push(&mut children, MENU_SEP_2, Self::make_sep_props());
        push(
            &mut children,
            MENU_QUIT,
            Self::make_item_props("退出 Antigravity Usage Monitor", None, None),
        );

        let mut root_props = HashMap::new();
        root_props.insert(
            "children-display".to_string(),
            OwnedVariant::from(Str::from("submenu")),
        );
        (0, root_props, children)
    }
}

#[interface(name = "com.canonical.dbusmenu")]
impl DBusMenuService {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }

    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }

    fn get_layout(
        &self,
        _parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>)) {
        (
            self.revision.load(Ordering::Relaxed),
            self.build_root_layout(),
        )
    }

    fn get_group_properties(
        &self,
        _ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedVariant>)> {
        Vec::new()
    }

    fn get_property(&self, _id: i32, _name: String) -> OwnedVariant {
        OwnedVariant::from(Str::from(""))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedVariant, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let ev = match id {
            MENU_TOGGLE_PANEL => Some(PlatformEvent::TogglePanel(PanelAnchor::TrayPoint {
                x: 1600,
                y: 36,
            })),
            MENU_OPEN_DASHBOARD => Some(PlatformEvent::OpenDashboard),
            MENU_REFRESH_NOW => Some(PlatformEvent::RefreshNow),
            MENU_SYNC_QUOTA => Some(PlatformEvent::SyncOfficialQuotaNow),
            MENU_OPEN_SETTINGS => Some(PlatformEvent::OpenSettings),
            MENU_TOGGLE_FLOATING => Some(PlatformEvent::ToggleFloatingWidget),
            MENU_FLOATING_BALL => Some(PlatformEvent::SetFloatingMode(FloatingWidgetMode::Ball)),
            MENU_FLOATING_CAPSULE => {
                Some(PlatformEvent::SetFloatingMode(FloatingWidgetMode::Capsule))
            }
            MENU_FLOATING_AUTO_HIDE => Some(PlatformEvent::ToggleFloatingAutoHide),
            MENU_QUIT => Some(PlatformEvent::QuitApp),
            _ => None,
        };
        if let Some(ev) = ev {
            let _ = self.event_tx.try_send(ev);
        }
    }

    fn about_to_show(&self, _id: i32) -> bool {
        true
    }
}

pub async fn register_with_watcher(conn: &Connection, bus_name: &str) {
    let _ = conn
        .call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.kde.StatusNotifierWatcher"),
            "RegisterStatusNotifierItem",
            &(bus_name,),
        )
        .await;
}

pub async fn emit_state_signals(conn: &Connection, state: &NativeHostState, revision: u32) {
    let label = if state.taskbar_dock_enabled {
        format_compact_bar_label(&state.metrics)
    } else {
        String::new()
    };
    let guide = "5H 100% · WK 100% · $99.9";
    let none_dest: Option<BusName<'_>> = None;

    let _ = conn
        .emit_signal(none_dest.clone(), SNI_PATH, SNI_INTERFACE, "NewIcon", &())
        .await;
    let _ = conn
        .emit_signal(
            none_dest.clone(),
            SNI_PATH,
            SNI_INTERFACE,
            "NewToolTip",
            &(),
        )
        .await;
    let _ = conn
        .emit_signal(
            none_dest.clone(),
            SNI_PATH,
            SNI_INTERFACE,
            "XAyatanaNewLabel",
            &(label, guide),
        )
        .await;
    let _ = conn
        .emit_signal(
            none_dest,
            MENU_PATH,
            MENU_INTERFACE,
            "LayoutUpdated",
            &(revision, 0i32),
        )
        .await;
}

/// Sends a standard Freedesktop desktop notification via `org.freedesktop.Notifications.Notify`.
pub async fn send_dbus_notification(
    conn: &Connection,
    title: &str,
    body: &str,
    severity: NotificationSeverity,
) {
    let urgency: u8 = match severity {
        NotificationSeverity::Critical => 2,
        NotificationSeverity::Warning => 1,
        NotificationSeverity::Info => 0,
    };
    let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
    hints.insert("urgency", Variant::new(urgency));
    let actions: Vec<&str> = Vec::new();
    let _ = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Antigravity Usage Monitor",
                0u32,
                "antigravity-usage-monitor",
                title,
                body,
                actions,
                hints,
                5000i32,
            ),
        )
        .await;
}
