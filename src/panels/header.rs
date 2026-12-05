//! The parts of a pane header that panels supply: one height, inset and type
//! scale, so headers of panels that sit side by side line up and read alike.
//!
//! The pane names the panel, so its controls never repeat that name. They
//! summarize the panel's settings and hold the panel's own actions.
use crate::theme::{Materials, size};
use gpui_kit::{
    component::{
        Selectable, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
    },
    prelude::*,
    *,
};

/// Which part of a header's free space a drag target fills.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DragZone {
    /// The grip beside a panel that names itself through its controls. It
    /// stands in for the panel's tab, for the pointer and the keyboard.
    Grip,
    /// Free space away from the window's top edge, which also moves the panel.
    Fill,
}

/// Builds the dock-owned drag target in a panel header.
pub type DragSpace = std::rc::Rc<dyn Fn(DragZone) -> AnyElement>;
/// Builds the group's contextual Add Panel button.
pub type AddPanel = std::rc::Rc<dyn Fn() -> AnyElement>;

/// The width of the grip that moves a panel without a tab.
pub const GRIP: f32 = 24.;

#[derive(Clone)]
pub struct HeaderContext {
    /// The header is in the window's top row, where free space is caption.
    pub caption: bool,
    pub drag: Option<DragSpace>,
    /// The panel names itself, so a grip beside its controls moves it.
    pub grip: bool,
    /// The group's Add Panel button, when the header itself places it.
    pub add: Option<AddPanel>,
    /// The width the controls may take, when the layout knows it. Controls
    /// that do not fit leave the least needed out, as their menu holds them.
    pub available: Option<f32>,
}

impl HeaderContext {
    /// A header that only holds controls, below a strip or inside a panel.
    pub fn plain(available: Option<f32>) -> Self {
        Self {
            caption: false,
            drag: None,
            grip: false,
            add: None,
            available,
        }
    }

    /// The fixed width [`space`](Self::space) reserves before its free part.
    pub fn leading_room(&self) -> f32 {
        let grip = if self.grip && self.drag.is_some() {
            GRIP
        } else {
            0.
        };
        grip + if self.add.is_some() { ADD } else { 0. }
    }

    /// The header's free space. A tab or a grip moves the panel. In the
    /// window's top row the rest is the window's caption, so it moves and
    /// maximizes the window; elsewhere the rest moves the panel too.
    pub fn space(&self) -> Div {
        let grip = self.drag.as_ref().filter(|_| self.grip);
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when_some(grip, |space, drag| {
                space.child(
                    h_flex()
                        .w(px(GRIP))
                        .flex_shrink_0()
                        .h_full()
                        .child(drag(DragZone::Grip)),
                )
            })
            .when_some(self.add.as_ref(), |space, add| space.child(add()))
            .map(|space| {
                if self.caption {
                    space.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag),
                    )
                } else if let Some(drag) = &self.drag {
                    space.child(drag(DragZone::Fill))
                } else {
                    space.child(div().flex_1().min_w_0().h_full())
                }
            })
    }

    /// [`detail`] that fills the header's free space, which stays caption.
    pub fn detail(&self, label: impl Into<SharedString>, m: &Materials) -> Div {
        detail(label, m)
            .h_full()
            .flex()
            .items_center()
            .when(self.caption, |d| {
                d.window_control_area(WindowControlArea::Drag)
            })
    }
}

/// The width of a group's Add Panel button.
pub const ADD: f32 = 26.;

/// A row of panel controls below a tab strip, and the frame of headers
/// inside a panel. Callers add a [`summary`], [`detail`] and trailing
/// controls.
pub fn panel_header() -> Div {
    h_flex()
        .h(px(crate::theme::metrics().header))
        .flex_shrink_0()
        .pl(px(size::INSET))
        .pr(px(size::INSET - 6.))
        .gap(px(size::GAP))
        .items_center()
}

/// A panel's controls inside its pane's header: a summary, details and
/// trailing actions in one row.
pub fn controls() -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .pr(px(size::INSET - 6.))
        .gap(px(size::GAP))
        .items_center()
}

/// A square pointer and focus target for an icon-only header action.
pub(super) fn icon_button(id: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .size(px(crate::theme::metrics().icon_button))
        .key_context("PanelIconButton")
}

/// What the panel shows, such as its view or measurement.
pub fn summary(label: impl Into<SharedString>, m: &Materials) -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(size::text_small()))
        .text_color(m.text)
        .child(label.into())
}

/// Its current settings or status, which gives way first when space is short.
pub fn detail(label: impl Into<SharedString>, m: &Materials) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(size::text_small()))
        .text_color(m.text_muted)
        .child(label.into())
}

/// The horizontal padding of a [`scope_choice`]. A list of choices that
/// should start on a text edge is offset by it.
pub const SCOPE_PADDING: f32 = 7.;

/// One choice of a local scope, such as a waveform's Track or Full CD, a
/// history's period or a release's CDs. Scopes are not tabs or workspace
/// panels: the chosen one is set in full-strength medium text, the others
/// rest quietly, and none takes a fill, so a row of them reads as one
/// control.
pub fn scope_choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    m: &Materials,
) -> Button {
    let text = if selected { m.text } else { m.text_faint };
    Button::new(id)
        .ghost()
        .xsmall()
        // Space chooses the focused scope instead of pausing playback.
        .key_context("PanelIconButton")
        .h(px(24.))
        .px(px(SCOPE_PADDING))
        .label(label)
        .text_size(px(size::text_small()))
        .text_color(text)
        .when(selected, |b| b.font_weight(FontWeight::MEDIUM))
        .selected(selected)
        .bg(transparent_black())
}
