//! Live Omarchy desktop theme integration:
//! - Reads `~/.local/state/omarchy/current/theme/colors.toml` (falling back to
//!   `~/.config/omarchy/current/theme/colors.toml`).
//! - Detects light vs dark themes from background luminance and derives a
//!   high-contrast GTK4 palette (`@define-color` overrides).
//! - Matches Hyprland `decoration:rounding` (sharp 0px on Omarchy's default,
//!   or the active theme/user radius).
//! - Watches for live theme changes via `gio::FileMonitor` (zero polling).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gio::prelude::{FileExt, FileMonitorExt};
use gtk4::{gio, glib};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn parse_hex(raw: &str) -> Option<Self> {
        let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
                Some(Self::new(r * 17, g * 17, b * 17))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::new(r, g, b))
            }
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn rgba(self, alpha: f32) -> String {
        format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, alpha)
    }

    /// Linear WCAG relative luminance in `[0.0, 1.0]`.
    pub fn luminance(self) -> f64 {
        fn channel(v: u8) -> f64 {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    pub fn is_light(self) -> bool {
        self.luminance() > 0.22
    }

    /// Blend `self` toward `other` by `t` in `[0.0, 1.0]`.
    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let lerp = |a: u8, b: u8| -> u8 {
            ((f32::from(a) * (1.0 - t) + f32::from(b) * t).round()).clamp(0.0, 255.0) as u8
        };
        Self::new(
            lerp(self.r, other.r),
            lerp(self.g, other.g),
            lerp(self.b, other.b),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub accent: Rgb,
    pub background: Rgb,
    pub foreground: Rgb,
    pub selection_bg: Option<Rgb>,
    pub cursor: Option<Rgb>,
    pub green: Option<Rgb>,
    pub is_light: bool,
}

impl Palette {
    pub fn accent_foreground(&self) -> Rgb {
        if self.accent.luminance() > 0.25 {
            Rgb::new(16, 16, 20)
        } else {
            Rgb::new(250, 250, 252)
        }
    }
}

/// Candidate paths for Omarchy's active theme `colors.toml` (state dir first, legacy config fallback).
pub fn colors_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".local/state/omarchy/current/theme/colors.toml"));
        paths.push(home.join(".config/omarchy/current/theme/colors.toml"));
    }
    paths
}

/// Directory to watch for live theme switches. Watches the active theme dir or
/// its nearest existing ancestor so installing/switching Omarchy later works.
pub fn watch_dir() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let preferred = home.join(".local/state/omarchy/current/theme");
    let legacy = home.join(".config/omarchy/current/theme");
    for candidate in [&preferred, &legacy] {
        if candidate.exists() {
            return Some(candidate.clone());
        }
    }
    // Walk up from preferred to find nearest existing ancestor inside $HOME.
    let mut cur = preferred.as_path();
    while let Some(parent) = cur.parent() {
        if parent.exists() && parent.starts_with(&home) {
            return Some(parent.to_path_buf());
        }
        cur = parent;
    }
    None
}

/// Read the active Omarchy theme palette if present on this system.
pub fn load_palette() -> Option<Palette> {
    for path in colors_paths() {
        if let Some(palette) = read_palette_from(&path) {
            return Some(palette);
        }
    }
    None
}

pub fn read_palette_from(path: &Path) -> Option<Palette> {
    let raw = fs::read_to_string(path).ok()?;
    parse_colors_toml(&raw)
}

/// Parse Omarchy `colors.toml` values (quoted, bare, or with trailing `#` comments).
pub fn parse_colors_toml(raw: &str) -> Option<Palette> {
    let mut map: HashMap<String, Rgb> = HashMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if let Some(rgb) = extract_color_value(val) {
            map.insert(key, rgb);
        }
    }
    let background = map
        .get("background")
        .or_else(|| map.get("color0"))
        .copied()?;
    let foreground = map
        .get("foreground")
        .or_else(|| map.get("color7"))
        .or_else(|| map.get("color15"))
        .copied()?;
    let accent = map
        .get("accent")
        .or_else(|| map.get("color4"))
        .or_else(|| map.get("color12"))
        .or_else(|| map.get("color5"))
        .copied()
        .unwrap_or(Rgb::new(255, 90, 31));
    let selection_bg = map.get("selection_background").copied();
    let cursor = map.get("cursor").copied();
    let green = map.get("color2").or_else(|| map.get("color10")).copied();
    Some(Palette {
        accent,
        background,
        foreground,
        selection_bg,
        cursor,
        green,
        is_light: background.is_light(),
    })
}

fn extract_color_value(raw: &str) -> Option<Rgb> {
    let val = raw.trim();
    if val.is_empty() {
        return None;
    }
    // Quoted value: `"#1e1e2e" # comment` or `'#1e1e2e'`
    for quote in ['"', '\''] {
        if let Some(rest) = val.strip_prefix(quote) {
            let inside = rest.split(quote).next()?;
            return Rgb::parse_hex(inside);
        }
    }
    // Bare value: `#1e1e2e # trailing comment`
    let token = val.split_whitespace().next()?;
    Rgb::parse_hex(token)
}

/// Generate GTK4 CSS variable overrides + corner radius rules for the active
/// Omarchy theme and Hyprland rounding.
pub fn build_css_override(palette: Option<&Palette>, rounding: Option<i32>) -> String {
    let mut css = String::new();
    if let Some(p) = palette {
        let bg = p.background;
        let fg = p.foreground;
        let accent = p.accent;
        let accent_fg = p.accent_foreground();
        let caret = p.cursor.unwrap_or(accent);

        let panel_bg = if p.is_light {
            bg.mix(Rgb::new(255, 255, 255), 0.15)
        } else {
            bg.mix(fg, 0.03)
        };
        let surface_bg = bg.mix(fg, if p.is_light { 0.04 } else { 0.055 });
        let rail_bg = bg.mix(fg, if p.is_light { 0.03 } else { 0.025 });
        let fg_dim = fg.mix(bg, 0.28);
        let fg_muted = fg.mix(bg, 0.48);
        let fg_placeholder = fg.mix(bg, 0.56);

        let accent_text = if p.is_light {
            accent.mix(Rgb::new(0, 0, 0), 0.22)
        } else {
            accent.mix(fg, 0.32)
        };
        let accent_hover = if p.is_light {
            accent.mix(Rgb::new(0, 0, 0), 0.10)
        } else {
            accent.mix(Rgb::new(255, 255, 255), 0.12)
        };
        let ok = p.green.unwrap_or(if p.is_light {
            Rgb::new(26, 127, 55)
        } else {
            Rgb::new(125, 255, 178)
        });

        let row_sel = p
            .selection_bg
            .map(|s| s.rgba(if p.is_light { 0.38 } else { 0.42 }))
            .unwrap_or_else(|| accent.rgba(if p.is_light { 0.15 } else { 0.16 }));
        let row_hover = fg.rgba(if p.is_light { 0.05 } else { 0.04 });
        let border = fg.rgba(if p.is_light { 0.14 } else { 0.13 });
        let border_subtle = fg.rgba(if p.is_light { 0.09 } else { 0.07 });
        let pill_bg = fg.rgba(if p.is_light { 0.07 } else { 0.06 });
        let pill_sel_bg = accent.rgba(if p.is_light { 0.18 } else { 0.20 });
        let pill_sel_border = accent.rgba(if p.is_light { 0.38 } else { 0.34 });
        let footer_bg = fg.rgba(if p.is_light { 0.03 } else { 0.025 });
        let kbd_bg = fg.rgba(if p.is_light { 0.08 } else { 0.07 });
        let kbd_shadow = if p.is_light {
            "rgba(0, 0, 0, 0.14)".to_string()
        } else {
            "rgba(0, 0, 0, 0.35)".to_string()
        };
        let note_bg = bg.mix(fg, 0.025).rgba(0.75);
        let rule_mid = accent.rgba(0.45);
        let rule_fade = fg.rgba(0.14);
        let rule_edge = accent.rgba(0.0);

        css.push_str(&format!(
            "@define-color flint_bg {bg};\n\
             @define-color flint_panel {panel};\n\
             @define-color flint_surface {surface};\n\
             @define-color flint_rail {rail};\n\
             @define-color flint_fg {fg};\n\
             @define-color flint_fg_dim {fg_dim};\n\
             @define-color flint_fg_muted {fg_muted};\n\
             @define-color flint_placeholder {placeholder};\n\
             @define-color flint_accent {accent};\n\
             @define-color flint_accent_fg {accent_fg};\n\
             @define-color flint_accent_text {accent_text};\n\
             @define-color flint_accent_hover {accent_hover};\n\
             @define-color flint_caret {caret};\n\
             @define-color flint_border {border};\n\
             @define-color flint_border_subtle {border_subtle};\n\
             @define-color flint_row_selected {row_sel};\n\
             @define-color flint_row_hover {row_hover};\n\
             @define-color flint_pill_bg {pill_bg};\n\
             @define-color flint_pill_selected_bg {pill_sel_bg};\n\
             @define-color flint_pill_selected_border {pill_sel_border};\n\
             @define-color flint_footer_bg {footer_bg};\n\
             @define-color flint_kbd_bg {kbd_bg};\n\
             @define-color flint_kbd_shadow {kbd_shadow};\n\
             @define-color flint_note_bg {note_bg};\n\
             @define-color flint_ok {ok};\n\
             .search-rule {{ background: linear-gradient(90deg, {rule_edge} 0%, {rule_mid} 14%, {rule_fade} 52%, {rule_edge} 100%); }}\n",
            bg = bg.hex(),
            panel = panel_bg.hex(),
            surface = surface_bg.hex(),
            rail = rail_bg.hex(),
            fg = fg.hex(),
            fg_dim = fg_dim.hex(),
            fg_muted = fg_muted.hex(),
            placeholder = fg_placeholder.hex(),
            accent = accent.hex(),
            accent_fg = accent_fg.hex(),
            accent_text = accent_text.hex(),
            accent_hover = accent_hover.hex(),
            caret = caret.hex(),
            ok = ok.hex(),
        ));
    }

    if let Some(r) = rounding {
        let r = r.clamp(0, 24);
        let row_r = r.min(8);
        let small_r = r.min(4);
        let pill_r = if r == 0 { 0 } else { 999 };
        css.push_str(&format!(
            ".panel {{ border-radius: {r}px; }}\n\
             .footer {{ border-bottom-left-radius: {r}px; border-bottom-right-radius: {r}px; }}\n\
             .action-panel, .prefs-card {{ border-radius: {r}px; }}\n\
             .row, .action-row, .chip, button.prefs-nav, button.prefs-btn, button.prefs-btn-primary {{ border-radius: {row_r}px; }}\n\
             .search-logo, .wordmark-logo, .live-thumb, .color-swatch, .kbd, .accent {{ border-radius: {small_r}px; }}\n\
             .pill, .mode-badge {{ border-radius: {pill_r}px; }}\n"
        ));
    }

    css
}

/// Live file monitor for Omarchy theme switches. Re-arms automatically because
/// Omarchy replaces symlinks/files when switching themes.
pub struct ThemeWatcher {
    _monitor: Rc<RefCell<Option<gio::FileMonitor>>>,
}

impl ThemeWatcher {
    pub fn start(on_change: Rc<dyn Fn()>) -> Self {
        let monitor: Rc<RefCell<Option<gio::FileMonitor>>> = Rc::new(RefCell::new(None));
        arm_monitor(monitor.clone(), on_change);
        Self { _monitor: monitor }
    }
}

fn arm_monitor(slot: Rc<RefCell<Option<gio::FileMonitor>>>, on_change: Rc<dyn Fn()>) {
    *slot.borrow_mut() = None;
    let Some(dir) = watch_dir() else {
        return;
    };
    let file = gio::File::for_path(&dir);
    let Ok(mon) = file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    else {
        return;
    };
    let slot_cb = slot.clone();
    let armed_once = Rc::new(RefCell::new(false));
    mon.connect_changed(move |_, _, _, event| {
        if !matches!(
            event,
            gio::FileMonitorEvent::Changed
                | gio::FileMonitorEvent::ChangesDoneHint
                | gio::FileMonitorEvent::Created
                | gio::FileMonitorEvent::MovedIn
                | gio::FileMonitorEvent::Renamed
                | gio::FileMonitorEvent::Deleted
        ) {
            return;
        }
        // Coalesce burst events from a theme switch into one reload on the main loop.
        if *armed_once.borrow() {
            return;
        }
        *armed_once.borrow_mut() = true;
        let armed = armed_once.clone();
        let on_change = on_change.clone();
        let slot_rearm = slot_cb.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
            *armed.borrow_mut() = false;
            on_change();
            arm_monitor(slot_rearm, on_change);
        });
    });
    *slot.borrow_mut() = Some(mon);
}

#[cfg(test)]
mod tests {
    use super::{Rgb, build_css_override, parse_colors_toml};

    #[test]
    fn parses_quoted_bare_and_commented_colors_toml() {
        let raw = r##"
# Omarchy theme
accent = "#89b4fa" # catppuccin blue
background = '#1e1e2e'
foreground = #cdd6f4 # light text
color2 = "#a6e3a1"
selection_background = "#313244"
"##;
        let p = parse_colors_toml(raw).expect("palette");
        assert_eq!(p.accent, Rgb::new(0x89, 0xb4, 0xfa));
        assert_eq!(p.background, Rgb::new(0x1e, 0x1e, 0x2e));
        assert_eq!(p.foreground, Rgb::new(0xcd, 0xd6, 0xf4));
        assert_eq!(p.green, Some(Rgb::new(0xa6, 0xe3, 0xa1)));
        assert!(!p.is_light);
        assert_eq!(p.accent_foreground(), Rgb::new(16, 16, 20));
    }

    #[test]
    fn detects_light_theme_and_high_contrast_accent_fg() {
        let raw = r##"
accent = "#1e66f5"
background = "#eff1f5"
foreground = "#4c4f69"
"##;
        let p = parse_colors_toml(raw).expect("light palette");
        assert!(p.is_light);
        assert_eq!(p.accent_foreground(), Rgb::new(250, 250, 252));
    }

    #[test]
    fn css_override_honors_sharp_omarchy_corners() {
        let p = parse_colors_toml(
            "accent = \"#89b4fa\"\nbackground = \"#1e1e2e\"\nforeground = \"#cdd6f4\"\n",
        )
        .unwrap();
        let css = build_css_override(Some(&p), Some(0));
        assert!(css.contains("@define-color flint_accent #89b4fa;"));
        assert!(css.contains(".panel { border-radius: 0px; }"));
        assert!(css.contains(".pill, .mode-badge { border-radius: 0px; }"));
    }

    #[test]
    fn css_override_handles_rounded_corners_and_no_palette() {
        let css = build_css_override(None, Some(10));
        assert!(!css.contains("@define-color"));
        assert!(css.contains(".panel { border-radius: 10px; }"));
        assert!(css.contains(".pill, .mode-badge { border-radius: 999px; }"));
    }
}
