use super::*;
use crate::settings::{Registry, Section};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
        h_flex,
        setting::{SettingField, SettingItem},
        v_flex,
    },
    prelude::*,
};
use std::rc::Rc;

/// A closed set of named values. Settings shows them in this order, under
/// these names; the first argument is the default.
macro_rules! choices {
    ($name:ident = $default:ident { $($variant:ident => $label:literal),* $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),* }
        impl Default for $name {
            fn default() -> Self {
                Self::$default
            }
        }
        impl $name {
            const OPTIONS: &'static [(Self, &'static str)] = &[$((Self::$variant, $label)),*];
        }
    };
}
choices!(Appearance = Dark { Dark => "Graphite", Light => "Porcelain", System => "Follow Windows" });
choices!(Backdrop = Solid { Solid => "Solid", Mica => "Mica", MicaAlt => "Mica Alt", Acrylic => "Acrylic", Transparent => "Transparent" });
choices!(Tone = Neutral { Neutral => "Neutral", Slate => "Slate", Warm => "Warm gray", Custom => "Custom" });
choices!(Accent = Steel { Steel => "Steel blue", Sage => "Sage", Amber => "Amber", Rose => "Rose", Custom => "Custom" });
choices!(Emphasis = Standard { Quiet => "Subdued", Standard => "Standard", Strong => "Vivid" });
choices!(Contrast = Standard { Soft => "Soft", Standard => "Standard", High => "High" });
choices!(Opacity = Balanced { Airy => "Airy", Balanced => "Balanced", Dense => "Dense" });
choices!(InterfaceFont = System { System => "Segoe UI", Humanist => "Calibri", Sans => "Arial" });
choices!(Figures = Tabular { Tabular => "Aligned", Proportional => "Proportional" });
choices!(TypeSize = Standard { Small => "Small", Standard => "Standard", Large => "Large" });
choices!(Corners = Standard { Square => "Square", Standard => "Standard", Round => "Round" });
/// Motion follows Windows unless reduced here; Settings shows it as a switch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    System,
    Reduced,
}
choices!(Cursor = Neutral { Neutral => "Neutral", Gold => "Gold", Cyan => "Cyan" });

impl Contrast {
    /// Secondary text, selection and separators move together.
    fn emphasis(self) -> Emphasis {
        match self {
            Self::Soft => Emphasis::Quiet,
            Self::Standard => Emphasis::Standard,
            Self::High => Emphasis::Strong,
        }
    }
}

impl InterfaceFont {
    pub(super) fn family(self) -> &'static str {
        match self {
            Self::System => interface_font(),
            Self::Humanist => "Calibri",
            Self::Sans => "Arial",
        }
    }
}
impl TypeSize {
    pub(super) fn factor(self) -> f32 {
        match self {
            Self::Standard => 1.,
            Self::Small => 0.92,
            Self::Large => 1.14,
        }
    }
}
impl Corners {
    pub(super) fn radius(self) -> f32 {
        match self {
            Self::Standard => 6.,
            Self::Square => 0.,
            Self::Round => 10.,
        }
    }
}
impl Opacity {
    fn alpha(self) -> f32 {
        match self {
            Self::Airy => 0.56,
            Self::Balanced => 0.76,
            Self::Dense => 0.92,
        }
    }
}
impl Emphasis {
    fn factor(self) -> f32 {
        match self {
            Self::Quiet => 0.65,
            Self::Standard => 1.,
            Self::Strong => 1.45,
        }
    }
}

/// A portable sRGB swatch with independently editable tint strength.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Swatch([u8; 4]);

impl Swatch {
    fn color(self) -> Hsla {
        let [r, g, b, a] = self.0;
        hexa(u32::from_be_bytes([0, r, g, b]), f32::from(a) / 255.)
    }

    fn from_color(color: Hsla) -> Self {
        let [r, g, b] = super::display_code(color);
        Self([r, g, b, (color.a * 255.).round() as u8])
    }
}

/// The picker starts at the designed accent or a restrained slate tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CustomColors {
    accent: Swatch,
    tint: Swatch,
}
impl Default for CustomColors {
    fn default() -> Self {
        Self {
            accent: Swatch([145, 175, 203, 255]),
            tint: Swatch([87, 125, 162, 36]),
        }
    }
}

fn contrast(a: Hsla, b: Hsla) -> f32 {
    fn luminance(color: Hsla) -> f32 {
        let c = color.to_rgb();
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Retain the requested hue while bringing interactive text above its contrast floor.
fn readable(mut foreground: Hsla, background: Hsla) -> Hsla {
    let white = hex(0xffffff);
    let black = hex(0x000000);
    let target = if contrast(white, background) > contrast(black, background) {
        white
    } else {
        black
    };
    for _ in 0..24 {
        if contrast(foreground, background) >= 4.5 {
            break;
        }
        foreground = foreground.blend(target.opacity(0.15));
    }
    foreground
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearancePrefs {
    pub density: Density,
    pub theme: Appearance,
    backdrop: Backdrop,
    tone: Tone,
    accent: Accent,
    colors: CustomColors,
    contrast: Contrast,
    opacity: Opacity,
    pub(super) font: InterfaceFont,
    pub(super) type_size: TypeSize,
    figures: Figures,
    pub(super) corners: Corners,
    motion: Motion,
    waveform: Emphasis,
    playhead: Cursor,
}

#[derive(Clone, Copy)]
struct Resolved {
    requested: AppearancePrefs,
    backdrop: Backdrop,
    applied: Option<Backdrop>,
    /// Settings shows the finer appearance choices.
    more: bool,
}
impl Global for Resolved {}
pub fn requested(cx: &App) -> AppearancePrefs {
    cx.try_global::<Resolved>()
        .map_or_else(Default::default, |state| state.requested)
}

fn supported(request: Backdrop) -> Backdrop {
    #[cfg(windows)]
    if request != Backdrop::Solid {
        use windows::UI::ViewManagement::{AccessibilitySettings, UISettings};
        let composition_disabled = std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION")
            .is_ok_and(|value| matches!(value.as_str(), "true" | "1"));
        if composition_disabled
            || !UISettings::new()
                .and_then(|s| s.AdvancedEffectsEnabled())
                .unwrap_or(false)
            || AccessibilitySettings::new()
                .and_then(|s| s.HighContrast())
                .unwrap_or(true)
        {
            return Backdrop::Solid;
        }
        if matches!(request, Backdrop::Mica | Backdrop::MicaAlt) {
            static MODERN: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                // SAFETY: RtlGetVersion writes to the initialized version structure.
                unsafe {
                    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
                    let mut version = OSVERSIONINFOW {
                        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
                        ..Default::default()
                    };
                    windows::Wdk::System::SystemServices::RtlGetVersion(&mut version).is_ok()
                        && version.dwBuildNumber >= 22621
                }
            });
            if !*MODERN {
                return Backdrop::Solid;
            }
        }
        return request;
    }
    Backdrop::Solid
}

impl AppearancePrefs {
    pub(super) fn with_theme(theme: Appearance) -> Self {
        Self {
            theme,
            ..Self::default()
        }
    }
    fn materials(self, light: bool, backdrop: Backdrop) -> Materials {
        let mut m = Materials::dark();
        if light {
            m.chrome = hex(0xe4e4e6);
            m.canvas = hex(0xf5f4f1);
            m.transport = hex(0xecebe8);
            m.raised = hex(0xfdfcf9);
            m.overlay = hex(0xffffff);
            m.line = hex(0xd0cfcc);
            m.control_line = hex(0xabaeb3);
            m.text = hex(0x202126);
            m.text_muted = hex(0x50535a);
            m.text_faint = hex(0x555861);
            m.on_accent = hex(0xffffff);
            m.hover = hexa(0x242630, 0.055);
            m.control = hexa(0x242630, 0.075);
            m.control_hover = hexa(0x242630, 0.12);
            m.danger = hex(0xa93332);
            m.warning = hex(0x825c11);
        }
        let tint = match self.tone {
            Tone::Neutral => None,
            Tone::Slate => Some(hexa(0x577da2, if light { 0.09 } else { 0.14 })),
            Tone::Warm => Some(hexa(0x977751, if light { 0.09 } else { 0.14 })),
            Tone::Custom => Some(self.colors.tint.color()),
        };
        if let Some(tint) = tint {
            for surface in [
                &mut m.chrome,
                &mut m.canvas,
                &mut m.transport,
                &mut m.raised,
                &mut m.overlay,
            ] {
                // Keep the palette's light or dark polarity even at full tint.
                *surface =
                    surface.blend(tint.opacity(if self.tone == Tone::Custom { 0.40 } else { 1. }));
            }
        }
        m.accent = match (self.accent, light) {
            (Accent::Custom, _) => m.canvas.blend(self.colors.accent.color()),
            (Accent::Steel, false) => hex(0x91afcb),
            (Accent::Steel, true) => hex(0x315e86),
            (Accent::Sage, false) => hex(0x9cc4a5),
            (Accent::Sage, true) => hex(0x386444),
            (Accent::Amber, false) => hex(0xe0b476),
            (Accent::Amber, true) => hex(0x81591e),
            (Accent::Rose, false) => hex(0xd8a4b7),
            (Accent::Rose, true) => hex(0x874760),
        };
        let contrast = self.contrast.emphasis();
        m.text_muted = match contrast {
            Emphasis::Quiet => m.text_muted.blend(m.canvas.opacity(0.12)),
            Emphasis::Strong => m.text_muted.blend(m.text.opacity(0.35)),
            Emphasis::Standard => m.text_muted,
        };
        if self.tone == Tone::Custom || contrast != Emphasis::Standard {
            m.text = readable(m.text, m.canvas);
            m.text_muted = readable(m.text_muted, m.canvas);
            m.text_faint = readable(m.text_faint, m.canvas);
        }
        if self.tone == Tone::Custom || self.accent == Accent::Custom {
            m.accent = readable(m.accent, m.canvas);
        }
        m.on_accent = readable(m.on_accent, m.accent);
        m.selected = m.accent.opacity(0.15 * contrast.factor());
        m.line = match contrast {
            Emphasis::Quiet => m.canvas.blend(m.line.opacity(0.65)),
            Emphasis::Strong => m.line.blend(m.text.opacity(0.18)),
            Emphasis::Standard => m.line,
        };
        m.light = light;
        m.waveform_intensity = f64::from(self.waveform.factor());
        m.wave.cursor = hex(match (self.playhead, light) {
            (Cursor::Neutral, false) => 0xf1f1f3,
            (Cursor::Neutral, true) => 0x24242b,
            (Cursor::Gold, false) => 0xffda88,
            (Cursor::Gold, true) => 0x7d4d00,
            (Cursor::Cyan, false) => 0x8be4ed,
            (Cursor::Cyan, true) => 0x00646c,
        });
        if backdrop != Backdrop::Solid {
            // One opacity, in the window's own proportions: the frame lets
            // the material show most, the player keeps its clock legible.
            let alpha = self.opacity.alpha();
            m.canvas.a = alpha;
            m.chrome.a = (alpha - 0.08).max(0.4);
            m.transport.a = (alpha + 0.04).min(0.96);
        }
        m
    }
}

pub fn apply_requested(prefs: AppearancePrefs, cx: &mut App) {
    let light = match prefs.theme {
        Appearance::Light => true,
        Appearance::Dark => false,
        Appearance::System => matches!(
            cx.window_appearance(),
            WindowAppearance::Light | WindowAppearance::VibrantLight
        ),
    };
    let backdrop = supported(prefs.backdrop);
    let (applied, more) = cx
        .try_global::<Resolved>()
        .map_or((None, false), |s| (s.applied, s.more));
    cx.set_global(Resolved {
        requested: prefs,
        backdrop,
        applied,
        more,
    });
    set_density(prefs.density, cx);
    super::PROPORTIONAL_FIGURES.set(prefs.figures == Figures::Proportional);
    super::size::set_proportions(prefs.type_size.factor(), prefs.corners.radius());
    #[cfg(windows)]
    cx.set_reduce_motion(prefs.motion == Motion::Reduced || crate::system::reduce_motion());
    install_materials(prefs.materials(light, backdrop), prefs, light, cx);
    cx.refresh_windows();
}

pub fn sync_window(window: &mut Window, cx: &mut App) {
    let state = cx.global_mut::<Resolved>();
    if state.applied == Some(state.backdrop) {
        return;
    }
    window.set_background_appearance(match state.backdrop {
        Backdrop::Solid => WindowBackgroundAppearance::Opaque,
        Backdrop::Transparent => WindowBackgroundAppearance::Transparent,
        Backdrop::Acrylic => WindowBackgroundAppearance::Blurred,
        Backdrop::Mica => WindowBackgroundAppearance::MicaBackdrop,
        Backdrop::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
    });
    state.applied = Some(state.backdrop);
}

/// Records a changed preference.
type Saved = Rc<dyn Fn(&mut App)>;

/// Applies `change` to the requested appearance and records it.
fn update(saved: &Saved, cx: &mut App, change: impl FnOnce(&mut AppearancePrefs)) {
    let mut prefs = requested(cx);
    change(&mut prefs);
    if prefs != requested(cx) {
        apply_requested(prefs, cx);
        saved(cx);
    }
}

/// The Appearance page. The theme leads as pictures of the workspace; the
/// accent, surface, material, size and waveform follow as one-click
/// choices. Finer choices wait behind More Options, and search still
/// finds them.
pub fn preferences(registry: &mut Registry, cx: &App, saved: impl Fn(&mut App) + 'static) {
    let saved: Saved = Rc::new(saved);
    let prefs = requested(cx);
    let resolved = cx.global::<Resolved>();
    let effective = resolved.backdrop != Backdrop::Solid;
    let more = resolved.more;
    let mut add = |group, item| {
        registry.add(Section::Appearance, group, item);
    };

    add("Theme", theme_cards(saved.clone()));
    add(
        "Theme",
        swatches(
            "Accent",
            "accent",
            saved.clone(),
            Accent::OPTIONS
                .iter()
                .filter(|(a, _)| *a != Accent::Custom)
                .map(|&(accent, label)| Choice::Designed {
                    label,
                    color: Box::new(move |p: &AppearancePrefs, light| {
                        AppearancePrefs { accent, ..*p }
                            .materials(light, Backdrop::Solid)
                            .accent
                    }),
                    selected: Box::new(move |p: &AppearancePrefs| p.accent == accent),
                    choose: Box::new(move |p: &mut AppearancePrefs| p.accent = accent),
                })
                .chain([Choice::Custom {
                    label: "Custom accent",
                    selected: |p| p.accent == Accent::Custom,
                    slot: |p| &mut p.colors.accent,
                    choose: |p| p.accent = Accent::Custom,
                }])
                .collect(),
            |p| p.accent = AppearancePrefs::default().accent,
            |p| p.accent != AppearancePrefs::default().accent,
        )
        .keywords(["color", "highlight", "selection", "custom"]),
    );
    add(
        "Theme",
        swatches(
            "Surface",
            "surface",
            saved.clone(),
            Tone::OPTIONS
                .iter()
                .filter(|(t, _)| *t != Tone::Custom)
                .map(|&(tone, label)| Choice::Designed {
                    label,
                    color: Box::new(move |p: &AppearancePrefs, light| {
                        let canvas = AppearancePrefs { tone, ..*p }
                            .materials(light, Backdrop::Solid)
                            .canvas;
                        // The swatch shows the tint's direction more strongly
                        // than the surface takes it, so the choices differ.
                        match tone {
                            Tone::Slate => canvas.blend(hexa(0x577da2, 0.5)),
                            Tone::Warm => canvas.blend(hexa(0x977751, 0.5)),
                            _ => canvas.blend(hexa(0x8a8a90, 0.4)),
                        }
                    }),
                    selected: Box::new(move |p: &AppearancePrefs| p.tone == tone),
                    choose: Box::new(move |p: &mut AppearancePrefs| p.tone = tone),
                })
                .chain([Choice::Custom {
                    label: "Custom surface tint",
                    selected: |p| p.tone == Tone::Custom,
                    slot: |p| &mut p.colors.tint,
                    choose: |p| p.tone = Tone::Custom,
                }])
                .collect(),
            |p| p.tone = AppearancePrefs::default().tone,
            |p| p.tone != AppearancePrefs::default().tone,
        )
        .keywords(["tone", "tint", "neutral", "slate", "warm", "background"]),
    );

    let material = segmented(
        "Material",
        "material",
        Backdrop::OPTIONS,
        |p| p.backdrop,
        |p, v| p.backdrop = v,
        saved.clone(),
    )
    .keywords([
        "backdrop",
        "mica",
        "acrylic",
        "transparent",
        "blur",
        "window",
    ]);
    add(
        "Window",
        if !effective && prefs.backdrop != Backdrop::Solid {
            material.description(
                "Solid for now: Windows transparency effects or a contrast theme are on.",
            )
        } else {
            material
        },
    );
    if effective {
        add(
            "Window",
            segmented(
                "Opacity",
                "opacity",
                Opacity::OPTIONS,
                |p| p.opacity,
                |p, v| p.opacity = v,
                saved.clone(),
            )
            .keywords(["transparency", "tint", "see-through"]),
        );
    }

    add(
        "Text and spacing",
        segmented(
            "Text size",
            "text-size",
            TypeSize::OPTIONS,
            |p| p.type_size,
            |p, v| p.type_size = v,
            saved.clone(),
        )
        .keywords(["font size", "scale", "zoom", "larger", "smaller"]),
    );
    add(
        "Text and spacing",
        segmented(
            "Density",
            "density",
            Density::OPTIONS,
            |p| p.density,
            |p, v| p.density = v,
            saved.clone(),
        )
        .keywords(["spacing", "row height", "compact", "comfortable"]),
    );

    add(
        "Waveform",
        segmented(
            "Color",
            "waveform-color",
            Emphasis::OPTIONS,
            |p| p.waveform,
            |p, v| p.waveform = v,
            saved.clone(),
        )
        .keywords(["waveform", "saturation", "intensity", "bands"]),
    );
    add(
        "Waveform",
        swatches(
            "Playhead",
            "playhead",
            saved.clone(),
            Cursor::OPTIONS
                .iter()
                .map(|&(cursor, label)| Choice::Designed {
                    label,
                    color: Box::new(move |p: &AppearancePrefs, light| {
                        AppearancePrefs {
                            playhead: cursor,
                            ..*p
                        }
                        .materials(light, Backdrop::Solid)
                        .wave
                        .cursor
                    }),
                    selected: Box::new(move |p: &AppearancePrefs| p.playhead == cursor),
                    choose: Box::new(move |p: &mut AppearancePrefs| p.playhead = cursor),
                })
                .collect(),
            |p| p.playhead = AppearancePrefs::default().playhead,
            |p| p.playhead != AppearancePrefs::default().playhead,
        )
        .keywords(["waveform", "cursor", "position", "playback"]),
    );

    add(FINER, disclosure(more));
    if !more {
        return;
    }
    add(
        FINER,
        segmented(
            "Contrast",
            "contrast",
            Contrast::OPTIONS,
            |p| p.contrast,
            |p, v| p.contrast = v,
            saved.clone(),
        )
        .keywords(["secondary text", "selection", "separators", "lines"]),
    );
    add(
        FINER,
        fonts(saved.clone()).keywords(["font", "typeface", "segoe", "calibri", "arial"]),
    );
    add(
        FINER,
        segmented(
            "Numerals",
            "numerals",
            Figures::OPTIONS,
            |p| p.figures,
            |p, v| p.figures = v,
            saved.clone(),
        )
        .keywords(["digits", "figures", "tabular", "numbers"]),
    );
    add(
        FINER,
        segmented(
            "Corners",
            "corners",
            Corners::OPTIONS,
            |p| p.corners,
            |p, v| p.corners = v,
            saved.clone(),
        )
        .keywords(["radius", "rounded", "shape"]),
    );
    let write = saved.clone();
    add(
        FINER,
        crate::settings::switch(
            "Reduce motion",
            false,
            |cx| requested(cx).motion == Motion::Reduced,
            move |reduced, cx| {
                update(&write, cx, |p| {
                    p.motion = if reduced {
                        Motion::Reduced
                    } else {
                        Motion::System
                    }
                })
            },
        )
        .description("Windows can also reduce motion for every app.")
        .keywords(["animation", "motion", "transitions"]),
    );
    preset_controls(registry, saved);
}

/// The color a designed swatch shows, in light or dark.
type Paint = Box<dyn Fn(&AppearancePrefs, bool) -> Hsla>;

/// One swatch: a designed color, or a custom one from a picker.
enum Choice {
    Designed {
        label: &'static str,
        color: Paint,
        selected: Box<dyn Fn(&AppearancePrefs) -> bool>,
        choose: Box<dyn Fn(&mut AppearancePrefs)>,
    },
    Custom {
        label: &'static str,
        selected: fn(&AppearancePrefs) -> bool,
        slot: fn(&mut AppearancePrefs) -> &mut Swatch,
        choose: fn(&mut AppearancePrefs),
    },
}

const SWATCH: f32 = 18.;
const SWATCH_TARGET: f32 = 26.;

/// A row of color swatches. The chosen one wears a ring.
fn swatches(
    title: &'static str,
    id: &'static str,
    saved: Saved,
    options: Vec<Choice>,
    reset: fn(&mut AppearancePrefs),
    dirty: fn(&AppearancePrefs) -> bool,
) -> SettingItem {
    let options = Rc::new(options);
    let persist = saved.clone();
    let field = SettingField::render(move |_, w, cx| {
        let prefs = requested(cx);
        let m = *materials(cx);
        let mut row = h_flex()
            .id(id)
            .gap(px(2.))
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(title);
        for (ix, option) in options.iter().enumerate() {
            let save = saved.clone();
            row = row.child(match option {
                Choice::Designed {
                    label,
                    color,
                    selected,
                    ..
                } => {
                    let chosen = selected(&prefs);
                    let options = options.clone();
                    ring(chosen, &m).child(
                        Button::new((id, ix))
                            .ghost()
                            .size(px(SWATCH_TARGET))
                            .p_0()
                            .rounded(px(SWATCH_TARGET / 2.))
                            .role(gpui_kit::Role::RadioButton)
                            .selected(chosen)
                            .bg(transparent_black())
                            .accessibility_label(*label)
                            .tooltip(*label)
                            .child(dot(color(&prefs, m.light), &m))
                            .on_click(move |_, _, cx| {
                                if let Choice::Designed { choose, .. } = &options[ix] {
                                    update(&save, cx, |p| choose(p));
                                }
                            }),
                    )
                }
                Choice::Custom {
                    label,
                    selected,
                    slot,
                    choose,
                } => {
                    let chosen = selected(&prefs);
                    let (slot, choose) = (*slot, *choose);
                    let current = *slot(&mut prefs.clone());
                    let picker = w.use_keyed_state((id, ix), cx, move |w, cx| {
                        cx.subscribe(&cx.entity(), move |_, _, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(Some(color)) = event else {
                                return;
                            };
                            update(&save, cx, |p| {
                                *slot(p) = Swatch::from_color(*color);
                                choose(p);
                            });
                        })
                        .detach();
                        ColorPickerState::new(w, cx).default_value(current.color())
                    });
                    if picker.read(cx).value().map(Swatch::from_color) != Some(current) {
                        picker.update(cx, |p, cx| p.set_value(current.color(), w, cx));
                    }
                    // A pipette, drawn in the custom color once it is chosen.
                    ring(chosen, &m).child(
                        ColorPicker::new(&picker)
                            .small()
                            .icon(
                                Icon::new(IconName::Pipette)
                                    .size(px(SWATCH - 2.))
                                    .text_color(if chosen {
                                        current.color()
                                    } else {
                                        m.text_muted
                                    }),
                            )
                            .accessibility_label(*label),
                    )
                }
            });
        }
        row
    })
    .on_reset(
        move |cx| dirty(&requested(cx)),
        move |_, cx| update(&persist, cx, reset),
    );
    SettingItem::new(title, field)
}

/// The space around a swatch, which rings the chosen one.
fn ring(chosen: bool, m: &Materials) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(SWATCH_TARGET + 4.))
        .rounded_full()
        .border_2()
        .border_color(if chosen { m.text } else { transparent_black() })
}

fn dot(fill: Hsla, m: &Materials) -> Div {
    div()
        .size(px(SWATCH))
        .flex_shrink_0()
        .rounded_full()
        .bg(fill)
        .border_1()
        .border_color(m.text.opacity(0.14))
}

/// A short choice among named values, as one segmented control.
fn segmented<T: Copy + PartialEq + 'static>(
    title: &'static str,
    id: &'static str,
    options: &'static [(T, &'static str)],
    get: fn(&AppearancePrefs) -> T,
    set: fn(&mut AppearancePrefs, T),
    saved: Saved,
) -> SettingItem {
    let persist = saved.clone();
    let field = SettingField::render(move |_, _, cx| {
        let value = get(&requested(cx));
        let m = *materials(cx);
        let saved = saved.clone();
        segments(
            id,
            title,
            &m,
            options.iter().map(|&(v, label)| {
                let saved = saved.clone();
                (
                    v == value,
                    label,
                    div().child(label),
                    move |cx: &mut App| update(&saved, cx, |p| set(p, v)),
                )
            }),
        )
    })
    .on_reset(
        move |cx| get(&requested(cx)) != get(&AppearancePrefs::default()),
        move |_, cx| update(&persist, cx, |p| set(p, get(&AppearancePrefs::default()))),
    );
    SettingItem::new(title, field)
}

/// A track holding one button per value; the chosen value is raised.
fn segments<E: IntoElement, F: Fn(&mut App) + 'static>(
    id: &'static str,
    title: &'static str,
    m: &Materials,
    options: impl Iterator<Item = (bool, &'static str, E, F)>,
) -> Stateful<Div> {
    let mut track = h_flex()
        .id(id)
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(super::size::radius() + 2.))
        .bg(m.control)
        .role(gpui_kit::Role::RadioGroup)
        .aria_label(title);
    for (ix, (chosen, label, content, choose)) in options.enumerate() {
        track = track.child(
            Button::new((id, ix))
                .ghost()
                .small()
                .px(px(10.))
                .role(gpui_kit::Role::RadioButton)
                .selected(chosen)
                .accessibility_label(label)
                .child(
                    div()
                        .text_size(px(super::size::text_small()))
                        .text_color(if chosen { m.text } else { m.text_muted })
                        .when(chosen, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(content),
                )
                .when(chosen, |b| b.bg(m.raised))
                .on_click(move |_, _, cx| choose(cx)),
        );
    }
    track
}

/// Typefaces, each named in its own face.
fn fonts(saved: Saved) -> SettingItem {
    let persist = saved.clone();
    let field = SettingField::render(move |_, _, cx| {
        let value = requested(cx).font;
        let m = *materials(cx);
        let saved = saved.clone();
        segments(
            "typeface",
            "Typeface",
            &m,
            InterfaceFont::OPTIONS.iter().map(move |&(font, label)| {
                let saved = saved.clone();
                (
                    font == value,
                    label,
                    div().font_family(font.family()).child(label),
                    move |cx: &mut App| update(&saved, cx, |p| p.font = font),
                )
            }),
        )
    })
    .on_reset(
        |cx| requested(cx).font != InterfaceFont::default(),
        move |_, cx| update(&persist, cx, |p| p.font = InterfaceFont::default()),
    );
    SettingItem::new("Typeface", field)
}

/// Opens or closes the finer choices. Search finds them by these words even
/// while they are closed.
/// The finer choices share one untitled sheet with their disclosure, so
/// opening it adds rows below the pointer and moves nothing above it.
const FINER: &str = "";

fn disclosure(open: bool) -> SettingItem {
    SettingItem::render(move |_, _, cx| {
        let m = *materials(cx);
        Button::new("appearance-more")
            .ghost()
            .small()
            .toggled(open)
            .accessibility_label(if open {
                "Fewer options"
            } else {
                "More options"
            })
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(super::size::text_small()))
                    .text_color(m.text_muted)
                    .child(if open {
                        "Fewer options"
                    } else {
                        "More options"
                    })
                    .child(
                        Icon::new(if open {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(super::size::ICON_SMALL)),
                    ),
            )
            .on_click(move |_, _, cx| {
                cx.global_mut::<Resolved>().more = !open;
                cx.refresh_windows();
            })
    })
    .keywords([
        "contrast",
        "secondary text",
        "selection",
        "separators",
        "typeface",
        "font",
        "numerals",
        "digits",
        "corners",
        "radius",
        "motion",
        "animation",
        "preset",
        "import",
        "export",
        "reset",
    ])
}

/// The theme as three pictures of the workspace, drawn in the palette each
/// would apply, with the current accent and surface.
fn theme_cards(saved: Saved) -> SettingItem {
    SettingItem::render(move |_, _, cx| {
        let prefs = requested(cx);
        let m = *materials(cx);
        let dark = prefs.materials(false, Backdrop::Solid);
        let light = prefs.materials(true, Backdrop::Solid);
        let mut row = h_flex()
            .id("theme")
            .w_full()
            .py(px(4.))
            .gap(px(12.))
            .role(gpui_kit::Role::RadioGroup)
            .aria_label("Theme");
        for (ix, &(theme, label)) in Appearance::OPTIONS.iter().enumerate() {
            let chosen = prefs.theme == theme;
            let saved = saved.clone();
            let picture = match theme {
                Appearance::Dark => miniature(&dark),
                Appearance::Light => miniature(&light),
                // Windows decides: the left half dark, the right half light.
                Appearance::System => div().relative().size_full().child(miniature(&dark)).child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(relative(0.5))
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(px(CARD_WIDTH - 4.))
                                .child(miniature(&light)),
                        ),
                ),
            };
            row = row.child(
                Button::new(("theme", ix))
                    .ghost()
                    .h_auto()
                    .p(px(4.))
                    .rounded(px(super::size::radius() + 4.))
                    .role(gpui_kit::Role::RadioButton)
                    .selected(chosen)
                    .accessibility_label(label)
                    .when(chosen, |b| b.bg(transparent_black()))
                    .child(
                        v_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(CARD_WIDTH))
                                    .h(px(CARD_HEIGHT))
                                    .rounded(px(super::size::radius() + 2.))
                                    .overflow_hidden()
                                    .border_2()
                                    .border_color(if chosen { m.accent } else { m.line })
                                    .child(picture),
                            )
                            .child(
                                div()
                                    .text_size(px(super::size::text_small()))
                                    .text_color(if chosen { m.text } else { m.text_muted })
                                    .when(chosen, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child(label),
                            ),
                    )
                    .on_click(move |_, _, cx| update(&saved, cx, |p| p.theme = theme)),
            );
        }
        row
    })
    .keywords([
        "theme",
        "dark",
        "light",
        "graphite",
        "porcelain",
        "follow windows",
        "system",
        "mode",
    ])
}

const CARD_WIDTH: f32 = 148.;
const CARD_HEIGHT: f32 = 92.;

/// A miniature of the workspace in `m`: the frame, a sidebar, a list with
/// its selected row, and the player.
fn miniature(m: &Materials) -> Div {
    let line = |w: f32, color: Hsla| div().h(px(3.)).w(px(w)).rounded(px(1.5)).bg(color);
    let row = |w: f32, selected: bool| {
        h_flex()
            .h(px(10.))
            .px(px(4.))
            .rounded(px(2.))
            .items_center()
            .when(selected, |d| d.bg(m.selected))
            .child(line(
                w,
                if selected {
                    m.text
                } else {
                    m.text_muted.opacity(0.7)
                },
            ))
    };
    v_flex()
        .size_full()
        .bg(m.chrome)
        .child(
            h_flex()
                .h(px(12.))
                .flex_shrink_0()
                .px(px(6.))
                .gap(px(4.))
                .items_center()
                .child(line(14., m.text_muted.opacity(0.6)))
                .child(line(10., m.text_faint.opacity(0.4))),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .bg(m.canvas)
                .child(
                    v_flex()
                        .w(px(36.))
                        .h_full()
                        .pt(px(6.))
                        .px(px(4.))
                        .gap(px(5.))
                        .border_r_1()
                        .border_color(m.line)
                        .child(line(20., m.text_muted.opacity(0.7)))
                        .child(line(16., m.text_muted.opacity(0.5)))
                        .child(line(22., m.text_muted.opacity(0.5))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .pt(px(4.))
                        .px(px(3.))
                        .gap(px(2.))
                        .child(row(52., false))
                        .child(row(44., true))
                        .child(row(60., false))
                        .child(row(36., false)),
                ),
        )
        .child(
            h_flex()
                .h(px(16.))
                .flex_shrink_0()
                .px(px(6.))
                .gap(px(6.))
                .items_center()
                .bg(m.transport)
                .border_t_1()
                .border_color(m.line)
                .child(div().size(px(7.)).rounded_full().bg(m.text))
                .child(
                    div()
                        .flex_1()
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(m.text_faint.opacity(0.3))
                        .child(div().w(relative(0.4)).h_full().rounded(px(1.)).bg(m.accent)),
                ),
        )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    version: u8,
    appearance: AppearancePrefs,
}

impl Preset {
    fn load(path: &std::path::Path) -> anyhow::Result<AppearancePrefs> {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(16385)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() <= 16384, "Appearance preset exceeds 16 KiB");
        let preset: Self = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(preset.version == 1, "Unsupported appearance preset version");
        Ok(preset.appearance)
    }

    fn save(path: &std::path::Path, appearance: AppearancePrefs) -> anyhow::Result<()> {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| anyhow::anyhow!("Missing parent directory"))?,
        )?;
        serde_json::to_writer_pretty(
            &mut file,
            &Self {
                version: 1,
                appearance,
            },
        )?;
        file.flush()?;
        file.persist(path)?;
        Ok(())
    }
}

fn preset_controls(registry: &mut Registry, saved: Saved) {
    registry.add(
        Section::Appearance,
        FINER,
        SettingItem::new(
            "Appearance preset",
            SettingField::render(move |_, _, _| {
                let load = saved.clone();
                let reset = saved.clone();
                h_flex()
                    .gap(px(6.))
                    .child(
                        Button::new("save-appearance")
                            .small()
                            .outline()
                            .label("Save…")
                            .on_click(|_, w, cx| {
                                let prefs = requested(cx);
                                let chosen = cx.prompt_for_new_path(
                                    std::path::Path::new("."),
                                    Some("Dekzer appearance.json"),
                                );
                                w.spawn(cx, async move |cx| {
                                    let Ok(Ok(Some(path))) = chosen.await else {
                                        return;
                                    };
                                    let result = cx
                                        .background_executor()
                                        .spawn(async move { Preset::save(&path, prefs) })
                                        .await;
                                    if let Err(e) = result {
                                        let _ = cx.update(|w, cx| {
                                            w.push_notification(
                                                format!("Could not save appearance: {e}"),
                                                cx,
                                            )
                                        });
                                    }
                                })
                                .detach();
                            }),
                    )
                    .child(
                        Button::new("open-appearance")
                            .small()
                            .outline()
                            .label("Open…")
                            .on_click(move |_, w, cx| {
                                let chosen = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some("Open appearance preset".into()),
                                });
                                let load = load.clone();
                                w.spawn(cx, async move |cx| {
                                    let Ok(Ok(Some(paths))) = chosen.await else {
                                        return;
                                    };
                                    let Some(path) = paths.into_iter().next() else {
                                        return;
                                    };
                                    let result = cx
                                        .background_executor()
                                        .spawn(async move { Preset::load(&path) })
                                        .await;
                                    let _ = cx.update(|w, cx| match result {
                                        Ok(p) => {
                                            apply_requested(p, cx);
                                            load(cx)
                                        }
                                        Err(e) => w.push_notification(
                                            format!("Could not open appearance: {e}"),
                                            cx,
                                        ),
                                    });
                                })
                                .detach();
                            }),
                    )
                    .child(
                        Button::new("restore-appearance")
                            .small()
                            .ghost()
                            .label("Restore defaults")
                            .on_click(move |_, _, cx| {
                                apply_requested(Default::default(), cx);
                                reset(cx);
                            }),
                    )
            }),
        )
        .description(
            "Save or open a portable appearance, including your colors, material and typography.",
        )
        .keywords(["import", "export", "reset"]),
    );
}

#[cfg(test)]
mod tests {
    use super::{Accent, AppearancePrefs, Backdrop, CustomColors, Preset, Swatch, Tone, contrast};

    #[test]
    fn portable_preset_checks_version_size_and_channel_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("appearance.json");
        let prefs = AppearancePrefs {
            backdrop: Backdrop::Acrylic,
            accent: Accent::Custom,
            ..Default::default()
        };
        Preset::save(&file, prefs).unwrap();
        assert_eq!(Preset::load(&file).unwrap(), prefs);
        for invalid in [
            r#"{"version":2,"appearance":{}}"#,
            r#"{"version":1,"appearance":{"colors":{"accent":[256,0,0,0]}}}"#,
            r#"{"version":1,"appearance":{"backdrop":"unknown"}}"#,
        ] {
            std::fs::write(&file, invalid).unwrap();
            assert!(Preset::load(&file).is_err());
        }
        std::fs::write(&file, vec![b' '; 16385]).unwrap();
        assert!(Preset::load(&file).is_err());
    }

    #[test]
    fn custom_palette_resolves_text_and_keeps_musical_colors_independent() {
        for light in [false, true] {
            for color in [
                Swatch([255, 255, 255, 255]),
                Swatch([0, 0, 0, 255]),
                Swatch([30, 112, 178, 42]),
            ] {
                let p = AppearancePrefs {
                    tone: Tone::Custom,
                    accent: Accent::Custom,
                    colors: CustomColors {
                        tint: color,
                        accent: color,
                    },
                    ..Default::default()
                };
                let opaque = p.materials(light, Backdrop::Solid);
                let translucent = p.materials(light, Backdrop::Transparent);
                assert!(contrast(opaque.accent, opaque.canvas) >= 4.5);
                assert!(contrast(opaque.on_accent, opaque.accent) >= 4.5);
                assert!(contrast(opaque.text_muted, opaque.canvas) >= 4.5);
                assert_eq!(opaque.canvas.a, 1.);
                assert!(translucent.canvas.a < 1.);
                assert_eq!(
                    opaque.wave.cursor,
                    AppearancePrefs::default()
                        .materials(light, Backdrop::Solid)
                        .wave
                        .cursor
                );
            }
        }
    }
}
