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
    v.selection.bg_fill = ACCENT.linear_multiply(0.35);
    v.selection.stroke.color = ACCENT;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = AMBER;
    v.error_fg_color = CORAL;
    ctx.set_visuals(v);
}
