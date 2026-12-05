use super::*;
use crate::settings::{Registry, Section, choice};
use gpui_kit::component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    h_flex,
    setting::{SettingField, SettingItem},
};
use std::rc::Rc;

macro_rules! choices {
    ($name:ident { $first:ident => $label:literal $(,$variant:ident => $text:literal)* }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name { #[default] $first, $($variant),* }
        impl $name {
            const OPTIONS: &'static [(Self,&'static str)] = &[(Self::$first,$label),$((Self::$variant,$text)),*];
        }
    };
}
choices!(Appearance { Dark => "Graphite", Light => "Porcelain", System => "Follow Windows" });
choices!(Backdrop { Solid => "Solid", Transparent => "Transparent", Acrylic => "Desktop Acrylic", Mica => "Mica", MicaAlt => "Mica Alt" });
choices!(Tone { Neutral => "Neutral", Slate => "Slate", Warm => "Warm gray", Custom => "Custom" });
choices!(Accent { Steel => "Steel blue", Sage => "Sage", Amber => "Amber", Rose => "Rose", Custom => "Custom" });
choices!(Emphasis { Standard => "Standard", Quiet => "Quiet", Strong => "Strong" });
choices!(Opacity { Balanced => "Balanced", Airy => "Airy", Dense => "Dense" });
choices!(InterfaceFont { System => "Segoe UI", Humanist => "Calibri", Sans => "Arial" });
choices!(Figures { Tabular => "Tabular", Proportional => "Proportional" });
choices!(TypeSize { Standard => "Standard", Small => "Small", Large => "Large" });
choices!(Corners { Standard => "Standard", Square => "Square", Round => "Round" });
choices!(Motion { System => "Follow Windows", Reduced => "Reduced" });
choices!(Cursor { Neutral => "Neutral", Gold => "Gold", Cyan => "Cyan" });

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
    foreground: Emphasis,
    selection: Emphasis,
    separators: Emphasis,
    panels: Opacity,
    chrome: Opacity,
    transport: Opacity,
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
        m.text_muted = match self.foreground {
            Emphasis::Quiet => m.text_muted.blend(m.canvas.opacity(0.12)),
            Emphasis::Strong => m.text_muted.blend(m.text.opacity(0.35)),
            Emphasis::Standard => m.text_muted,
        };
        if self.tone == Tone::Custom || self.foreground != Emphasis::Standard {
            m.text = readable(m.text, m.canvas);
            m.text_muted = readable(m.text_muted, m.canvas);
            m.text_faint = readable(m.text_faint, m.canvas);
        }
        if self.tone == Tone::Custom || self.accent == Accent::Custom {
            m.accent = readable(m.accent, m.canvas);
        }
        m.on_accent = readable(m.on_accent, m.accent);
        m.selected = m.accent.opacity(0.15 * self.selection.factor());
        m.line = match self.separators {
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
            m.canvas.a = self.panels.alpha();
            m.chrome.a = self.chrome.alpha();
            m.transport.a = self.transport.alpha();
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
    let applied = cx.try_global::<Resolved>().and_then(|s| s.applied);
    cx.set_global(Resolved {
        requested: prefs,
        backdrop,
        applied,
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

pub fn preferences(registry: &mut Registry, cx: &App, saved: impl Fn(&mut App) + 'static) {
    let saved = Rc::new(saved);
    let effective = cx.global::<Resolved>().backdrop != Backdrop::Solid;
    macro_rules! field {
        ($group:literal,$title:literal,$field:ident,$options:expr,$desc:expr) => {{
            let save = saved.clone();
            let item = choice(
                $title,
                $options,
                AppearancePrefs::default().$field,
                |cx| requested(cx).$field,
                move |v, cx| {
                    let mut p = requested(cx);
                    p.$field = v;
                    apply_requested(p, cx);
                    save(cx);
                },
            )
            .description($desc);
            registry.add(Section::Appearance, $group, item);
        }};
    }
    field!(
        "Palette",
        "Theme",
        theme,
        Appearance::OPTIONS.iter().copied(),
        "The colors of the workspace."
    );
    field!(
        "Palette",
        "Surface tone",
        tone,
        Tone::OPTIONS.iter().copied(),
        "Tint the neutral surfaces."
    );
    field!(
        "Palette",
        "Accent",
        accent,
        Accent::OPTIONS.iter().copied(),
        "Focus, selection and playback actions."
    );
    if requested(cx).tone == Tone::Custom {
        swatch_field(
            registry,
            "Surface tint",
            |p| &mut p.colors.tint,
            saved.clone(),
        );
    }
    if requested(cx).accent == Accent::Custom {
        swatch_field(
            registry,
            "Accent color",
            |p| &mut p.colors.accent,
            saved.clone(),
        );
    }
    field!(
        "Palette",
        "Secondary text",
        foreground,
        Emphasis::OPTIONS.iter().copied(),
        "Emphasis of supporting labels."
    );
    field!(
        "Palette",
        "Selection intensity",
        selection,
        Emphasis::OPTIONS.iter().copied(),
        "Strength of the selected row."
    );
    field!(
        "Palette",
        "Separator contrast",
        separators,
        Emphasis::OPTIONS.iter().copied(),
        "Contrast between adjoining surfaces."
    );
    field!(
        "Window material",
        "Backdrop",
        backdrop,
        Backdrop::OPTIONS.iter().copied(),
        if !effective && requested(cx).backdrop != Backdrop::Solid {
            "Solid is active. Windows transparency, contrast settings or this Windows version prevent the requested effect."
        } else {
            "The Windows compositor supplies the material behind the interface."
        }
    );
    if effective {
        field!(
            "Window material",
            "Panel opacity",
            panels,
            Opacity::OPTIONS.iter().copied(),
            "Tint over the backdrop in content panels."
        );
        field!(
            "Window material",
            "Chrome opacity",
            chrome,
            Opacity::OPTIONS.iter().copied(),
            "Tint behind tabs and window controls."
        );
        field!(
            "Window material",
            "Transport opacity",
            transport,
            Opacity::OPTIONS.iter().copied(),
            "Tint behind the player."
        );
    }
    field!(
        "Type and layout",
        "Interface font",
        font,
        InterfaceFont::OPTIONS.iter().copied(),
        "Typeface for controls, names and tables."
    );
    field!(
        "Type and layout",
        "Text size",
        type_size,
        TypeSize::OPTIONS.iter().copied(),
        "Size of interface labels and controls."
    );
    field!(
        "Type and layout",
        "Numerals",
        figures,
        Figures::OPTIONS.iter().copied(),
        "Digit widths in clocks, counts and table values."
    );
    field!(
        "Type and layout",
        "Density",
        density,
        Density::ALL.map(|d| (d, d.label())),
        "Vertical spacing of rows, headers and controls."
    );
    field!(
        "Type and layout",
        "Corners",
        corners,
        Corners::OPTIONS.iter().copied(),
        "Shape of controls and selection outlines."
    );
    field!(
        "Type and layout",
        "Motion",
        motion,
        Motion::OPTIONS.iter().copied(),
        "Reduced motion keeps transitions still."
    );
    field!(
        "Waveform",
        "Color intensity",
        waveform,
        Emphasis::OPTIONS.iter().copied(),
        "Saturation of the musical color bands."
    );
    field!(
        "Waveform",
        "Playhead",
        playhead,
        Cursor::OPTIONS.iter().copied(),
        "Color of the current playback position."
    );
    preset_controls(registry, saved);
}

fn swatch_field(
    registry: &mut Registry,
    title: &'static str,
    slot: fn(&mut AppearancePrefs) -> &mut Swatch,
    saved: Rc<impl Fn(&mut App) + 'static>,
) {
    let persist = saved.clone();
    let field = SettingField::render(move |_, w, cx| {
        let swatch = *slot(&mut requested(cx));
        let save = saved.clone();
        let picker = w.use_keyed_state(title, cx, move |w, cx| {
            cx.subscribe(&cx.entity(), move |_, _, event: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let mut prefs = requested(cx);
                *slot(&mut prefs) = Swatch::from_color(*color);
                apply_requested(prefs, cx);
                save(cx);
            })
            .detach();
            ColorPickerState::new(w, cx).default_value(swatch.color())
        });
        if picker.read(cx).value().map(Swatch::from_color) != Some(swatch) {
            picker.update(cx, |p, cx| p.set_value(swatch.color(), w, cx));
        }
        ColorPicker::new(&picker).accessibility_label(title)
    })
    .on_reset(
        move |cx| *slot(&mut requested(cx)) != *slot(&mut AppearancePrefs::default()),
        move |_, cx| {
            let mut prefs = requested(cx);
            *slot(&mut prefs) = *slot(&mut AppearancePrefs::default());
            apply_requested(prefs, cx);
            persist(cx);
        },
    );
    registry.add(
        Section::Appearance,
        "Palette",
        SettingItem::new(title, field),
    );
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

fn preset_controls(registry: &mut Registry, saved: Rc<impl Fn(&mut App) + 'static>) {
    registry.add(
        Section::Appearance,
        "Presets",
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
