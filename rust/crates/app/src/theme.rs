use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Hsla, Rgba, rgba};
use usage_core::QuotaLevel;

static PALETTE_IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// Visual design tokens aligned with `Sources/AntigravityUsageMonitor/Theme.swift`,
/// supporting both dark and light appearance across Panel, Settings, and Floating views.
pub struct Palette;

impl Palette {
    pub const ACCENT_HEX: u32 = 0x4F8CFF;

    pub fn set_light_mode(is_light: bool) {
        PALETTE_IS_LIGHT.store(is_light, Ordering::Relaxed);
    }

    pub fn is_light() -> bool {
        PALETTE_IS_LIGHT.load(Ordering::Relaxed)
    }

    pub fn accent() -> Hsla {
        if Self::is_light() {
            hex(0x2563EB, 1.0)
        } else {
            hex(Self::ACCENT_HEX, 1.0)
        }
    }

    pub fn panel_backdrop() -> Hsla {
        if Self::is_light() {
            // Frosted crisp alabaster glass for Light appearance.
            rgba(0xF6F8FBF5).into()
        } else {
            // Translucent deep charcoal glass layered over Acrylic / Vibrancy.
            rgba(0x14171FE8).into()
        }
    }

    pub fn panel_border() -> Hsla {
        if Self::is_light() {
            rgba(0x14151822).into()
        } else {
            rgba(0xFFFFFF1F).into()
        }
    }

    pub fn settings_bg() -> Hsla {
        if Self::is_light() {
            hex(0xF4F6FA, 1.0)
        } else {
            hex(0x11131A, 1.0)
        }
    }

    pub fn card_bg() -> Hsla {
        if Self::is_light() {
            hex(0xFFFFFF, 1.0)
        } else {
            hex(0x181B24, 1.0)
        }
    }

    pub fn card_border() -> Hsla {
        if Self::is_light() {
            rgba(0x1415181A).into()
        } else {
            rgba(0xFFFFFF12).into()
        }
    }

    pub fn sub_surface() -> Hsla {
        if Self::is_light() {
            hex(0xEEF2F7, 1.0)
        } else {
            hex(0x0D1017, 1.0)
        }
    }

    pub fn accent_pill_bg() -> Hsla {
        if Self::is_light() {
            hex(0x2563EB, 0.14)
        } else {
            hex(0x4F8CFF, 0.24)
        }
    }

    pub fn accent_pill_border() -> Hsla {
        if Self::is_light() {
            hex(0x2563EB, 0.42)
        } else {
            hex(0x4F8CFF, 0.55)
        }
    }

    pub fn accent_pill_text() -> Hsla {
        if Self::is_light() {
            hex(0x1D4ED8, 1.0)
        } else {
            hex(0xC2DCFF, 1.0)
        }
    }

    pub fn thinking_tag_text() -> Hsla {
        if Self::is_light() {
            hex(0x6D28D9, 1.0)
        } else {
            hex(0xC4B5FD, 1.0)
        }
    }

    pub fn bar_muted() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.22)
        } else {
            rgba(0xFFFFFF45).into()
        }
    }

    pub fn cache_bar() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.42)
        } else {
            rgba(0xFFFFFF99).into()
        }
    }

    pub fn floating_bg(opacity: f32) -> Hsla {
        let a = (opacity.clamp(0.55, 1.0) * 234.0).round() as u32;
        rgba((0x161A23 << 8) | a).into()
    }

    pub fn floating_hover_bg(opacity: f32) -> Hsla {
        let a = (opacity.clamp(0.55, 1.0) * 246.0).round() as u32;
        rgba((0x1E2433 << 8) | a).into()
    }

    pub fn floating_border() -> Hsla {
        rgba(0xFFFFFF26).into()
    }

    pub fn control_surface() -> Hsla {
        if Self::is_light() {
            rgba(0x1415180E).into()
        } else {
            rgba(0xFFFFFF11).into()
        }
    }

    pub fn control_selected() -> Hsla {
        if Self::is_light() {
            rgba(0x1415181E).into()
        } else {
            rgba(0xFFFFFF24).into()
        }
    }

    pub fn hover_surface() -> Hsla {
        if Self::is_light() {
            rgba(0x14151812).into()
        } else {
            rgba(0xFFFFFF16).into()
        }
    }

    pub fn text() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 1.0)
        } else {
            rgba(0xFFFFFFEB).into()
        }
    }

    pub fn secondary() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.68)
        } else {
            rgba(0xFFFFFF94).into()
        }
    }

    pub fn tertiary() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.48)
        } else {
            rgba(0xFFFFFF61).into()
        }
    }

    pub fn track() -> Hsla {
        if Self::is_light() {
            rgba(0x14151818).into()
        } else {
            rgba(0xFFFFFF17).into()
        }
    }

    pub fn divider() -> Hsla {
        if Self::is_light() {
            rgba(0x14151816).into()
        } else {
            rgba(0xFFFFFF14).into()
        }
    }

    pub fn live_green() -> Hsla {
        if Self::is_light() {
            hex(0x15803D, 1.0)
        } else {
            hex(0x6CC08B, 1.0)
        }
    }

    pub fn warning() -> Hsla {
        if Self::is_light() {
            hex(0xD97706, 1.0)
        } else {
            hex(0xE3A24B, 1.0)
        }
    }

    pub fn critical() -> Hsla {
        if Self::is_light() {
            hex(0xDC2626, 1.0)
        } else {
            hex(0xE5584F, 1.0)
        }
    }

    pub fn input_dot() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.65)
        } else {
            rgba(0xFFFFFF9E).into()
        }
    }

    pub fn output_dot() -> Hsla {
        if Self::is_light() {
            hex(0x141518, 0.34)
        } else {
            rgba(0xFFFFFF5C).into()
        }
    }

    pub fn quota_level(level: QuotaLevel) -> Hsla {
        if Self::is_light() {
            hex(level.light_taskbar_rgb_hex(), 1.0)
        } else {
            hex(level.dark_rgb_hex(), 1.0)
        }
    }
}

/// Complete light/dark color token set aligned 1:1 with `plugin/ui/src/styles.css`.
#[derive(Clone, Copy)]
pub struct DashColors {
    pub is_light: bool,
    pub window_bg: Hsla,
    pub top_bar_bg: Hsla,
    pub rail_bg: Hsla,
    pub pane_bg: Hsla,
    pub drawer_bg: Hsla,
    pub row_hover_bg: Hsla,
    pub row_selected_bg: Hsla,
    pub child_row_bg: Hsla,
    pub control_bg: Hsla,
    pub control_selected_bg: Hsla,
    pub control_border: Hsla,
    pub input_bg: Hsla,
    pub divider: Hsla,
    pub divider_subtle: Hsla,
    pub track: Hsla,
    pub bar_muted: Hsla,
    pub cache_bar: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub tertiary: Hsla,
    pub input_dot: Hsla,
    pub output_dot: Hsla,
    pub accent: Hsla,
    pub live_green: Hsla,
    pub warning: Hsla,
    pub peak_tick: Hsla,
    pub ctx_input_bar: Hsla,
    pub source_desktop_bg: Hsla,
    pub source_desktop_fg: Hsla,
    pub source_cli_bg: Hsla,
    pub source_cli_fg: Hsla,
    pub source_ext_bg: Hsla,
    pub source_ext_fg: Hsla,
    pub badge_current_bg: Hsla,
    pub badge_current_fg: Hsla,
    pub badge_drift_bg: Hsla,
    pub badge_drift_fg: Hsla,
    pub badge_hard_bg: Hsla,
    pub badge_hard_fg: Hsla,
    pub badge_suspect_bg: Hsla,
    pub badge_suspect_fg: Hsla,
    pub req_peak_bg: Hsla,
    pub req_peak_text: Hsla,
    pub third_party_title: Hsla,
}

impl DashColors {
    pub fn new(is_light: bool) -> Self {
        if is_light {
            Self {
                is_light: true,
                window_bg: hex(0xFFFFFF, 1.0),
                top_bar_bg: hex(0xFAFAFC, 1.0),
                rail_bg: hex(0xF7F8FA, 1.0),
                pane_bg: hex(0xFFFFFF, 1.0),
                drawer_bg: hex(0xFAFBFD, 1.0),
                row_hover_bg: hex(0x141518, 0.04),
                row_selected_bg: hex(0x4F8CFF, 0.09),
                child_row_bg: hex(0x141518, 0.02),
                control_bg: hex(0x141518, 0.05),
                control_selected_bg: hex(0xFFFFFF, 1.0),
                control_border: hex(0x141518, 0.12),
                input_bg: hex(0x141518, 0.035),
                divider: hex(0x141518, 0.09),
                divider_subtle: hex(0x141518, 0.055),
                track: hex(0x141518, 0.10),
                bar_muted: hex(0x141518, 0.17),
                cache_bar: hex(0x141518, 0.36),
                text: hex(0x141518, 1.0),
                secondary: hex(0x141518, 0.64),
                tertiary: hex(0x141518, 0.44),
                input_dot: hex(0x141518, 0.62),
                output_dot: hex(0x141518, 0.30),
                accent: hex(0x4F8CFF, 1.0),
                live_green: hex(0x218C44, 1.0),
                warning: hex(0xBD7415, 1.0),
                peak_tick: hex(0x141518, 0.65),
                ctx_input_bar: hex(0x646B78, 0.85),
                source_desktop_bg: hex(0x141518, 0.065),
                source_desktop_fg: hex(0x141518, 0.62),
                source_cli_bg: hex(0x4F8CFF, 0.13),
                source_cli_fg: hex(0x2C6BE8, 1.0),
                source_ext_bg: hex(0x7C4DFF, 0.11),
                source_ext_fg: hex(0x6D3DF2, 1.0),
                badge_current_bg: hex(0x4F8CFF, 0.13),
                badge_current_fg: hex(0x2C6BE8, 1.0),
                badge_drift_bg: hex(0xE3A24B, 0.18),
                badge_drift_fg: hex(0xA6620B, 1.0),
                badge_hard_bg: hex(0xE5584F, 0.14),
                badge_hard_fg: hex(0xC83129, 1.0),
                badge_suspect_bg: hex(0xE3A24B, 0.16),
                badge_suspect_fg: hex(0xA6620B, 1.0),
                req_peak_bg: hex(0xE3A24B, 0.12),
                req_peak_text: hex(0xB4690E, 1.0),
                third_party_title: hex(0x7C4DFF, 1.0),
            }
        } else {
            Self {
                is_light: false,
                window_bg: hex(0x181A20, 1.0),
                top_bar_bg: hex(0x1B1D24, 1.0),
                rail_bg: hex(0x191B22, 1.0),
                pane_bg: hex(0x14161B, 1.0),
                drawer_bg: hex(0x111318, 1.0),
                row_hover_bg: rgba(0xFFFFFF07).into(),
                row_selected_bg: hex(0x4F8CFF, 0.13),
                child_row_bg: rgba(0xFFFFFF03).into(),
                control_bg: rgba(0xFFFFFF11).into(),
                control_selected_bg: rgba(0xFFFFFF24).into(),
                control_border: rgba(0xFFFFFF16).into(),
                input_bg: rgba(0xFFFFFF0A).into(),
                divider: rgba(0xFFFFFF14).into(),
                divider_subtle: rgba(0xFFFFFF08).into(),
                track: rgba(0xFFFFFF17).into(),
                bar_muted: rgba(0xFFFFFF45).into(),
                cache_bar: rgba(0xFFFFFF99).into(),
                text: rgba(0xFFFFFFEB).into(),
                secondary: rgba(0xFFFFFF94).into(),
                tertiary: rgba(0xFFFFFF61).into(),
                input_dot: rgba(0xFFFFFF9E).into(),
                output_dot: rgba(0xFFFFFF5C).into(),
                accent: hex(Palette::ACCENT_HEX, 1.0),
                live_green: hex(0x6CC08B, 1.0),
                warning: hex(0xE3A24B, 1.0),
                peak_tick: rgba(0xFFFFFFCC).into(),
                ctx_input_bar: hex(0xD5DAE3, 0.85),
                source_desktop_bg: rgba(0xFFFFFF10).into(),
                source_desktop_fg: rgba(0xFFFFFF94).into(),
                source_cli_bg: hex(0x4F8CFF, 0.18),
                source_cli_fg: hex(0x8EC0FF, 1.0),
                source_ext_bg: hex(0x4F8CFF, 0.14),
                source_ext_fg: hex(0x9BC6FF, 1.0),
                badge_current_bg: hex(0x4F8CFF, 0.18),
                badge_current_fg: hex(0x9BC6FF, 1.0),
                badge_drift_bg: hex(0xE3A24B, 0.18),
                badge_drift_fg: hex(0xF6CF8C, 1.0),
                badge_hard_bg: hex(0xE5584F, 0.22),
                badge_hard_fg: hex(0xFFB4AF, 1.0),
                badge_suspect_bg: hex(0xE3A24B, 0.18),
                badge_suspect_fg: hex(0xF6CF8C, 1.0),
                req_peak_bg: hex(0xE3A24B, 0.10),
                req_peak_text: hex(0xF6CF8C, 1.0),
                third_party_title: hex(0xC4B5FD, 1.0),
            }
        }
    }

    pub fn quota_level(&self, level: QuotaLevel) -> Hsla {
        if self.is_light {
            hex(level.light_taskbar_rgb_hex(), 1.0)
        } else {
            hex(level.dark_rgb_hex(), 1.0)
        }
    }
}

pub fn hex(rgb: u32, alpha: f32) -> Hsla {
    Rgba {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
    .into()
}
