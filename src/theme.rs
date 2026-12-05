//! Dekzer appearance.
//!
//! A handful of materials describe the whole interface. `install` maps them
//! onto GPUI Kit's theme, so Kit components (Dock, DataTable, menus, inputs)
//! and Dekzer's own views draw from the same source. Dekzer-specific roles
//! such as the waveform read [`Materials`] directly.
//!
//! A new appearance is a new `Materials` value, not a new frontend: Light and
//! the translucent Glass mode will supply their own materials and, for Glass,
//! a window background effect behind the chrome surfaces.
use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

mod appearance;
pub use appearance::{
    Appearance, AppearancePrefs, apply_requested, preferences, requested, sync_window,
};

#[derive(Clone, Copy)]
pub struct Materials {
    /// The window's frame: the recess behind inactive tabs, caption bands
    /// and empty docks. It recedes behind the panels.
    pub chrome: Hsla,
    /// Every panel's surface, wherever the panel is placed, so a panel looks
    /// the same in a dock and in the center. Headers continue it.
    pub canvas: Hsla,
    /// The transport bar, anchored at the window's foot: the instrument the
    /// workspace rests on.
    pub transport: Hsla,
    /// Surfaces that sit a step above the canvas, such as Settings groups.
    pub raised: Hsla,
    /// Menus, popovers and tooltips.
    pub overlay: Hsla,
    /// Structural borders and separators.
    pub line: Hsla,
    /// Borders of controls that accept input.
    pub control_line: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    /// Used sparingly: selection, focus, active playback.
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// Pointer feedback on rows and quiet buttons.
    pub hover: Hsla,
    /// A selected row or item.
    pub selected: Hsla,
    /// A neutral control fill.
    pub control: Hsla,
    pub control_hover: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub wave: Wave,
    pub light: bool,
    pub waveform_intensity: f64,
}

/// The waveform keeps its own colors so it never tints the interface. Its
/// background is not one of them: it continues the surface it is drawn on.
#[derive(Clone, Copy)]
pub struct Wave {
    pub cursor: Hsla,
}

impl Global for Materials {}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}
fn hexa(v: u32, alpha: f32) -> Hsla {
    hex(v).opacity(alpha)
}

impl Materials {
    /// Dekzer Dark: deep neutral graphite with a restrained steel-blue
    /// accent. Surfaces differ by a few levels only; artwork, the waveform
    /// and interaction states carry the color.
    pub fn dark() -> Self {
        Self {
            chrome: hex(0x0b0b0d),
            canvas: hex(0x111113),
            transport: hex(0x0d0d0f),
            raised: hex(0x18181b),
            overlay: hex(0x1d1d21),
            line: hex(0x222226),
            control_line: hex(0x303036),
            // Track numbers and formats must stay readable on a selected row.
            text: hex(0xececef),
            text_muted: hex(0xa7a7b0),
            text_faint: hex(0x8f8f99),
            accent: hex(0x91afcb),
            on_accent: hex(0x0e1217),
            hover: hexa(0xffffff, 0.045),
            selected: hexa(0x91afcb, 0.15),
            control: hexa(0xffffff, 0.07),
            control_hover: hexa(0xffffff, 0.11),
            danger: hex(0xe5675f),
            warning: hex(0xd8ad5c),
            light: false,
            waveform_intensity: 1.0,
            wave: Wave {
                cursor: hex(0xf1f1f3),
            },
        }
    }
    /// The outline of whatever holds keyboard focus. Rows and tabs reserve a
    /// transparent border of the same width, so focus never moves content.
    pub fn focus_line(&self) -> Hsla {
        self.accent
    }
    /// The resting surface of a text field in the chrome, such as the
    /// address and Library search.
    pub fn field(&self) -> Hsla {
        self.hover
    }
    /// A placeholder for something that has no picture, such as a release
    /// without artwork: a quiet tile that never reads as artwork itself.
    pub fn placeholder(&self) -> Hsla {
        self.text.opacity(0.045)
    }
    /// Where a dragged tab or panel will land: a translucent ghost of the
    /// resulting region with a hairline edge, quieter than a selection.
    pub fn preview_fill(&self) -> Hsla {
        self.accent.opacity(0.11)
    }
    pub fn preview_edge(&self) -> Hsla {
        self.accent.opacity(0.55)
    }
}

/// The type scale and the geometry that density leaves alone, in logical
/// pixels. Vertical rhythm comes from [`metrics`].
///
/// Surfaces take their measurements from here rather than choosing their
/// own, so headers, rows and controls line up across panels that sit side
/// by side.
pub mod size {
    use std::cell::Cell;
    thread_local! {
        static TYPE_SCALE: Cell<f32> = const { Cell::new(1.) };
        static CORNER: Cell<f32> = const { Cell::new(6.) };
    }
    pub(super) fn set_proportions(scale: f32, radius: f32) {
        TYPE_SCALE.set(scale);
        CORNER.set(radius);
    }
    pub fn radius() -> f32 {
        CORNER.get()
    }
    pub fn type_scale() -> f32 {
        TYPE_SCALE.get()
    }

    // Type scale. Density never changes it.
    /// Rows, tab labels, menus and body text.
    pub fn text() -> f32 {
        14. * type_scale()
    }
    /// Secondary text: artists beside titles, durations, counts and status.
    pub fn text_small() -> f32 {
        13. * type_scale()
    }
    /// Table column headings, section headings, axis and measurement labels.
    pub fn label() -> f32 {
        12. * type_scale()
    }
    /// The recording that is playing, and other single prominent titles.
    pub fn title() -> f32 {
        16. * type_scale()
    }
    /// The title of a page in a destination such as Settings.
    pub fn page_title() -> f32 {
        20. * type_scale()
    }
    /// Display title for the release introduction.
    pub fn release_title() -> f32 {
        24. * type_scale()
    }

    // Icons.
    pub const ICON: f32 = 16.;
    pub const ICON_SMALL: f32 = 14.;

    // Horizontal spacing. Columns and alignment edges stay put at every
    // density.
    /// The horizontal inset of panel content from its edges.
    pub const INSET: f32 = 12.;
    /// Space between groups of related controls.
    pub const GAP: f32 = 8.;

    /// Minimum usable space for appending a dragged tab to a group.
    pub const TAB_DROP: f32 = 8.;
    /// The inset of a drop preview from the region it describes.
    pub const PREVIEW_INSET: f32 = 4.;
}

/// How much vertical room rows, headers and controls take. Density is not
/// scaling: type, icons, horizontal insets and the display scale stay the
/// same, so columns line up at every density.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl Density {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Comfortable];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Comfortable => "Comfortable",
        }
    }

    pub fn metrics(self) -> &'static Metrics {
        match self {
            Self::Compact => &Metrics::COMPACT,
            Self::Standard => &Metrics::STANDARD,
            Self::Comfortable => &Metrics::COMFORTABLE,
        }
    }
}

/// The vertical rhythm of one density, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Table, tree, queue and list rows, and Library destinations.
    pub row: f32,
    /// Pane headers, tab strips and panel toolbars share one height, so their
    /// edges line up across the window. The top row of panes is the window's
    /// caption.
    pub header: f32,
    /// A row that stacks a title over a subordinate line, as a narrow Queue
    /// does with each recording's artist.
    pub two_line: f32,
    /// Table column headings.
    pub heading: f32,
    /// A text field or labeled button.
    pub control: f32,
    /// An icon button inside a header or toolbar.
    pub icon_button: f32,
    /// A Library row led by a playlist's or collection's identity.
    pub art_row: f32,
    /// Space between sections of a list, such as Library's.
    pub section: f32,
    /// The transport bar when it shows the seek slider.
    pub transport: f32,
}

impl Metrics {
    pub const COMPACT: Self = Self {
        row: 26.,
        header: 34.,
        two_line: 40.,
        heading: 26.,
        control: 26.,
        icon_button: 26.,
        art_row: 34.,
        section: 14.,
        transport: 64.,
    };
    pub const STANDARD: Self = Self {
        row: 32.,
        header: 40.,
        two_line: 46.,
        heading: 30.,
        control: 30.,
        icon_button: 30.,
        art_row: 40.,
        section: 18.,
        transport: 72.,
    };
    pub const COMFORTABLE: Self = Self {
        row: 38.,
        header: 46.,
        two_line: 52.,
        heading: 34.,
        control: 34.,
        icon_button: 32.,
        art_row: 46.,
        section: 22.,
        transport: 80.,
    };
}

static DENSITY: AtomicU8 = AtomicU8::new(Density::Standard as u8);

/// The interface's density. Layout reads it while it builds elements, so it
/// is process-wide state with one owner: [`set_density`].
pub fn density() -> Density {
    match DENSITY.load(Ordering::Relaxed) {
        0 => Density::Compact,
        2 => Density::Comfortable,
        _ => Density::Standard,
    }
}

/// The vertical rhythm of the current density.
pub fn metrics() -> &'static Metrics {
    density().metrics()
}

/// Apply `density` to every window. Views that keep a measured pitch, such
/// as tables, compare it with [`metrics`] when they next render.
pub fn set_density(density: Density, cx: &mut App) -> bool {
    let changed = DENSITY.swap(density as u8, Ordering::Relaxed) != density as u8;
    if changed {
        cx.refresh_windows();
    }
    changed
}

thread_local! {
    static PROPORTIONAL_FIGURES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// OpenType numeral metrics shared by durations, counts, levels and times.
///
/// Rows and the player's clock ask for these on every frame, so they share
/// one allocation.
pub fn number_features() -> FontFeatures {
    static TABULAR: std::sync::LazyLock<FontFeatures> =
        std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    static PROPORTIONAL: std::sync::LazyLock<FontFeatures> =
        std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("pnum".into(), 1)])));
    if PROPORTIONAL_FIGURES.get() {
        PROPORTIONAL.clone()
    } else {
        TABULAR.clone()
    }
}

/// `color` in the 8-bit sRGB display codes Waveform Native composes in, so
/// a waveform continues the surface it is drawn on.
pub fn display_code(color: Hsla) -> [u8; 3] {
    let rgb = color.to_rgb();
    [rgb.r, rgb.g, rgb.b].map(|c| (c.clamp(0., 1.) * 255.).round() as u8)
}

pub fn materials(cx: &App) -> &Materials {
    cx.global::<Materials>()
}

/// Single-line text advance in the current interface font, in logical pixels.
pub(crate) fn label_width(label: SharedString, size: Pixels, window: &Window) -> Pixels {
    label_width_weighted(label, size, FontWeight::NORMAL, window)
}

/// [`label_width`] for text set in `weight`.
pub(crate) fn label_width_weighted(
    label: SharedString,
    size: Pixels,
    weight: FontWeight,
    window: &Window,
) -> Pixels {
    let run = TextRun {
        len: label.len(),
        font: Font {
            weight,
            ..window.text_style().font()
        },
        color: window.text_style().color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(label, size, &[run], None)
        .width
        .ceil()
}

/// The interface font. Windows 11 ships Segoe UI Variable; older systems fall
/// back to Segoe UI.
pub(crate) fn interface_font() -> &'static str {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    if std::path::Path::new(&windir)
        .join("Fonts")
        .join("SegUIVar.ttf")
        .exists()
    {
        "Segoe UI Variable Text"
    } else {
        "Segoe UI"
    }
}

pub fn install(appearance: Appearance, cx: &mut App) {
    apply_requested(AppearancePrefs::with_theme(appearance), cx);
}

fn install_materials(m: Materials, prefs: AppearancePrefs, light: bool, cx: &mut App) {
    Theme::change(
        if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        None,
        cx,
    );
    Theme::update(cx, |t| {
        t.font_family = prefs.font.family().into();
        // Kit sizes its menus, fields and small controls from the rem. At 16
        // px its menu text is 14 px, Dekzer's body size, with rows to match.
        // Dekzer's own surfaces give their text sizes explicitly, and the
        // window's default text stays `size::text()`.
        t.font_size = px(16. * prefs.type_size.factor());
        t.radius = px(prefs.corners.radius());
        t.radius_lg = px(prefs.corners.radius() + 4.);
        t.shadow = true;
        t.list.active_highlight = true;

        let c = &mut t.colors;
        c.background = if m.canvas.a < 1. {
            transparent_black()
        } else {
            m.canvas
        };
        c.foreground = m.text;
        c.muted = m.control;
        c.muted_foreground = m.text_muted;
        c.border = m.line;
        c.input = m.control_line;
        c.ring = m.accent.opacity(0.75);
        c.caret = m.text;
        c.selection = m.accent.opacity(0.32);
        c.overlay = hexa(0x000000, 0.35);
        c.window_border = m.line;

        c.accent = m.hover;
        c.accent_foreground = m.text;
        c.primary = m.accent;
        c.primary_hover = m.accent.blend(m.text.opacity(0.16));
        c.primary_active = m.accent.blend(m.chrome.opacity(0.14));
        c.primary_foreground = m.on_accent;
        c.secondary = m.control;
        c.secondary_hover = m.control_hover;
        c.secondary_active = hexa(0xffffff, 0.16);
        c.secondary_foreground = m.text;
        c.button = m.control;
        c.button_hover = m.control_hover;
        c.button_active = hexa(0xffffff, 0.16);
        c.button_foreground = m.text;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.button_secondary = c.secondary;
        c.button_secondary_hover = c.secondary_hover;
        c.button_secondary_active = c.secondary_active;
        c.button_secondary_foreground = c.secondary_foreground;

        c.danger = m.danger;
        c.danger_hover = m.danger.opacity(0.9);
        c.danger_active = m.danger.opacity(0.8);
        c.danger_foreground = m.danger;
        c.button_danger = m.danger;
        c.button_danger_hover = c.danger_hover;
        c.button_danger_active = c.danger_active;
        c.button_danger_foreground = m.on_accent;
        c.warning = m.warning;
        c.warning_foreground = m.warning;

        c.popover = m.overlay;
        c.popover_foreground = m.text;
        c.title_bar = m.chrome;
        c.title_bar_border = m.line;
        c.status_bar = m.chrome;
        c.status_bar_border = m.line;
        c.sidebar = m.chrome;
        c.sidebar_border = m.line;
        c.sidebar_foreground = m.text;
        c.sidebar_accent = m.hover;
        c.sidebar_accent_foreground = m.text;
        c.sidebar_primary = m.accent;
        c.sidebar_primary_foreground = m.on_accent;

        c.tab_bar = m.chrome;
        c.tab_bar_segmented = m.chrome;
        c.tab = hexa(0x000000, 0.);
        c.tab_active = m.canvas;
        c.tab_foreground = m.text_faint;
        c.tab_active_foreground = m.text;
        c.drag_border = m.accent;
        c.drop_target = m.accent.opacity(0.12);

        c.list = hexa(0x000000, 0.);
        c.list_hover = m.hover;
        c.list_active = m.selected;
        c.list_active_border = hexa(0x000000, 0.);
        c.list_even = hexa(0xffffff, 0.015);
        c.list_head = m.chrome;
        c.list_highlight_foreground = m.accent;

        // Panels provide the surface once. A second translucent table fill
        // would make the desktop disappear under the library.
        c.table = transparent_black();
        c.table_head = m.canvas;
        c.table_head_foreground = m.text_faint;
        c.table_row_border = hexa(0x000000, 0.);
        c.table_even = hexa(0xffffff, 0.014);
        c.table_hover = m.hover;
        c.table_active = m.selected;
        c.table_active_border = m.accent.opacity(0.45);

        c.scrollbar = hexa(0x000000, 0.);
        c.scrollbar_thumb = m.text.opacity(0.17);
        c.scrollbar_thumb_hover = m.text.opacity(0.30);
        c.slider_bar = m.accent;
        c.slider_thumb = m.text;
        c.progress_bar = m.accent;
        c.switch = if light { hex(0xbabcc2) } else { hex(0x3a3a40) };
        c.switch_thumb = m.text;
        c.skeleton = m.raised;
        c.link = m.accent;
        c.link_hover = c.primary_hover;
        c.link_active = c.primary_active;
        c.group_box = m.raised;
        c.group_box_foreground = m.text;
    });
    cx.set_global(m);
    // Thin scrollbars that appear on hover, as on Windows 11. GPUI Kit's
    // fade-while-scrolling mode keeps requesting frames for the folder tree,
    // which would cost CPU in an idle window.
    Theme::set_scrollbar_mode(gpui_kit::component::scroll::ScrollbarMode::Hover, cx);
}

#[cfg(test)]
mod tests {
    use super::{Hsla, Materials};

    fn luminance(color: Hsla) -> f32 {
        let linear = |channel: f32| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        let rgb = color.to_rgb();
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    }

    #[test]
    fn quiet_labels_keep_contrast_on_plain_surfaces_and_browser_rows() {
        let m = Materials::dark();
        for surface in [
            m.chrome,
            m.transport,
            m.canvas,
            m.raised,
            m.overlay,
            m.canvas.blend(m.hover),
            m.canvas.blend(m.selected),
        ] {
            let contrast = (luminance(m.text_faint) + 0.05) / (luminance(surface) + 0.05);
            assert!(contrast >= 4.5, "{contrast}:1 on {surface:?}");
        }
    }
}
