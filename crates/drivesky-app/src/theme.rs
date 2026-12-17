//! DriveSky modern dark/light visual palette, native Bengali font loader, and custom telemetry widgets.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use drivesky_core::SixClocks;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, Visuals,
};

/// Ordered candidate system paths for native Bengali (`বাংলা`) TrueType/OpenType fonts.
pub const BENGALI_FONT_CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\Nirmala.ttf",
    r"C:\Windows\Fonts\NirmalaS.ttf",
    r"C:\Windows\Fonts\vrinda.ttf",
    "/System/Library/Fonts/KohinoorBangla.ttc",
    "/System/Library/Fonts/Supplemental/Bangla MN.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansBengali-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansBengali-Regular.ttf",
];

/// Returns the first existing system Bengali font path, if present.
pub fn find_bengali_font_path() -> Option<PathBuf> {
    for candidate in BENGALI_FONT_CANDIDATES {
        let path = Path::new(candidate);
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    None
}

/// Loads a native Bengali font (`Nirmala.ttf` on Windows, `KohinoorBangla.ttc` on macOS, etc.)
/// into `egui::FontDefinitions` so Bengali (`বাংলা`) and English render cleanly with zero tofu boxes.
pub fn install_fonts(ctx: &egui::Context) -> bool {
    let mut fonts = FontDefinitions::default();
    let Some(path) = find_bengali_font_path() else {
        ctx.set_fonts(fonts);
        return false;
    };

    let Ok(bytes) = std::fs::read(&path) else {
        ctx.set_fonts(fonts);
        return false;
    };

    let font_key = "drivesky_bengali".to_owned();
    fonts
        .font_data
        .insert(font_key.clone(), Arc::new(FontData::from_owned(bytes)));

    // Keep default Latin font first for crisp English metrics, and insert Bengali right after
    // so every Bengali glyph (U+0980..=U+09FF) renders natively with zero missing-glyph boxes.
    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        let pos = usize::min(1, prop.len());
        prop.insert(pos, font_key.clone());
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push(font_key);
    }

    ctx.set_fonts(fonts);
    true
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar_bg: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub emerald: Color32,
    pub emerald_soft: Color32,
    pub amber: Color32,
    pub amber_soft: Color32,
    pub crimson: Color32,
    pub crimson_soft: Color32,
    pub violet: Color32,
}

impl Palette {
    pub fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                bg: Color32::from_rgb(15, 23, 42),           // #0F172A deep slate
                sidebar_bg: Color32::from_rgb(11, 18, 34),   // #0B1222
                surface: Color32::from_rgb(30, 41, 59),      // #1E293B
                surface_alt: Color32::from_rgb(24, 34, 52),  // #182234
                border: Color32::from_rgb(51, 65, 85),       // #334155
                text: Color32::from_rgb(248, 250, 252),      // #F8FAFC
                muted: Color32::from_rgb(148, 163, 184),     // #94A3B8
                accent: Color32::from_rgb(56, 189, 248),     // #38BDF8 sky-blue
                accent_soft: Color32::from_rgba_unmultiplied(56, 189, 248, 36),
                emerald: Color32::from_rgb(16, 185, 129),    // #10B981 privacy
                emerald_soft: Color32::from_rgba_unmultiplied(16, 185, 129, 36),
                amber: Color32::from_rgb(245, 158, 11),      // #F59E0B confirm
                amber_soft: Color32::from_rgba_unmultiplied(245, 158, 11, 38),
                crimson: Color32::from_rgb(239, 68, 68),     // #EF4444 stop
                crimson_soft: Color32::from_rgba_unmultiplied(239, 68, 68, 42),
                violet: Color32::from_rgb(167, 139, 250),    // #A78BFA brain
            }
        } else {
            Self {
                dark: false,
                bg: Color32::from_rgb(241, 245, 249),        // #F1F5F9
                sidebar_bg: Color32::from_rgb(226, 232, 240), // #E2E8F0
                surface: Color32::from_rgb(255, 255, 255),   // #FFFFFF
                surface_alt: Color32::from_rgb(248, 250, 252),
                border: Color32::from_rgb(203, 213, 225),    // #CBD5E1
                text: Color32::from_rgb(15, 23, 42),         // #0F172A
                muted: Color32::from_rgb(71, 85, 105),       // #475569
                accent: Color32::from_rgb(2, 132, 199),      // #0284C7
                accent_soft: Color32::from_rgba_unmultiplied(2, 132, 199, 28),
                emerald: Color32::from_rgb(5, 150, 105),     // #059669
                emerald_soft: Color32::from_rgba_unmultiplied(5, 150, 105, 28),
                amber: Color32::from_rgb(217, 119, 6),       // #D97706
                amber_soft: Color32::from_rgba_unmultiplied(217, 119, 6, 30),
                crimson: Color32::from_rgb(220, 38, 38),     // #DC2626
                crimson_soft: Color32::from_rgba_unmultiplied(220, 38, 38, 30),
                violet: Color32::from_rgb(124, 58, 237),     // #7C3AED
            }
        }
    }
}

/// Applies DriveSky's modern dark or light theme to `egui::Context`.
pub fn apply_theme(ctx: &egui::Context, dark: bool) -> Palette {
    let p = Palette::for_theme(dark);
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.extreme_bg_color = p.surface_alt;
    visuals.faint_bg_color = p.surface_alt;
    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.2_f32, p.accent);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);

    visuals.widgets.noninteractive.bg_fill = p.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = p.surface_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = p.accent_soft;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.2_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.window_margin = Margin::same(12);
    ctx.set_style(style);

    p
}

/// Reusable elevated card frame.
pub fn card_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

/// Reusable tinted alert/callout frame.
pub fn callout_frame(fill: Color32, border: Color32) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.2_f32, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

/// Compact rounded status pill badge.
pub fn status_pill(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.linear_multiply(0.75)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).strong().size(12.0));
        });
}

/// Interactive selectable mode / filter chip.
pub fn mode_chip(ui: &mut Ui, label: &str, selected: bool, color: Color32, p: &Palette) -> Response {
    let fill = if selected { color } else { p.surface_alt };
    let text_color = if selected {
        if p.dark { Color32::from_rgb(15, 23, 42) } else { Color32::WHITE }
    } else {
        p.text
    };
    let stroke = if selected {
        Stroke::new(1.2_f32, color)
    } else {
        Stroke::new(1.0_f32, p.border)
    };
    let btn = egui::Button::new(RichText::new(label).color(text_color).strong().size(12.5))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(8));
    ui.add(btn)
}

/// Renders the Six-Clock stacked horizontal latency bar (`See | Send | Think | Act | App | Check | Waited`)
/// with proportional color segments and legend.
pub fn six_clocks_bar(ui: &mut Ui, clocks: &SixClocks, p: &Palette) {
    let segments: [(&str, u64, Color32); 7] = [
        ("See", clocks.see_ms, Color32::from_rgb(56, 189, 248)),
        ("Send", clocks.send_ms, Color32::from_rgb(129, 140, 248)),
        ("Think", clocks.think_ms, Color32::from_rgb(167, 139, 250)),
        ("Act", clocks.act_ms, Color32::from_rgb(16, 185, 129)),
        ("App", clocks.app_ms, Color32::from_rgb(20, 184, 166)),
        ("Check", clocks.check_ms, Color32::from_rgb(251, 191, 36)),
        ("Waited", clocks.waited_confirm_ms, Color32::from_rgb(249, 115, 22)),
    ];

    let total: u64 = segments.iter().map(|(_, ms, _)| *ms).sum();
    let desired = Vec2::new(ui.available_width().max(120.0), 16.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());

    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(6),
        p.surface_alt,
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );

    if total > 0 {
        let mut cursor_x = rect.left();
        for (_, ms, color) in &segments {
            if *ms == 0 {
                continue;
            }
            let frac = (*ms as f32) / (total as f32);
            let w = (rect.width() * frac).max(3.0);
            let seg_rect = Rect::from_min_max(
                Pos2::new(cursor_x, rect.top() + 1.0),
                Pos2::new((cursor_x + w).min(rect.right()), rect.bottom() - 1.0),
            );
            painter.rect_filled(seg_rect, CornerRadius::same(3), *color);
            cursor_x += w;
        }
    }

    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(format!("Active total: {} ms", clocks.active_total_ms())).strong());
        for (name, ms, color) in &segments {
            ui.horizontal(|ui| {
                ui.colored_label(*color, "■");
                ui.label(format!("{name}: {ms} ms"));
            });
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for (name, ms, color) in &segments {
            if *ms > 0 || *name == "See" || *name == "Think" || *name == "Act" {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.colored_label(*color, "●");
                    ui.label(RichText::new(format!("{name} {ms}ms")).size(11.0).color(p.muted));
                });
            }
        }
    });
}

/// Hardware-truthful RMS dBFS microphone level meter (-60 dBFS .. 0 dBFS).
pub fn rms_meter(ui: &mut Ui, rms_dbfs: f32, active: bool, p: &Palette) {
    let desired = Vec2::new(72.0, 10.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(4),
        p.surface_alt,
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );
    if !active {
        return;
    }
    let norm = ((rms_dbfs + 60.0) / 60.0).clamp(0.0, 1.0);
    let fill_w = rect.width() * norm;
    let color = if rms_dbfs > -6.0 {
        p.crimson
    } else if rms_dbfs > -22.0 {
        p.amber
    } else {
        p.emerald
    };
    if fill_w > 1.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(fill_rect, CornerRadius::same(4), color);
    }
}

/// Lightweight 60-sample mini sparkline chart for RAM/CPU history.
pub fn sparkline(ui: &mut Ui, samples: &VecDeque<f32>, color: Color32, unit: &str, p: &Palette) {
    let desired = Vec2::new(ui.available_width().max(120.0), 46.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter();

    painter.rect(
        rect,
        CornerRadius::same(6),
        p.surface_alt,
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );

    if samples.len() < 2 {
        return;
    }

    let max_val = samples
        .iter()
        .copied()
        .fold(1.0f32, f32::max)
        .max(1.0);
    let pad = 4.0;
    let inner = rect.shrink(pad);
    let count = samples.len();

    let mut points = Vec::with_capacity(count);
    for (idx, &val) in samples.iter().enumerate() {
        let x = inner.left() + inner.width() * (idx as f32) / ((count - 1) as f32);
        let y_frac = (val / max_val).clamp(0.0, 1.0);
        let y = inner.bottom() - inner.height() * y_frac;
        points.push(Pos2::new(x, y));
    }

    for pair in points.windows(2) {
        painter.line_segment([pair[0], pair[1]], Stroke::new(1.8_f32, color));
    }
    if let Some(&last) = points.last() {
        painter.circle_filled(last, 3.0, color);
    }

    let latest = samples.back().copied().unwrap_or(0.0);
    resp.on_hover_text(format!("Latest: {latest:.1} {unit} | Peak: {max_val:.1} {unit}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_loader_installs_without_panicking_and_finds_windows_nirmala() {
        let ctx = egui::Context::default();
        let loaded = install_fonts(&ctx);
        #[cfg(windows)]
        {
            assert!(
                find_bengali_font_path().is_some(),
                "Expected Windows system Bengali font (Nirmala.ttf) to be discoverable"
            );
            assert!(loaded, "Expected Bengali font to load into egui FontDefinitions on Windows");
        }
        #[cfg(not(windows))]
        {
            let _ = loaded;
        }
    }
}
