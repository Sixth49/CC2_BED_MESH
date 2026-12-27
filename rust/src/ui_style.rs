use cc2_bed_mesh::i18n::Theme;
use eframe::egui::{self, Button, Color32, Frame, Margin, RichText, Stroke, Vec2};

pub const SPACE_S: f32 = 8.0;
pub const SPACE_M: f32 = 12.0;
pub const SPACE_L: f32 = 16.0;
pub const FONT_CAPTION: f32 = 12.0;
pub const FONT_BODY: f32 = 14.0;
pub const FONT_SECTION: f32 = 17.0;
pub const FONT_PAGE: f32 = 24.0;
pub const BUTTON_HEIGHT: f32 = 30.0;
pub const RADIUS: u8 = 6;
pub const INSET: i8 = 14;

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub selection: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub input: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Palette {
    const DARK: Self = Self {
        background: rgb(0x0b0d10),
        panel: rgb(0x12161b),
        raised: rgb(0x191e25),
        border: rgb(0x292f38),
        text: rgb(0xe6edf3),
        muted: rgb(0xa0abb8),
        accent: rgb(0x75a8fa),
        on_accent: rgb(0x081320),
        selection: rgb(0x20344f),
        success: rgb(0x63ca92),
        warning: rgb(0xe5b155),
        error: rgb(0xff8890),
        input: rgb(0x0e1116),
    };
    const LIGHT: Self = Self {
        background: rgb(0xf1f4f8),
        panel: rgb(0xffffff),
        raised: rgb(0xe9eef4),
        border: rgb(0xcfd8e3),
        text: rgb(0x182333),
        muted: rgb(0x4e5e70),
        accent: rgb(0x245db9),
        on_accent: Color32::WHITE,
        selection: rgb(0xdce9fd),
        success: rgb(0x166a42),
        warning: rgb(0x81510c),
        error: rgb(0xa62535),
        input: rgb(0xf7f9fc),
    };

    pub fn of(ui: &egui::Ui) -> Self {
        if ui.visuals().dark_mode {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }
}

pub fn configure_style(ctx: &egui::Context, theme: Theme) {
    let (mut visuals, palette) = match theme {
        Theme::Dark => (egui::Visuals::dark(), Palette::DARK),
        Theme::Light => (egui::Visuals::light(), Palette::LIGHT),
    };
    visuals.panel_fill = palette.background;
    visuals.window_fill = palette.panel;
    visuals.window_stroke = Stroke::new(1.0_f32, palette.border);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
    visuals.extreme_bg_color = palette.input;
    visuals.faint_bg_color = palette.raised;
    visuals.selection.bg_fill = palette.selection;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.text);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.error_fg_color = palette.error;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    for (widget, fill, border) in [
        (
            &mut visuals.widgets.inactive,
            palette.raised,
            palette.border,
        ),
        (
            &mut visuals.widgets.hovered,
            palette.selection,
            palette.accent,
        ),
        (
            &mut visuals.widgets.active,
            palette.selection,
            palette.accent,
        ),
        (&mut visuals.widgets.open, palette.raised, palette.border),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, border);
        widget.fg_stroke = Stroke::new(1.0_f32, palette.text);
        widget.corner_radius = RADIUS.into();
        widget.expansion = 0.0;
    }
    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(SPACE_S, SPACE_S);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = BUTTON_HEIGHT;
    style.spacing.window_margin = Margin::same(INSET);
    for (text_style, size, family) in [
        (
            egui::TextStyle::Small,
            FONT_CAPTION,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Body,
            FONT_BODY,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Button,
            FONT_BODY,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Heading,
            FONT_SECTION,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Monospace,
            FONT_CAPTION,
            egui::FontFamily::Monospace,
        ),
    ] {
        style
            .text_styles
            .insert(text_style, egui::FontId::new(size, family));
    }
    ctx.set_style(style);
}

pub fn primary_button(ui: &egui::Ui, text: &str) -> Button<'static> {
    let palette = Palette::of(ui);
    Button::new(
        RichText::new(text.to_owned())
            .strong()
            .color(palette.on_accent),
    )
    .fill(palette.accent)
    .corner_radius(RADIUS)
}

pub fn secondary_button(text: &str) -> Button<'static> {
    Button::new(text.to_owned()).corner_radius(RADIUS)
}

pub fn danger_button(ui: &egui::Ui, text: &str) -> Button<'static> {
    let palette = Palette::of(ui);
    Button::new(RichText::new(text.to_owned()).color(palette.error)).corner_radius(RADIUS)
}

pub fn panel(palette: Palette) -> Frame {
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(INSET))
}

pub fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    panel(Palette::of(ui)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

pub fn section_heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(FONT_SECTION).strong());
    ui.label(
        RichText::new(subtitle)
            .size(FONT_CAPTION)
            .color(Palette::of(ui).muted),
    );
    ui.add_space(SPACE_S);
}

pub fn metric(ui: &mut egui::Ui, title: &str, value: &str, emphasized: bool) {
    let palette = Palette::of(ui);
    ui.label(RichText::new(title).size(FONT_CAPTION).color(palette.muted));
    ui.label(
        RichText::new(value)
            .monospace()
            .size(21.0)
            .strong()
            .color(if emphasized {
                palette.accent
            } else {
                palette.text
            }),
    );
}

pub fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (space, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
    ui.painter().circle_filled(space.center(), 3.2, color);
}
