//! Semantic theme engine for `media-conv-gui`.
//!
//! Provides `ThemeMode::Dark` and `ThemeMode::Light` semantic color tokens
//! inspired by the dual-skin layout documented in `docs/01-ui-interaction-spec.md`
//! (`Skin\Default` dark purple/indigo vs `Skin\Light` light neutral/rose-accent),
//! using pure color tokens with zero copied proprietary visual assets.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn palette(self) -> SemanticPalette {
        match self {
            Self::Dark => SemanticPalette::dark(),
            Self::Light => SemanticPalette::light(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SemanticPalette {
    pub bg_canvas: Color32,
    pub bg_sidebar: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub border_subtle: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent_primary: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub status_success: Color32,
    pub status_warning: Color32,
    pub status_danger: Color32,
    pub status_info: Color32,
}

impl SemanticPalette {
    /// Dark palette (violet accent on deep slate surfaces).
    pub fn dark() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(0x16, 0x16, 0x1D),
            bg_sidebar: Color32::from_rgb(0x1E, 0x1E, 0x28),
            bg_surface: Color32::from_rgb(0x25, 0x25, 0x33),
            bg_elevated: Color32::from_rgb(0x2E, 0x2E, 0x3F),
            border_subtle: Color32::from_rgb(0x3D, 0x3D, 0x52),
            text_primary: Color32::from_rgb(0xF2, 0xF2, 0xF7),
            text_secondary: Color32::from_rgb(0xC2, 0xC2, 0xD1),
            text_muted: Color32::from_rgb(0xAE, 0xAE, 0xC3),
            accent_primary: Color32::from_rgb(0x70, 0x3E, 0xFF),
            accent_hover: Color32::from_rgb(0x88, 0x5F, 0xFF),
            accent_text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            status_success: Color32::from_rgb(0x2E, 0xCC, 0x71),
            status_warning: Color32::from_rgb(0xF5, 0x9E, 0x0B),
            status_danger: Color32::from_rgb(0xFF, 0x87, 0x87),
            status_info: Color32::from_rgb(0x93, 0xC5, 0xFD),
        }
    }

    /// Light palette (high-contrast rose-magenta accent on crisp light surfaces).
    pub fn light() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(0xF5, 0xF5, 0xF8),
            bg_sidebar: Color32::from_rgb(0xEC, 0xEC, 0xF2),
            bg_surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            bg_elevated: Color32::from_rgb(0xF0, 0xF0, 0xF6),
            border_subtle: Color32::from_rgb(0xCC, 0xBC, 0xC4),
            text_primary: Color32::from_rgb(0x18, 0x18, 0x20),
            text_secondary: Color32::from_rgb(0x45, 0x45, 0x54),
            text_muted: Color32::from_rgb(0x63, 0x63, 0x72),
            accent_primary: Color32::from_rgb(0xD6, 0x1F, 0x60),
            accent_hover: Color32::from_rgb(0xE8, 0x33, 0x72),
            accent_text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            status_success: Color32::from_rgb(0x12, 0x71, 0x34),
            status_warning: Color32::from_rgb(0x96, 0x44, 0x09),
            status_danger: Color32::from_rgb(0xB9, 0x1C, 0x1C),
            status_info: Color32::from_rgb(0x1D, 0x4E, 0xD8),
        }
    }

    /// Apply this palette to an `egui::Context`.
    pub fn apply(&self, ctx: &egui::Context, mode: ThemeMode) {
        let mut visuals = match mode {
            ThemeMode::Dark => Visuals::dark(),
            ThemeMode::Light => Visuals::light(),
        };
        visuals.panel_fill = self.bg_canvas;
        visuals.window_fill = self.bg_surface;
        visuals.extreme_bg_color = self.bg_elevated;
        visuals.faint_bg_color = self.bg_sidebar;
        visuals.override_text_color = Some(self.text_primary);
        visuals.error_fg_color = self.status_danger;
        visuals.hyperlink_color = self.accent_primary;
        visuals.selection.bg_fill = self.accent_primary;
        visuals.selection.stroke = Stroke::new(2.0_f32, self.text_primary);

        visuals.widgets.noninteractive.bg_fill = self.bg_surface;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

        visuals.widgets.inactive.bg_fill = self.bg_elevated;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

        visuals.widgets.hovered.bg_fill = self.accent_hover;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.accent_text);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent_hover);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

        visuals.widgets.active.bg_fill = self.accent_primary;
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.accent_text);
        visuals.widgets.active.bg_stroke = Stroke::new(2.0_f32, self.text_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);

        ctx.set_theme(match mode {
            ThemeMode::Light => egui::ThemePreference::Light,
            ThemeMode::Dark => egui::ThemePreference::Dark,
        });
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|s| {
            // Keep the gutter between neighboring queue actions inert.
            s.interaction.interact_radius = 1.;
            s.spacing.interact_size.y = 28.;
            s.spacing.item_spacing = egui::vec2(9., 6.);
            s.spacing.button_padding = egui::vec2(8., 5.);
        });
    }
}

/// Relative luminance per WCAG 2.1.
#[cfg(test)]
pub fn relative_luminance(c: Color32) -> f64 {
    fn channel(v: u8) -> f64 {
        let s = v as f64 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio between two colors (`1.0..=21.0`).
#[cfg(test)]
pub fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_primary_text_meet_wcag_aa() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = mode.palette();
            for color in [
                p.status_info,
                p.status_danger,
                p.status_success,
                p.status_warning,
                p.text_muted,
            ] {
                assert!(
                    contrast_ratio(color, p.bg_surface) >= 4.5,
                    "{mode:?} {color:?}"
                );
            }
            assert!(
                contrast_ratio(p.text_primary, p.bg_canvas) >= 7.0,
                "{mode:?} primary text on canvas contrast too low"
            );
            assert!(
                contrast_ratio(p.text_primary, p.bg_surface) >= 7.0,
                "{mode:?} primary text on surface contrast too low"
            );
            assert!(
                contrast_ratio(p.text_secondary, p.bg_surface) >= 4.5,
                "{mode:?} secondary text on surface contrast too low"
            );
            assert!(
                contrast_ratio(p.accent_text, p.accent_primary) >= 4.5,
                "{mode:?} accent text on accent button contrast too low"
            );
            assert!(
                contrast_ratio(p.text_muted, p.bg_canvas) >= 4.5,
                "{mode:?} muted text on canvas contrast too low"
            );
        }
    }

    #[test]
    fn theme_toggle_cycles() {
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
    }
}
