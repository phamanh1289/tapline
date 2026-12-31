//! Colors, type and spacing.
//!
//! The four bars of the app icon each mean one thing everywhere: teal is chosen or on, violet
//! changes data, amber wants a look, coral failed. What went well has no color, so the rest
//! can be seen. Surfaces are told apart by lightness: the frame, the sheet on it, controls.

use crate::settings::ThemeChoice;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, Vec2};
use std::sync::Arc;

pub struct Palette {
    /// Around the content: sidebar, toolbar and tabs.
    pub frame: Color32,
    pub ground: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    /// Separates areas.
    pub line: Color32,
    /// Outline of controls, stronger than a separator.
    pub edge: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warn: Color32,
    pub error: Color32,
    pub green: Color32,
    pub violet: Color32,
    /// The same meanings for bars, where fill shows better than the darker text colors:
    /// reads, writes, warnings, failures.
    pub bars: [Color32; 4],
    pub key: Color32,
    pub string: Color32,
    pub number: Color32,
    pub literal: Color32,
    pub mark: Color32,
    pub mark_current: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Ground of the app icon, the same in both themes. Not a surface of the window.
pub const NAVY: Color32 = rgb(0x182230);

pub static LIGHT: Palette = Palette {
    frame: rgb(0xE9EDF3),
    ground: rgb(0xFFFFFF),
    panel: rgb(0xF4F6F9),
    raised: rgb(0xFFFFFF),
    hover: rgb(0xDCE3EC),
    selected: rgb(0xC3E8ED),
    line: rgb(0xCFD7E2),
    edge: rgb(0xAAB6C5),
    ink: rgb(0x101825),
    muted: rgb(0x485669),
    accent: rgb(0x006878),
    on_accent: rgb(0xFFFFFF),
    warn: rgb(0x854B00),
    error: rgb(0xB3261E),
    green: rgb(0x12693A),
    violet: rgb(0x5B37B7),
    bars: [rgb(0x18A4B5), rgb(0x8A5FE8), rgb(0xEDA024), rgb(0xE8574D)],
    key: rgb(0x174E92),
    string: rgb(0x22662B),
    number: rgb(0x8F4100),
    literal: rgb(0x7030AC),
    mark: rgb(0xFFE79A),
    mark_current: rgb(0xFFC235),
};

pub static DARK: Palette = Palette {
    frame: rgb(0x0D131B),
    ground: rgb(0x18202B),
    panel: rgb(0x1F2936),
    raised: rgb(0x2A3646),
    hover: rgb(0x2B3747),
    selected: rgb(0x0D404B),
    line: rgb(0x334053),
    edge: rgb(0x46556A),
    ink: rgb(0xF2F6FB),
    muted: rgb(0xAEBACB),
    accent: rgb(0x45D3DF),
    on_accent: rgb(0x05191C),
    warn: rgb(0xFFC262),
    error: rgb(0xFF8F85),
    green: rgb(0x74DDA0),
    violet: rgb(0xC6ABFF),
    bars: [rgb(0x3BC3D0), rgb(0xB291FA), rgb(0xF5B44C), rgb(0xFA7A70)],
    key: rgb(0x9DCAFF),
    string: rgb(0xA9E0A9),
    number: rgb(0xFFC08A),
    literal: rgb(0xDAB8FF),
    mark: rgb(0x5E4C12),
    mark_current: rgb(0x7A5C00),
};

/// Tells devices apart. Mid tones that stand out on every surface of both themes.
pub const SOURCES: [Color32; 6] = [rgb(0x3D7FE8), rgb(0xD4508F), rgb(0x6F8F1F), rgb(0x9468E4), rgb(0xC47420), rgb(0x7C8798)];

/// Zero turns every transition off at once.
pub fn set_animations(ctx: &egui::Context, on: bool) {
    let time = if on { 0.16 } else { 0.0 };
    if ctx.global_style().animation_time != time {
        ctx.all_styles_mut(|s| {
            s.animation_time = time;
        });
    }
}

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}
pub const MONO: f32 = 12.5;

pub fn install(ctx: &egui::Context, theme: ThemeChoice) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("plex", &include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf")[..]),
        ("plex-semibold", &include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.ttf")[..]),
        ("jetbrains", &include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let families = &mut fonts.families;
    families.entry(FontFamily::Proportional).or_default().insert(0, "plex".into());
    families.entry(FontFamily::Monospace).or_default().insert(0, "jetbrains".into());
    let icons = families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mono = families.entry(FontFamily::Monospace).or_default();
    mono.extend(icons.iter().filter(|f| f.starts_with("phosphor")).cloned());
    let mut bold = icons;
    bold.insert(0, "plex-semibold".into());
    families.insert(FontFamily::Name("semibold".into()), bold);
    ctx.set_fonts(fonts);
    set_theme(ctx, theme);
    ctx.style_mut_of(Theme::Light, |s| style(s, &LIGHT));
    ctx.style_mut_of(Theme::Dark, |s| style(s, &DARK));
}

pub fn set_theme(ctx: &egui::Context, theme: ThemeChoice) {
    ctx.set_theme(match theme {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
    });
}

fn style(s: &mut egui::Style, p: &Palette) {
    s.text_styles = [
        (TextStyle::Heading, semibold(18.0)),
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, mono(MONO)),
    ]
    .into();
    let sp = &mut s.spacing;
    sp.item_spacing = Vec2::new(8.0, 6.0);
    sp.button_padding = Vec2::new(9.0, 4.0);
    sp.interact_size = Vec2::new(28.0, 26.0);
    sp.menu_margin = Margin::same(6);
    sp.window_margin = Margin::same(16);
    sp.combo_height = 320.0;
    sp.icon_width = 16.0;
    sp.scroll = egui::style::ScrollStyle::thin();
    // Lists follow the fingers and stop at the edge, like code editors do: no bounce, and no
    // gliding when the app itself moves a list.
    sp.scroll.kinetic.rubber_band = false;
    s.scroll_animation = egui::style::ScrollAnimation::none();
    s.interaction.tooltip_delay = 0.35;
    s.animation_time = 0.16;

    let v = &mut s.visuals;
    v.override_text_color = None;
    v.weak_text_color = Some(p.muted);
    v.hyperlink_color = p.accent;
    v.faint_bg_color = p.panel;
    v.extreme_bg_color = p.ground;
    v.text_edit_bg_color = Some(p.raised);
    v.code.bg_color = p.panel;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.error;
    v.panel_fill = p.panel;
    v.window_fill = if v.dark_mode { p.panel } else { p.ground };
    v.window_stroke = Stroke::new(1.0, p.edge);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    let shadow = Color32::from_black_alpha(if v.dark_mode { 140 } else { 46 });
    v.window_shadow = Shadow { offset: [0, 10], blur: 32, spread: 0, color: shadow };
    v.popup_shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: shadow };
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    let radius = CornerRadius::same(7);
    let w = &mut v.widgets;
    for (state, fill, stroke, text) in [
        (&mut w.noninteractive, p.panel, p.line, p.ink),
        (&mut w.inactive, p.raised, p.edge, p.ink),
        (&mut w.hovered, p.hover, p.muted, p.ink),
        (&mut w.active, p.selected, p.accent, p.ink),
        (&mut w.open, p.hover, p.muted, p.ink),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, RawInput, Rect, TouchPhase, pos2, vec2};

    /// Contrast as WCAG 2 defines it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let c = egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn everything_can_be_read() {
        for (theme, p) in [("light", &LIGHT), ("dark", &DARK)] {
            let surfaces = [("frame", p.frame), ("ground", p.ground), ("panel", p.panel), ("raised", p.raised), ("hover", p.hover), ("selected", p.selected)];
            let texts = [("ink", p.ink, 10.0), ("muted", p.muted, 5.0), ("accent", p.accent, 4.5), ("warn", p.warn, 4.5), ("error", p.error, 4.5), ("green", p.green, 4.5), ("violet", p.violet, 4.5)];
            for (on, s) in surfaces {
                for (name, t, least) in texts {
                    let c = contrast(t, s);
                    assert!(c >= least, "{theme}: {name} on {on} is {c:.1}, needs {least}");
                }
                for c in SOURCES {
                    // The selected row has a mark of its own.
                    assert!(on == "selected" || on == "hover" || contrast(c, s) >= 2.6, "{theme}: source {c:?} on {on} is {:.1}", contrast(c, s));
                }
            }
            for (name, t) in [("key", p.key), ("string", p.string), ("number", p.number), ("literal", p.literal)] {
                for s in [p.ground, p.panel, p.raised, p.mark, p.mark_current] {
                    assert!(contrast(t, s) >= 4.5 || (s == p.mark_current && contrast(t, s) >= 3.0), "{theme}: {name} on {s:?} is {:.1}", contrast(t, s));
                }
            }
            assert!(contrast(p.on_accent, p.accent) >= 4.5 && contrast(p.ground, p.error) >= 4.5);
            // Areas must be told apart without lines.
            assert!(contrast(p.frame, p.ground) >= 1.12, "{theme}: {:.2}", contrast(p.frame, p.ground));
        }
    }

    /// Flicks a list into its top edge the way a trackpad does, then lets the app jump to a row.
    #[test]
    fn lists_stop_at_the_edge_and_jump_at_once() {
        let ctx = egui::Context::default();
        install(&ctx, ThemeChoice::Dark);
        let mut offsets = vec![];
        for frame in 0..90 {
            let mut events = vec![Event::PointerMoved(pos2(100.0, 100.0))];
            let speed = 70.0 * 0.93f32.powi(frame);
            if speed > 1.0 {
                let phase = if frame == 0 { TouchPhase::Start } else { TouchPhase::Move };
                events.push(Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, speed), phase, source: MouseWheelSource::Momentum, modifiers: Modifiers::NONE });
            }
            let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 600.0))), time: Some(frame as f64 / 60.0), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut area = egui::ScrollArea::vertical().auto_shrink(false);
                if frame == 0 {
                    area = area.vertical_scroll_offset(300.0);
                }
                let state = area.show(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(100.0, 5000.0), egui::Sense::hover());
                    if frame == 80 {
                        ui.scroll_to_rect(Rect::from_min_size(rect.left_top() + vec2(0.0, 4000.0), vec2(10.0, 10.0)), Some(egui::Align::Min));
                    }
                });
                offsets.push(state.state.unclamped_offset().y);
            });
            out.textures_delta.clear();
        }
        assert!(offsets.iter().all(|o| *o >= 0.0), "never past the edge");
        assert!(offsets[1..80].windows(2).all(|w| w[1] <= w[0]), "never moves back");
        assert!(offsets[30..80].iter().all(|o| *o == 0.0), "at rest: {offsets:?}");
        assert!((offsets[82] - 4000.0).abs() < 20.0, "there within two frames: {}", offsets[82]);
    }
}
