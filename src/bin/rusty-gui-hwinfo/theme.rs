use eframe::egui::{self, Color32};
pub(super) const INK: Color32 = Color32::from_rgb(228, 237, 246);
pub(super) const MUTED: Color32 = Color32::from_rgb(168, 168, 168);
pub(super) const ACCENT: Color32 = Color32::from_rgb(95, 215, 215);
pub(super) const GROUP: Color32 = Color32::from_rgb(175, 175, 255);
pub(super) const WARN: Color32 = Color32::from_rgb(255, 215, 135);
pub(super) const RAIL: Color32 = Color32::from_rgb(14, 20, 28);
pub(super) const GRID: Color32 = Color32::from_rgb(56, 73, 92);
pub(super) const ROW: Color32 = Color32::from_rgb(24, 33, 44);
pub(super) const SELECT: Color32 = Color32::from_rgb(25, 56, 68);
pub(super) fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(9., 3.);
        s.spacing.button_padding = egui::vec2(8., 5.);
        s.spacing.interact_size.y = 25.;
        s.animation_time = 0.;
        s.text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(14.));
        s.text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.));
        s.text_styles
            .insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.));
        let v = &mut s.visuals;
        v.panel_fill = Color32::from_rgb(18, 24, 32);
        v.window_fill = ROW;
        v.extreme_bg_color = RAIL;
        v.faint_bg_color = ROW;
        v.selection.bg_fill = SELECT;
        v.selection.stroke = egui::Stroke::new(1., ACCENT);
        v.override_text_color = Some(INK);
        v.weak_text_color = Some(MUTED);
        v.warn_fg_color = WARN;
        v.widgets.noninteractive.bg_stroke.color = GRID;
        v.widgets.inactive.weak_bg_fill = GRID;
        v.widgets.hovered.weak_bg_fill = SELECT;
    });
}
