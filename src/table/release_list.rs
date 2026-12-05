//! One release surface for a release and for each of its CDs. A wide page
//! keeps the identity in a column beside one virtualized list of CD dividers
//! and recordings; a narrow page leads that list with the identity instead,
//! as its item zero. Item zero is presentation only. Selection, targets and
//! playback always use the music table's row indices and stable keys.
use super::*;
use crate::browser::Browser;
use gpui_kit::base::actions::{
    Cancel, SelectDown, SelectFirst, SelectLast, SelectPageDown, SelectPageUp, SelectUp,
};
use gpui_kit::component::{scroll::Scrollbar, table::TableEvent, v_virtual_list};
use std::rc::Rc;

const EMPTY_HEIGHT: f32 = 80.;
use crate::collection::ReleaseLayout as Preference;
const GUTTER: f32 = 12.;

/// Negotiate the identity's share after reserving a readable track row.
/// A listener who prefers columns accepts a smaller title measure.
fn side_width(width: f32, preference: Preference, title: f32, scale: f32) -> Option<f32> {
    if preference == Preference::Single {
        return None;
    }
    let tracks = LISTING_ARTIST_COLUMN * scale + GUTTER;
    let padding = 2. * crate::theme::size::INSET;
    let minimum = match preference {
        Preference::Automatic => (title * 0.68 + padding).clamp(256. * scale, 340. * scale),
        _ => 224. * scale,
    };
    (width >= minimum + tracks)
        .then(|| (width * 0.29).clamp(minimum, (width - tracks).min(348. * scale).max(minimum)))
}

/// The smallest artwork the identity column keeps on a short page.
const SIDE_ART_MIN: f32 = 96.;

/// The artwork of an identity column `side` wide on a page `height` tall,
/// whose names, actions and CDs take `rest`: as wide as the column, but
/// never pushing the CDs below the page.
pub(crate) fn side_art(side: f32, height: f32, rest: f32) -> f32 {
    (side - 2. * crate::theme::size::INSET)
        .min(height - rest - crate::theme::size::INSET)
        .max(SIDE_ART_MIN)
        .floor()
}

#[derive(Default)]
pub(super) struct ReleaseLayout {
    intro: Option<Introduction>,
    rows: Option<ItemSizes>,
    // Resolve the saved logical row after measuring the introduction.
    restore: Option<Viewport>,
}

struct Introduction {
    width: Pixels,
    side: Option<Pixels>,
    font: Font,
    scale: f32,
    density: crate::theme::Density,
    /// The introduction leading the list, or nothing beside a column.
    height: Pixels,
    /// The identity column without its artwork, which takes what remains.
    side_rest: Pixels,
    discs: Arc<[Arc<Disc>]>,
    membership: Option<Arc<crate::collection::Membership>>,
    /// The disc navigator's choices and which is current.
    scope: Vec<(Option<u32>, bool)>,
}

struct ItemSizes {
    sections: Sections,
    pitch: f32,
    count: usize,
    sizes: Rc<Vec<Size<Pixels>>>,
}

impl MusicTable {
    fn release_row_height(&self, row: usize) -> f32 {
        if self.header(row).is_some() {
            LISTING_DIVIDER
        } else {
            self.row_height
        }
    }

    pub(crate) fn reset_release_layout(&mut self) {
        self.release_layout = Default::default();
    }

    fn intro_height(&self) -> f32 {
        self.release_layout
            .intro
            .as_ref()
            .map_or(0., |i| f32::from(i.height))
    }

    fn release_sizes(&mut self, height: Pixels) -> Rc<Vec<Size<Pixels>>> {
        let count = self.len();
        if let Some(layout) = &self.release_layout.rows
            && layout.sizes[0].height == height
            && layout.count == count
            && layout.pitch == self.row_height
            && Arc::ptr_eq(&layout.sections.0, &self.rows.sections.0)
        {
            return layout.sizes.clone();
        }
        let mut sizes = vec![size(px(0.), px(self.row_height)); count + 1];
        sizes[0].height = height;
        for section in self.rows.sections.0.iter() {
            sizes[section.header + 1].height = px(LISTING_DIVIDER);
        }
        if count == 0 {
            sizes.push(size(px(0.), px(EMPTY_HEIGHT)));
        }
        let sizes = Rc::new(sizes);
        self.release_layout.rows = Some(ItemSizes {
            sections: self.rows.sections.clone(),
            pitch: self.row_height,
            count,
            sizes: sizes.clone(),
        });
        sizes
    }

    fn release_row_top(&self, row: usize) -> f32 {
        let dividers = self.rows.sections.preceding(row);
        self.intro_height()
            + (row - dividers) as f32 * self.row_height
            + dividers as f32 * LISTING_DIVIDER
    }
}

pub(super) fn bookmark(table: &TableState<MusicTable>) -> Viewport {
    let d = table.delegate();
    if let Some(view) = &d.release_layout.restore {
        return view.clone();
    }
    let y = -f32::from(
        table
            .vertical_scroll_handle
            .0
            .borrow()
            .base_handle
            .offset()
            .y,
    );
    let mut view = Viewport {
        scroll: y,
        ..Default::default()
    };
    if d.release_layout.intro.is_some() && y > 0. && y >= d.intro_height() && !d.is_empty() {
        let mut rows = 0..d.len();
        while rows.start < rows.end {
            let mid = rows.start + (rows.end - rows.start) / 2;
            if d.release_row_top(mid + 1) <= y {
                rows.start = mid + 1;
            } else {
                rows.end = mid;
            }
        }
        view.anchor = d.selected_key(rows.start);
        view.within_row = y - d.release_row_top(rows.start);
    }
    view
}

pub(super) fn restore(table: &mut TableState<MusicTable>, view: &Viewport) {
    table.delegate_mut().release_layout.restore = Some(view.clone());
    table
        .vertical_scroll_handle
        .0
        .borrow_mut()
        .deferred_scroll_to_item = None;
}

fn apply_viewport(table: &TableState<MusicTable>, view: &Viewport) {
    let d = table.delegate();
    let y = view
        .anchor
        .as_ref()
        .and_then(|k| d.position(k))
        .map_or(view.scroll, |row| {
            d.release_row_top(row) + view.within_row.clamp(0., d.release_row_height(row) - 0.01)
        });
    table
        .vertical_scroll_handle
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-y)));
}

pub(crate) fn surface(cx: &Context<Browser>) -> AnyElement {
    let browser = cx.entity();
    div()
        .id("tracks-viewport")
        .flex_1()
        .min_h_0()
        .mx(px(4.))
        .key_context("MusicTracks")
        .child(
            container_query(move |bounds, w, cx| {
                browser.update(cx, |b, cx| surface_at(b, bounds, w, cx))
            })
            .size_full(),
        )
        .into_any_element()
}

fn surface_at(
    browser: &Browser,
    page: Size<Pixels>,
    window: &mut Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let delegate = browser.table.read(cx).delegate();
    let title = delegate
        .page_discs
        .first()
        .map(|d| {
            d.release
                .as_ref()
                .or(browser.membership.as_ref())
                .map_or(d.title.as_str(), |r| r.title.as_str())
        })
        .unwrap_or("");
    let title = f32::from(crate::theme::label_width_weighted(
        title.to_owned().into(),
        px(crate::theme::size::release_title()),
        FontWeight::SEMIBOLD,
        window,
    ));
    let scale = crate::theme::size::type_scale();
    let font = window.text_style().font();
    let density = crate::theme::density();
    let side = side_width(
        f32::from(page.width),
        browser.prefs.release_layout,
        title,
        scale,
    )
    .map(px);
    let list_width = page.width - side.unwrap_or_default();
    let width = (list_width - px(GUTTER)).max(px(1.));
    let table = &browser.table;
    let scroll = browser.release_scroll.clone();
    let scope: Vec<_> = browser
        .disc_choices()
        .iter()
        .map(|c| (c.number, c.current))
        .collect();
    let d = table.read(cx).delegate();
    let measured = d
        .release_layout
        .intro
        .as_ref()
        .filter(|s| {
            s.width == page.width
                && s.side == side
                && s.scale == scale
                && s.density == density
                && s.font == font
                && Arc::ptr_eq(&s.discs, &d.page_discs)
                && s.membership == browser.membership
                && s.scope == scope
        })
        .map(|s| (s.height, s.side_rest));
    let measure =
        |width: Pixels, art: Option<f32>, window: &mut Window, cx: &mut Context<Browser>| {
            browser
                .release_identity(width, art, window, cx)
                .map_or(px(1.), |mut intro| {
                    intro
                        .layout_as_root(
                            size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                            window,
                            cx,
                        )
                        .height
                })
        };
    // Beside the tracks the identity is its own column: the list starts
    // with its first divider or recording.
    let (height, side_rest) = measured.unwrap_or_else(|| match side {
        Some(side) => (px(0.), measure(side, Some(0.), window, cx)),
        None => (measure(width, None, window, cx), px(0.)),
    });
    let measured = measured.map(|(height, _)| height);
    let (sizes, count) = table.update(cx, |t, _| {
        let pitch_changed = t.delegate().listing_pitch_changes(f32::from(width));
        // Keep the same logical row in view when the introduction or the
        // row pitch changes beneath it.
        let viewport = t
            .delegate_mut()
            .release_layout
            .restore
            .take()
            .or_else(|| (measured.is_none() || pitch_changed).then(|| bookmark(t)));
        let d = t.delegate_mut();
        d.set_listing_width(f32::from(width));
        if measured.is_none() {
            d.release_layout.intro = Some(Introduction {
                width: page.width,
                side,
                scale,
                density,
                font,
                height,
                side_rest,
                discs: d.page_discs.clone(),
                membership: browser.membership.clone(),
                scope,
            });
        }
        let sizes = d.release_sizes(height);
        if let Some(viewport) = viewport {
            apply_viewport(t, &viewport);
        }
        let mut shared = t.vertical_scroll_handle.0.borrow_mut();
        if let Some(request) = shared.deferred_scroll_to_item.take() {
            scroll.scroll_to_item(request.item_index + 1, request.strategy);
        }
        (sizes, t.delegate().len())
    });
    let focus = table.read(cx).focus_handle(cx);
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let outline = materials(cx).focus_line();
    let stacked = side.is_none();
    let list = v_virtual_list(
        cx.entity(),
        "release-contents",
        sizes,
        move |b, items, w, cx| {
            let mut children = Vec::with_capacity(items.len());
            if items.contains(&0) {
                children.push(
                    stacked
                        .then(|| b.release_identity(width, None, w, cx))
                        .flatten()
                        .unwrap_or_else(|| div().into_any_element()),
                );
            }
            // Kit measures the first item separately along the cross axis.
            if items.end <= 1 {
                return children;
            }
            b.table.update(cx, |t, cx| {
                let rows = items.start.saturating_sub(1)
                    ..items.end.saturating_sub(1).min(t.delegate().len());
                t.delegate_mut().visible_rows_changed(rows.clone(), w, cx);
                for row in rows {
                    children.push(release_row(t, row, w, cx));
                }
                if items.contains(&1) && t.delegate().is_empty() {
                    children.push(t.delegate_mut().render_empty(w, cx).into_any_element());
                }
            });
            children
        },
    )
    .track_scroll(&scroll)
    .with_sizing_behavior(ListSizingBehavior::Auto);
    let navigate = |delta: isize, page: bool| {
        let table = table.downgrade();
        move |_: &mut Window, cx: &mut App| {
            let _ = table.update(cx, |t, cx| {
                let d = t.delegate();
                if let Some(last) = d.len().checked_sub(1) {
                    let step = if page {
                        d.visible.len().saturating_sub(1).max(1) as isize
                    } else {
                        1
                    };
                    let at = d.cursor_row(t.selected_row()).map_or(
                        if delta == isize::MAX { last } else { 0 },
                        |i| {
                            i.saturating_add_signed(delta.saturating_mul(step))
                                .min(last)
                        },
                    );
                    t.set_selected_row(at, cx);
                }
            });
        }
    };
    let (up, down, first, last, prev, next) = (
        navigate(-1, false),
        navigate(1, false),
        navigate(isize::MIN, false),
        navigate(isize::MAX, false),
        navigate(-1, true),
        navigate(1, true),
    );
    let recordings = div()
        .id("release-recordings")
        .h_full()
        .w(list_width)
        .pr(px(GUTTER))
        .flex_shrink_0()
        .relative()
        .key_context("DataTable")
        .track_focus(&focus)
        .role(Role::Grid)
        .aria_label("Track list")
        .aria_row_count(count)
        .aria_column_count(1)
        .on_action(move |_: &SelectUp, w, cx| up(w, cx))
        .on_action(move |_: &SelectDown, w, cx| down(w, cx))
        .on_action(move |_: &SelectFirst, w, cx| first(w, cx))
        .on_action(move |_: &SelectLast, w, cx| last(w, cx))
        .on_action(move |_: &SelectPageUp, w, cx| prev(w, cx))
        .on_action(move |_: &SelectPageDown, w, cx| next(w, cx))
        .on_action(cx.listener(|b, _: &Cancel, _, cx| b.cancel_track_selection(cx)))
        .child(list)
        .child(Scrollbar::vertical(&scroll))
        .when(focused, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(outline),
            )
        });
    let Some(side) = side else {
        return recordings.into_any_element();
    };
    let art = side_art(
        f32::from(side),
        f32::from(page.height),
        f32::from(side_rest),
    );
    let identity = browser
        .release_identity(side, Some(art), window, cx)
        .unwrap_or_else(|| div().into_any_element());
    gpui_kit::component::h_flex()
        .size_full()
        .items_start()
        .child(
            div()
                .id("release-identity")
                .w(side)
                .h_full()
                .flex_shrink_0()
                .overflow_y_scroll()
                .child(identity),
        )
        .child(recordings)
        .into_any_element()
}

fn release_row(
    table: &mut TableState<MusicTable>,
    row: usize,
    window: &mut Window,
    cx: &mut Context<TableState<MusicTable>>,
) -> AnyElement {
    let primary = table.selected_row() == Some(row);
    let focused = table.focus_handle(cx).is_focused(window);
    let view = cx.weak_entity();
    let m = *materials(cx);
    let d = table.delegate_mut();
    let key = d.rows.key(row);
    let selected = primary || key.as_ref().is_some_and(|k| d.selection.marked.contains(k));
    let active = d
        .selection
        .cursor
        .as_ref()
        .map_or(primary, |k| Some(k) == key.as_ref());
    let height = d.release_row_height(row);
    let label = d.cell_label(row, 0, cx);
    let content = d
        .header(row)
        .is_none()
        .then(|| d.render_td(row, 0, window, cx).into_any_element());
    let cell = d
        .render_tr(row, window, cx)
        .role(Role::GridCell)
        .aria_column_index(0)
        .aria_selected(selected)
        .when_some(label, |r, label| r.aria_label(label))
        .when(active && focused, |r| r.aria_active_descendant())
        .w_full()
        .h(px(height))
        .relative()
        .when(!selected, |d| d.hover(|d| d.bg(m.hover)))
        .when(primary, |d| d.bg(m.selected))
        .children(content)
        .on_click(cx.listener(move |t, e: &ClickEvent, w, cx| {
            cx.stop_propagation();
            t.focus_handle(cx).focus(w, cx);
            if !(e.modifiers().secondary(cx) || e.modifiers().shift) {
                t.set_selected_row(row, cx);
            }
            if e.click_count() == 2 {
                cx.emit(TableEvent::DoubleClickedRow(row));
            }
        }))
        .context_menu(move |menu, w, cx| {
            let Some(table) = view.upgrade() else {
                return menu;
            };
            table.update(cx, |t, cx| t.delegate_mut().context_menu(row, menu, w, cx))
        });
    div()
        .id(("release-row", stable_element_key(key)))
        .role(Role::Row)
        .aria_row_index(row)
        .aria_selected(selected)
        .w_full()
        .h(px(height))
        .child(cell)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Preference, side_width};
    #[test]
    fn columns_yield_to_the_track_measure_and_restore_the_requested_layout() {
        for scale in [0.92, 1., 1.14] {
            for pref in [Preference::Automatic, Preference::Two] {
                assert!(side_width(600., pref, 500., scale).is_none());
                let side = side_width(1200., pref, 500., scale).unwrap();
                assert!(1200. - side >= super::LISTING_ARTIST_COLUMN * scale + super::GUTTER);
            }
        }
        assert!(side_width(800., Preference::Automatic, 500., 1.).is_none());
        assert!(side_width(800., Preference::Two, 500., 1.).is_some());
        assert!(side_width(2000., Preference::Single, 80., 1.).is_none());
    }
    #[test]
    fn the_artwork_gives_way_so_the_cds_stay_on_a_short_page() {
        use super::side_art;
        // A tall page shows the artwork as wide as the column.
        assert_eq!(side_art(320., 900., 300.), 296.);
        // A short page keeps the names, actions and CDs in view.
        assert_eq!(side_art(320., 420., 300.), 108.);
        assert!(side_art(320., 420., 300.) + 300. + 12. <= 420.);
        // A tiny page keeps a recognizable cover and scrolls the column.
        assert_eq!(side_art(320., 200., 300.), 96.);
    }
}
