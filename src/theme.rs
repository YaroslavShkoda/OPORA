//! Визуальный язык OPORA: «ночная бумага».
//! Токены — здесь, чтобы список и график не пришлось потом перекрашивать.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Vec2,
};
use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

const GOLOS: &[u8] = include_bytes!("../assets/fonts/GolosText.ttf");
const LITERATA: &[u8] = include_bytes!("../assets/fonts/Literata.ttf");

const SERIF: &str = "serif";

/// Доступные темы. `Paper` — исходная «ночная бумага», `Vercel` — чёрно-белая
/// с синим акцентом.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Paper,
    Vercel,
}

impl Theme {
    pub const ALL: [Theme; 2] = [Theme::Paper, Theme::Vercel];

    pub fn title(self) -> &'static str {
        match self {
            Theme::Paper => "Ночная бумага",
            Theme::Vercel => "Vercel",
        }
    }

    fn index(self) -> u8 {
        match self {
            Theme::Paper => 0,
            Theme::Vercel => 1,
        }
    }
}

struct Palette {
    bg: Color32,
    surface: Color32,
    surface_hover: Color32,
    text: Color32,
    text_dim: Color32,
    accent: Color32,
    line: Color32,
    error: Color32,
}

static PAPER: Palette = Palette {
    bg: Color32::from_rgb(0x17, 0x16, 0x1A),
    surface: Color32::from_rgb(0x22, 0x20, 0x27),
    surface_hover: Color32::from_rgb(0x2C, 0x29, 0x33),
    text: Color32::from_rgb(0xED, 0xE7, 0xDD),
    text_dim: Color32::from_rgb(0x8E, 0x87, 0x7E),
    accent: Color32::from_rgb(0xC8, 0xA1, 0x5A),
    line: Color32::from_rgb(0x35, 0x31, 0x3A),
    error: Color32::from_rgb(0xD0, 0x6C, 0x5E),
};

static VERCEL: Palette = Palette {
    bg: Color32::from_rgb(0x00, 0x00, 0x00),
    surface: Color32::from_rgb(0x0A, 0x0A, 0x0A),
    surface_hover: Color32::from_rgb(0x17, 0x17, 0x17),
    text: Color32::from_rgb(0xED, 0xED, 0xED),
    text_dim: Color32::from_rgb(0x8F, 0x8F, 0x8F),
    accent: Color32::from_rgb(0x00, 0x70, 0xF3),
    line: Color32::from_rgb(0x2E, 0x2E, 0x2E),
    error: Color32::from_rgb(0xFF, 0x61, 0x66),
};

/// Тема по умолчанию — Vercel (1), «Ночная бумага» — 0.
static ACTIVE: AtomicU8 = AtomicU8::new(1);

fn palette() -> &'static Palette {
    match ACTIVE.load(Ordering::Relaxed) {
        1 => &VERCEL,
        _ => &PAPER,
    }
}

pub fn theme() -> Theme {
    if ACTIVE.load(Ordering::Relaxed) == 1 {
        Theme::Vercel
    } else {
        Theme::Paper
    }
}

pub fn set_theme(theme: Theme) {
    ACTIVE.store(theme.index(), Ordering::Relaxed);
}

pub fn bg() -> Color32 {
    palette().bg
}

pub fn surface() -> Color32 {
    palette().surface
}

pub fn surface_hover() -> Color32 {
    palette().surface_hover
}

pub fn text() -> Color32 {
    palette().text
}

pub fn text_dim() -> Color32 {
    palette().text_dim
}

pub fn accent() -> Color32 {
    palette().accent
}

pub fn line() -> Color32 {
    palette().line
}

pub fn error() -> Color32 {
    palette().error
}

/// Во сколько раз элементы рабочей колонки крупнее остального окна.
pub const CONTENT_SCALE: f32 = 1.2;

thread_local! {
    /// Текущий множитель колонки: 1.0 вне неё, CONTENT_SCALE внутри.
    static CONTENT_ZOOM: Cell<f32> = const { Cell::new(1.0) };
}

fn content_zoom() -> f32 {
    CONTENT_ZOOM.with(Cell::get)
}

/// Размер элемента рабочей колонки; вне колонки значение не меняется.
pub fn scaled(value: f32) -> f32 {
    value * content_zoom()
}

/// Пока выполняется `f`, шрифты и `scaled()` увеличены на CONTENT_SCALE.
pub fn with_content_scale<R>(f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CONTENT_ZOOM.with(|zoom| zoom.set(1.0));
        }
    }
    CONTENT_ZOOM.with(|zoom| zoom.set(CONTENT_SCALE));
    let _reset = Reset;
    f()
}

/// Увеличивает отступы и текстовые стили внутри рабочей колонки.
pub fn scale_content_style(style: &mut egui::Style, zoom: f32) {
    let spacing = &mut style.spacing;
    spacing.item_spacing *= zoom;
    spacing.button_padding *= zoom;
    spacing.interact_size *= zoom;
    spacing.window_margin *= zoom;
    spacing.menu_margin *= zoom;
    spacing.indent *= zoom;
    spacing.combo_width *= zoom;
    spacing.icon_width *= zoom;
    spacing.icon_width_inner *= zoom;
    spacing.icon_spacing *= zoom;
    for font in style.text_styles.values_mut() {
        font.size *= zoom;
    }
}

pub fn body(size: f32) -> FontId {
    FontId::new(size * content_zoom(), FontFamily::Proportional)
}

pub fn serif(size: f32) -> FontId {
    FontId::new(size * content_zoom(), FontFamily::Name(SERIF.into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("golos".to_owned(), FontData::from_static(GOLOS).into());
    fonts.font_data.insert(
        "literata".to_owned(),
        FontData::from_static(LITERATA).into(),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "golos".to_owned());
    fonts
        .families
        .entry(FontFamily::Name(SERIF.into()))
        .or_default()
        .insert(0, "literata".to_owned());

    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    apply(ctx);
}

/// Перекрашивает уже открытые виджеты под выбранную тему.
pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(apply_style);
}

fn apply_style(style: &mut egui::Style) {
    style.text_styles = [
        (TextStyle::Heading, serif(30.0)),
        (TextStyle::Body, body(15.0)),
        (TextStyle::Button, body(15.0)),
        (TextStyle::Small, body(12.5)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();

    let visuals = &mut style.visuals;
    visuals.dark_mode = true;
    visuals.override_text_color = Some(text());
    visuals.panel_fill = bg();
    visuals.window_fill = bg();
    visuals.extreme_bg_color = surface();
    visuals.faint_bg_color = surface();
    visuals.selection.bg_fill = accent().gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, text());
    // Курсор ввода — бумажный, вместо синего по умолчанию.
    visuals.text_cursor.stroke = Stroke::new(1.5, text());

    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(4);
    }

    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, line());
    visuals.widgets.inactive.weak_bg_fill = surface();
    visuals.widgets.inactive.bg_fill = surface();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, text_dim());
    visuals.widgets.hovered.weak_bg_fill = surface_hover();
    visuals.widgets.hovered.bg_fill = surface_hover();
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, accent());
    visuals.widgets.active.weak_bg_fill = surface_hover();
    visuals.widgets.active.bg_fill = surface_hover();

    style.spacing.item_spacing = Vec2::new(12.0, 12.0);
    style.spacing.button_padding = Vec2::new(16.0, 8.0);
    style.spacing.interact_size.y = 30.0;
}
