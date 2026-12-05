//! Rows shared by the navigation panels, and what they drag.
use crate::{
    disclosure::Disclosure,
    theme::{Materials, materials},
};
use gpui_kit::{
    component::{Icon, h_flex},
    prelude::*,
    *,
};
use std::path::PathBuf;

/// Each level of the Files filesystem tree.
pub const INDENT: f32 = 14.;

/// A folder dragged from Files: onto Library to add it there. Dragging
/// never moves or copies the folder itself.
#[derive(Clone)]
pub struct DraggedFolder {
    pub path: PathBuf,
    pub label: SharedString,
    /// The Place it is, so Files can reorder Places by dragging.
    pub place: bool,
}
impl Render for DraggedFolder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(self.label.clone(), cx)
    }
}

/// The small label that follows the pointer while something is dragged.
pub fn chip(label: SharedString, cx: &App) -> Div {
    let m = materials(cx);
    div()
        .px(px(10.))
        .py(px(5.))
        .rounded(px(crate::theme::size::radius()))
        .bg(m.overlay)
        .border_1()
        .border_color(m.control_line)
        .text_size(px(crate::theme::size::text()))
        .text_color(m.text)
        .child(label)
}

/// A destination's glyph.
pub const ICON: f32 = crate::theme::size::ICON;
/// A playlist's or collection's identity: large enough for a four-cover
/// mosaic to read as four covers, small enough to keep the list calm. Its
/// column keeps one width at every density, so labels share one edge.
pub const ART: f32 = 28.;
/// Space between the leading column and the label. Destination glyphs are
/// centered in a column as wide as an identity, so glyph rows and artwork
/// rows share one text edge.
const ICON_GAP: f32 = 10.;
/// The sidebar's leading edge. Sheet labels, section headings and every
/// row's leading column start here.
pub const EDGE: f32 = crate::shell::skin::TAB_X;

/// Section headings: smaller and stronger than the rows they introduce,
/// sitting close to their first row and well clear of the section above.
pub const HEADING_ROW: f32 = 28.;
/// Space between groups of destinations within a section.
pub const GROUP_GAP: f32 = 10.;

/// How far a navigation row's fill stands in from the panel's edges.
pub const ROW_INSET: f32 = 6.;

/// The surface every navigation row shares: height, insets, hover,
/// selection and keyboard focus. A row's fill stands in from the panel's
/// edges with rounded ends. The selected destination takes a neutral fill,
/// quieter than a selected track, because it says where the listener is
/// rather than what they chose; the pointer lifts a row halfway there.
pub fn nav_surface(
    id: ElementId,
    label: SharedString,
    selected: bool,
    m: &Materials,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
        .key_context("NavigationRow")
        .focusable()
        .tab_stop(true)
        .h(px(crate::theme::metrics().row))
        // The fill's inset and the focus border are part of the edge inset,
        // so labels keep the sidebar's text edge.
        .mx(px(ROW_INSET))
        .pl(px(EDGE - 1. - ROW_INSET))
        .pr(px(EDGE - 1. - ROW_INSET))
        .rounded(px(crate::theme::size::radius()))
        .gap(px(ICON_GAP))
        .flex_shrink_0()
        .items_center()
        .text_size(px(crate::theme::size::text()))
        .text_color(if selected { m.text } else { m.text_muted })
        .when(selected, |d| d.bg(m.control))
        .when(!selected, |d| d.hover(|d| d.bg(m.hover).text_color(m.text)))
        // Keyboard focus outlines the row inside a border it always reserves.
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|d| d.text_color(m.text).border_color(m.focus_line()))
}

/// A Library row: an icon that says what the destination is, and its name.
/// The glyph is centered in the identity column; selection brightens it with
/// the label rather than coloring it.
pub fn nav_row(
    id: ElementId,
    icon: Icon,
    label: SharedString,
    selected: bool,
    m: &Materials,
) -> Stateful<Div> {
    nav_surface(id, label.clone(), selected, m)
        .child(
            div()
                .w(px(ART))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(icon.size(px(ICON)).text_color(if selected {
                    m.text
                } else {
                    m.text_faint
                })),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// A row led by a playlist's or collection's identity, which carries its
/// own color, so selection changes only the surface and the label.
pub fn identity_row(
    id: ElementId,
    identity: Div,
    label: SharedString,
    selected: bool,
    m: &Materials,
) -> Stateful<Div> {
    nav_surface(id, label.clone(), selected, m)
        .h(px(crate::theme::metrics().art_row))
        .child(identity)
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// A Library section heading: a short, semibold label with its disclosure
/// beside it. The section's add button stays in place and appears with the
/// pointer or keyboard focus, so the heading never shifts.
pub fn section_row(
    id: ElementId,
    title: SharedString,
    open: bool,
    selected: bool,
    m: &Materials,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    add_button: Stateful<Div>,
) -> Stateful<Div> {
    let group: SharedString = format!("section-{title}").into();
    nav_surface(id, format!("Browse {title}").into(), selected, m)
        .group(group.clone())
        .h(px(HEADING_ROW))
        .pr(px(EDGE - 7.))
        .gap(px(6.))
        .aria_expanded(open)
        .text_size(px(crate::theme::size::label()))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!selected, |d| d.text_color(m.text_faint))
        .child(
            div()
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .child(title.clone()),
        )
        .child(
            Disclosure::new("disclosure", open, title)
                .reveal_in(group.clone())
                .on_toggle(on_toggle),
        )
        .child(div().flex_1())
        .child(
            add_button
                .invisible()
                .group_hover(group, |d| d.visible())
                .focus_visible(|d| d.visible()),
        )
}
