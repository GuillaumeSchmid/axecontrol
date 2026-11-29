use egui::{Color32, FontData, FontDefinitions, FontFamily};

pub const ACCENT: Color32 = Color32::from_rgb(0x35, 0xc9, 0xd6);
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0xa6, 0x23);
pub const CORAL: Color32 = Color32::from_rgb(0xd6, 0x54, 0x3f);

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes, family) in [
        (
            "HankenGrotesk",
            &include_bytes!("../../assets/fonts/HankenGrotesk.ttf")[..],
            FontFamily::Proportional,
        ),
        (
            "JetBrainsMono",
            &include_bytes!("../../assets/fonts/JetBrainsMono.ttf")[..],
            FontFamily::Monospace,
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    let c = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
    v.panel_fill = c(0x0d0f12);
    v.window_fill = c(0x14171b);
    v.extreme_bg_color = c(0x090b0e);
    v.faint_bg_color = c(0x1a1e24);
    v.widgets.noninteractive.bg_fill = c(0x14171b);
    v.widgets.inactive.bg_fill = c(0x1a1e24);
    v.widgets.inactive.weak_bg_fill = c(0x1a1e24);
    v.widgets.hovered.bg_fill = c(0x242a32);
    v.widgets.hovered.weak_bg_fill = c(0x242a32);
    v.widgets.active.bg_fill = c(0x2c333d);
    v.widgets.active.weak_bg_fill = c(0x2c333d);
    v.selection.bg_fill = ACCENT.linear_multiply(0.35);
    v.selection.stroke.color = ACCENT;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = AMBER;
    v.error_fg_color = CORAL;
    ctx.set_visuals(v);
}
