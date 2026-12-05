//! Library: built-in destinations, indexed collections, and user playlists.
//! Each opens in the active Music Browser.
//!
//! A folder dragged here from Files is added to the library as a
//! collection: it is indexed where it is, never moved or copied. Tracks
//! dropped on a playlist are added to it as new entries.
use super::{
    Destination, PanelContent, PanelType, Router, Services,
    nav::{ART, DraggedFolder, EDGE, GROUP_GAP, identity_row, nav_row, section_row},
};
use crate::{
    artwork::identity::{self, Editor, Subject},
    audio::Command,
    browser::{Location, ViewChanged},
    catalog::{Catalog, CatalogEvent, PlaylistSource, Targets},
    player::Player,
    store::{PlaylistId, RootId, Scope},
    table::{playlist_target, queue_targets},
    theme::materials,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, Sizable, WindowExt, h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, rc::Rc, sync::Arc};

pub static TYPE: PanelType = PanelType {
    key: "dekzer.library",
    minimum_content: |_| size(168., 104.),
    title: "Library",
    instances: super::Instances::Single,
    home: super::Home::Leading,
    build: |services, record, window, cx| {
        let state: LibraryState = record.state();
        let panel = cx.new(|cx| LibraryPanel::new(services, state, window, cx));
        Rc::new(panel)
    },
};

/// What a Library panel keeps between sessions.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryState {
    #[serde(skip_serializing_if = "is_zero")]
    pub scroll: f32,
    #[serde(skip_serializing_if = "is_false")]
    playlists_first: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    collections: Vec<RootId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    playlists: Vec<PlaylistId>,
    #[serde(skip_serializing_if = "is_false")]
    pub collections_closed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub playlists_closed: bool,
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
fn is_false(v: &bool) -> bool {
    !*v
}

/// A collapsible group of Library rows with an overview of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Collections,
    Playlists,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Group(Section),
    Collection(RootId),
    Playlist(PlaylistId),
}
impl Item {
    fn accepts(self, from: Self) -> bool {
        self != from && std::mem::discriminant(&self) == std::mem::discriminant(&from)
    }
}
#[derive(Clone)]
struct SidebarDrag(Item, SharedString);
impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::nav::chip(self.1.clone(), cx)
    }
}
/// A sidebar order a drop or a move produces.
enum Reorder {
    Groups(bool),
    Collections(Vec<i64>),
    Playlists(Vec<i64>),
}
fn order_by<T>(rows: &mut [T], order: &[i64], id: impl Fn(&T) -> i64) {
    if order.is_empty() {
        return;
    }
    let ranks: std::collections::HashMap<_, _> = order
        .iter()
        .copied()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    rows.sort_by_key(|r| ranks.get(&id(r)).copied().unwrap_or(usize::MAX));
}
/// Moves `from` to the `to` side of `to`, where `after` says which side,
/// and returns the whole order. The insertion line shows the same edge.
fn move_to(
    order: &[i64],
    ids: impl Iterator<Item = i64>,
    from: i64,
    (to, after): (i64, bool),
) -> Vec<i64> {
    let mut ids: Vec<_> = ids.collect();
    order_by(&mut ids, order, |id| *id);
    if from == to {
        return ids;
    }
    if let Some(a) = ids.iter().position(|&id| id == from) {
        let id = ids.remove(a);
        if let Some(b) = ids.iter().position(|&id| id == to) {
            ids.insert(b + usize::from(after), id);
        } else {
            ids.insert(a, id);
        }
    }
    ids
}

/// Rows beyond the viewport, on either side, that resolve artwork before
/// they are scrolled into view.
const OVERSCAN: usize = 8;
/// Before the first layout, artwork resolves for as many rows as a tall
/// sidebar shows.
const FIRST_ROWS: usize = 64;

/// Something saved with the panel changed.
struct LibraryChanged;
impl EventEmitter<LibraryChanged> for LibraryPanel {}

pub struct LibraryPanel {
    catalog: Entity<Catalog>,
    router: Entity<Router>,
    player: Entity<Player>,
    state: LibraryState,
    renaming: Option<(Subject, Entity<InputState>)>,
    /// Where a dragged sidebar item would land: beside this item, and
    /// whether after it. Only a drop that changes the order has one.
    insertion: Option<(Item, bool)>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Follows the active browser, whose view the rows mark.
    browser: Option<Subscription>,
}

impl LibraryPanel {
    fn new(
        services: &Services,
        state: LibraryState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&services.catalog, |_, _, cx| cx.notify())
            .detach();
        if let Some(identities) = identity::authority(cx) {
            cx.observe(&identities, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe_in(&services.catalog, window, |s, _, e, window, cx| {
            if let CatalogEvent::Created(id) = e {
                s.rename(Subject::Playlist(*id), window, cx);
            }
        })
        .detach();
        cx.observe(&services.router, |s: &mut Self, _, cx| {
            s.follow(cx);
            cx.notify();
        })
        .detach();
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.), px(-state.scroll.max(0.))));
        let mut this = Self {
            catalog: services.catalog.clone(),
            router: services.router.clone(),
            player: services.player.clone(),
            state,
            renaming: None,
            insertion: None,
            scroll,
            focus: cx.focus_handle(),
            browser: None,
        };
        this.follow(cx);
        this
    }
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.browser = self
            .router
            .read(cx)
            .active()
            .map(|browser| cx.subscribe(&browser, |_, _, _: &ViewChanged, cx| cx.notify()));
    }
    fn state(&self) -> LibraryState {
        LibraryState {
            scroll: -f32::from(self.scroll.offset().y),
            ..self.state.clone()
        }
    }
    fn closed(&self, section: Section) -> bool {
        match section {
            Section::Collections => self.state.collections_closed,
            Section::Playlists => self.state.playlists_closed,
        }
    }
    /// Expands or collapses a section. It never navigates, so the browser's
    /// destination and playback are unaffected.
    fn set_closed(&mut self, section: Section, closed: bool, cx: &mut Context<Self>) {
        if self.closed(section) == closed {
            return;
        }
        match section {
            Section::Collections => self.state.collections_closed = closed,
            Section::Playlists => self.state.playlists_closed = closed,
        }
        cx.emit(LibraryChanged);
        cx.notify();
    }
    /// The view the active browser shows.
    fn location(&self, cx: &App) -> Option<Location> {
        self.router
            .read(cx)
            .active()
            .map(|b| b.read(cx).location.clone())
    }
    fn open(
        router: &Entity<Router>,
        location: Location,
        new_tab: bool,
        w: &mut Window,
        cx: &mut App,
    ) {
        Router::open(router, Destination::View(location), new_tab, w, cx);
    }
    /// Edits the display name while keeping the catalog identity.
    fn rename(&mut self, id: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = (match id {
            Subject::Playlist(id) => self.catalog.read(cx).playlist(id).map(|p| p.name.clone()),
            Subject::Collection(id) => self
                .catalog
                .read(cx)
                .collection(id)
                .map(|c| c.root.name.clone()),
        }) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.subscribe_in(&input, window, move |s, input, e, window, cx| match e {
            InputEvent::PressEnter { .. } | InputEvent::Blur
                if s.renaming
                    .as_ref()
                    .is_some_and(|(p, editor)| *p == id && editor == input) =>
            {
                let name = input.read(cx).value().to_string();
                s.renaming = None;
                s.catalog.update(cx, |c, cx| match id {
                    Subject::Playlist(id) => c.rename_playlist(id, name, cx),
                    Subject::Collection(id) => c.rename_root(id, name, cx),
                });
                if matches!(e, InputEvent::PressEnter { .. }) {
                    s.focus.focus(window, cx);
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        self.renaming = Some((id, input));
        cx.notify();
    }
    /// The order `from` would take if dropped beside `to`, or `None` when
    /// the drop would leave the order as it is.
    fn reordered(&self, from: Item, (to, after): (Item, bool), cx: &App) -> Option<Reorder> {
        let catalog = self.catalog.read(cx);
        let reorder = match (from, to) {
            // Two groups: the dragged one leads when dropped before the other.
            (Item::Group(from), Item::Group(_)) => {
                Reorder::Groups((from == Section::Playlists) != after)
            }
            (Item::Collection(from), Item::Collection(to)) => Reorder::Collections(move_to(
                &self.state.collections,
                catalog.collections.iter().map(|c| c.root.id),
                from,
                (to, after),
            )),
            (Item::Playlist(from), Item::Playlist(to)) => Reorder::Playlists(move_to(
                &self.state.playlists,
                catalog.playlists.iter().map(|p| p.id),
                from,
                (to, after),
            )),
            _ => return None,
        };
        let unchanged = match &reorder {
            Reorder::Groups(first) => *first == self.state.playlists_first,
            Reorder::Collections(ids) => {
                let mut current: Vec<_> = catalog.collections.iter().map(|c| c.root.id).collect();
                order_by(&mut current, &self.state.collections, |id| *id);
                current == *ids
            }
            Reorder::Playlists(ids) => {
                let mut current: Vec<_> = catalog.playlists.iter().map(|p| p.id).collect();
                order_by(&mut current, &self.state.playlists, |id| *id);
                current == *ids
            }
        };
        (!unchanged).then_some(reorder)
    }

    fn apply(&mut self, reorder: Reorder, cx: &mut Context<Self>) {
        match reorder {
            Reorder::Groups(first) => self.state.playlists_first = first,
            Reorder::Collections(ids) => self.state.collections = ids,
            Reorder::Playlists(ids) => self.state.playlists = ids,
        }
        cx.emit(LibraryChanged);
        cx.notify();
    }

    /// Moves an item one place up or down among its siblings, for the
    /// keyboard and the context menu.
    fn nudge(&mut self, item: Item, down: bool, cx: &mut Context<Self>) {
        let catalog = self.catalog.read(cx);
        let siblings: Vec<Item> = match item {
            Item::Group(_) => return,
            Item::Collection(_) => {
                let mut ids: Vec<_> = catalog.collections.iter().map(|c| c.root.id).collect();
                order_by(&mut ids, &self.state.collections, |id| *id);
                ids.into_iter().map(Item::Collection).collect()
            }
            Item::Playlist(_) => {
                let mut ids: Vec<_> = catalog.playlists.iter().map(|p| p.id).collect();
                order_by(&mut ids, &self.state.playlists, |id| *id);
                ids.into_iter().map(Item::Playlist).collect()
            }
        };
        let Some(at) = siblings.iter().position(|i| *i == item) else {
            return;
        };
        let neighbor = if down {
            siblings.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|i| siblings.get(i))
        };
        if let Some(reorder) = neighbor.and_then(|n| self.reordered(item, (*n, down), cx)) {
            self.apply(reorder, cx);
        }
    }

    /// Whether `item` can move one place up and one place down.
    fn movable(&self, item: Item, cx: &App) -> (bool, bool) {
        let catalog = self.catalog.read(cx);
        let mut ids: Vec<i64> = match item {
            Item::Collection(_) => catalog.collections.iter().map(|c| c.root.id).collect(),
            Item::Playlist(_) => catalog.playlists.iter().map(|p| p.id).collect(),
            Item::Group(_) => return (false, false),
        };
        let (Item::Collection(id) | Item::Playlist(id)) = item else {
            return (false, false);
        };
        match item {
            Item::Collection(_) => order_by(&mut ids, &self.state.collections, |id| *id),
            _ => order_by(&mut ids, &self.state.playlists, |id| *id),
        }
        let at = ids.iter().position(|i| *i == id);
        (
            at.is_some_and(|at| at > 0),
            at.is_some_and(|at| at + 1 < ids.len()),
        )
    }

    /// Move Up and Move Down, the keyboard's way to reorder `item`.
    fn order_items(
        menu: PopupMenu,
        panel: WeakEntity<Self>,
        item: Item,
        (up, down): (bool, bool),
    ) -> PopupMenu {
        let lower = panel.clone();
        menu.item(
            PopupMenuItem::new("Move Up")
                .disabled(!up)
                .on_click(move |_, _, cx| {
                    let _ = panel.update(cx, |p, cx| p.nudge(item, false, cx));
                }),
        )
        .item(
            PopupMenuItem::new("Move Down")
                .disabled(!down)
                .on_click(move |_, _, cx| {
                    let _ = lower.update(cx, |p, cx| p.nudge(item, true, cx));
                }),
        )
    }

    /// Makes a row draggable among its siblings. While a sibling is dragged
    /// over it, the half under the pointer decides whether the item lands
    /// before or after it, and a line on that edge shows where. The line
    /// overlays the boundary, so nothing moves while dragging.
    fn reorderable(
        &self,
        row: Stateful<Div>,
        item: Item,
        label: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let panel = cx.weak_entity();
        let tracker = cx.weak_entity();
        let accent = materials(cx).accent;
        let line = self
            .insertion
            .filter(|(target, _)| *target == item && cx.has_active_drag())
            .map(|(_, after)| {
                div()
                    .absolute()
                    .left(px(2.))
                    .right(px(2.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(accent)
                    .map(|d| {
                        if after {
                            d.bottom(px(-1.))
                        } else {
                            d.top(px(-1.))
                        }
                    })
            });
        row.relative()
            .children(line)
            .on_drag(SidebarDrag(item, label.into()), |drag, _, _, cx| {
                cx.new(|_| drag.clone())
            })
            .on_drag_move::<SidebarDrag>(move |event, _, cx| {
                let bounds = event.bounds;
                let position = event.event.position;
                let from = event.drag(cx).0;
                let over = bounds.contains(&position) && item.accepts(from);
                let after = position.y > bounds.center().y;
                let _ = tracker.update(cx, |p, cx| {
                    let next = if over {
                        p.reordered(from, (item, after), cx).map(|_| (item, after))
                    } else if p.insertion.is_some_and(|(target, _)| target == item) {
                        None
                    } else {
                        return;
                    };
                    if p.insertion != next {
                        p.insertion = next;
                        cx.notify();
                    }
                });
            })
            .on_drop(move |drag: &SidebarDrag, _, cx| {
                if !item.accepts(drag.0) {
                    return;
                }
                cx.stop_propagation();
                let _ = panel.update(cx, |p, cx| {
                    let target = p.insertion.take().filter(|(target, _)| *target == item);
                    if let Some(reorder) = target.and_then(|t| p.reordered(drag.0, t, cx)) {
                        p.apply(reorder, cx);
                    }
                    cx.notify();
                });
            })
    }

    fn name_editor(
        &self,
        subject: Subject,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, input) = self.renaming.as_ref().filter(|(id, _)| *id == subject)?;
        let label = match subject {
            Subject::Playlist(_) => "Playlist name",
            Subject::Collection(_) => "Collection name",
        };
        let art = self.identity(subject, row, window, cx);
        Some(
            h_flex()
                .h(px(crate::theme::metrics().art_row))
                .pl(px(EDGE))
                .pr(px(EDGE - 4.))
                .gap(px(6.))
                .flex_shrink_0()
                .items_center()
                .key_context("LocationBar")
                .on_action(cx.listener(|s, _: &crate::location::CancelEdit, w, cx| {
                    if s.renaming.take().is_some() {
                        s.focus.focus(w, cx);
                        cx.notify();
                    }
                }))
                .child(art.mr(px(4.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).xsmall().aria_label(label)),
                )
                .into_any_element(),
        )
    }

    fn confirm_remove_root(&mut self, id: RootId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.catalog.read(cx).collection(id) else {
            return;
        };
        let name = c.root.name.clone();
        let catalog = self.catalog.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let catalog = catalog.clone();
            alert
                .title(format!("Remove “{name}” from the library?"))
                .description(
                    "Music files stay in their current folder. Favorites, ratings, and \
                     playlist entries are kept and reconnect if you add the folder again.",
                )
                .show_cancel(true)
                .ok_text("Remove from Library")
                .on_ok(move |_, _, cx| {
                    catalog.update(cx, |c, cx| c.remove_root(id, cx));
                    true
                })
        });
    }
    fn library_menu(menu: PopupMenu) -> PopupMenu {
        menu.item(
            PopupMenuItem::new("Add Music Folder…").action(Box::new(crate::shell::AddMusicFolder)),
        )
        .item(PopupMenuItem::new("New Playlist").action(Box::new(crate::shell::NewPlaylist)))
    }
    /// Open in New Tab and Open Beside for a view. Clicking the row or
    /// pressing Enter opens it here.
    fn open_items(menu: PopupMenu, router: Entity<Router>, location: Location) -> PopupMenu {
        Destination::View(location).open_items(menu, router)
    }
    /// A row that opens `location`: in the active browser, or in a new one
    /// with Ctrl.
    fn opens(row: Stateful<Div>, router: &Entity<Router>, location: Location) -> Stateful<Div> {
        let router = router.clone();
        row.on_click(move |e, w, cx| {
            Self::open(
                &router,
                location.clone(),
                e.modifiers().secondary(cx),
                w,
                cx,
            )
        })
    }

    /// A built-in destination: a row that opens `location`, with the same
    /// open actions as every other. Tracks also offers the library's own
    /// commands, as the whole library's entry point.
    fn destination_row(
        &self,
        (id, label): (&'static str, &'static str),
        icon: IconName,
        location: Location,
        selected: bool,
        gap: f32,
        m: &crate::theme::Materials,
    ) -> AnyElement {
        let router = self.router.clone();
        let target = location.clone();
        let library = location == Location::Library(None);
        Self::opens(
            nav_row(id.into(), Icon::new(icon), label.into(), selected, m).mt(px(gap)),
            &self.router,
            location,
        )
        .context_menu(move |menu, _, _| {
            let menu = Self::open_items(menu, router.clone(), target.clone());
            if library {
                Self::library_menu(menu.separator())
            } else {
                menu
            }
        })
        .into_any_element()
    }
    /// Whether row `ix` is in view or close to it. The panel draws every
    /// row, so only these resolve artwork: a long list of playlists must not
    /// crowd the covers a table shows out of the shared cache.
    fn near_view(&self, ix: usize) -> bool {
        if self.scroll.bounds_for_item(0).is_none() {
            return ix < FIRST_ROWS;
        }
        let first = self.scroll.top_item().saturating_sub(OVERSCAN);
        (first..=self.scroll.bottom_item() + OVERSCAN).contains(&ix)
    }
    /// The identity of `subject`, shown by row `ix`, at the sidebar's size.
    fn identity(&self, subject: Subject, ix: usize, window: &mut Window, cx: &mut App) -> Div {
        if self.near_view(ix) {
            identity::tile(subject, ART, window, cx)
        } else {
            identity::placeholder(ART, cx)
        }
    }

    /// Ways to browse the whole library, the listener's own destinations,
    /// collections and playlists, in that order. Spacing alone separates the
    /// first two groups; collections and playlists have headings.
    fn render_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = *materials(cx);
        let location = self.location(cx);
        let mut rows = vec![];
        let destinations = [
            (
                ("tracks", "Tracks"),
                IconName::Music,
                Location::Library(None),
                matches!(
                    location,
                    Some(
                        Location::Library(None)
                            | Location::Album { root: None, .. }
                            | Location::Release { root: None, .. }
                    )
                ),
                0.,
            ),
            (
                ("releases", "Releases"),
                IconName::DiscAlbum,
                Location::Releases,
                location == Some(Location::Releases),
                0.,
            ),
            (
                ("visual-library", "Artwork"),
                IconName::Images,
                Location::artwork(),
                matches!(location, Some(Location::Artwork { .. })),
                0.,
            ),
            (
                ("artists", "Artists"),
                IconName::UserRound,
                Location::Artists,
                matches!(location, Some(Location::Artists | Location::Artist { .. })),
                0.,
            ),
            (
                ("liked", "Favorites"),
                IconName::Heart,
                Location::Liked,
                location == Some(Location::Liked),
                GROUP_GAP,
            ),
            (
                ("recently-played", "Recently Played"),
                IconName::ClockFading,
                Location::RecentlyPlayed,
                location == Some(Location::RecentlyPlayed),
                0.,
            ),
        ];
        for (name, icon, target, selected, gap) in destinations {
            rows.push(self.destination_row(name, icon, target, selected, gap, &m));
        }
        let first = rows.len();
        if self.state.playlists_first {
            rows.extend(self.render_playlists(location.clone(), first, window, cx));
        }
        rows.push(self.section_header(
            (Section::Collections, "Collections", Location::Collections),
            location.as_ref(),
            ("Add Music Folder…", crate::shell::AddMusicFolder),
            cx,
        ));
        let mut collections = if self.state.collections_closed {
            vec![]
        } else {
            self.catalog.read(cx).collections.clone()
        };
        order_by(&mut collections, &self.state.collections, |c| c.root.id);
        for c in collections {
            let id = c.root.id;
            if let Some(edit) = self.name_editor(Subject::Collection(id), rows.len(), window, cx) {
                rows.push(edit);
                continue;
            }
            let path = c.root.path.clone();
            let status = c.status;
            let tip = (!c.online).then(|| format!("{} is not available", path.display()));
            let this = cx.weak_entity();
            let router = self.router.clone();
            let scanning = self.catalog.read(cx).is_scanning(id);
            let selected = match location {
                Some(
                    Location::Library(Some(r))
                    | Location::Album { root: Some(r), .. }
                    | Location::Release { root: Some(r), .. },
                ) => r == id,
                _ => false,
            };
            let view = Location::Library(Some(id));
            // A collection is a folder on disk: one that cannot be reached
            // says so in place of its identity.
            let art = if c.online {
                self.identity(Subject::Collection(id), rows.len(), window, cx)
            } else {
                identity::unavailable(ART, cx)
            };
            let name = c.root.name.clone();
            let row = identity_row(
                ("collection", id as usize).into(),
                art,
                name.clone().into(),
                selected,
                &m,
            )
            .when(!c.online, |d| d.opacity(0.45))
            .when_some(status.filter(|_| scanning), |d, status| {
                d.child(status.activity(("collection-activity", id as usize)))
            })
            .when_some(tip, |d, tip| {
                d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            });
            let row = self.reorderable(row, Item::Collection(id), name.clone(), cx);
            let movable = self.movable(Item::Collection(id), cx);
            let row =
                Self::opens(row, &self.router, view.clone()).context_menu(move |menu, _, _| {
                    let (b, c, rename) = (this.clone(), this.clone(), this.clone());
                    let folder = path.clone();
                    let name = name.clone();
                    let r = router.clone();
                    let menu = Self::open_items(menu, router.clone(), view.clone())
                        .item(
                            PopupMenuItem::new("Browse Folder").on_click(move |_, w, cx| {
                                let destination = Destination::Folder {
                                    path: folder.clone(),
                                    root: None,
                                };
                                Router::open(&r, destination, false, w, cx)
                            }),
                        )
                        .item(PopupMenuItem::new("Rename").on_click(move |_, w, cx| {
                            let _ =
                                rename.update(cx, |s, cx| s.rename(Subject::Collection(id), w, cx));
                        }));
                    let menu = Self::order_items(menu, b.clone(), Item::Collection(id), movable)
                        .separator()
                        .item(PopupMenuItem::new("Appearance…").on_click(move |_, w, cx| {
                            Editor::open(Subject::Collection(id), name.clone().into(), w, cx)
                        }))
                        .item(PopupMenuItem::new("Rescan").disabled(scanning).on_click(
                            move |_, _, cx| {
                                let _ = b.update(cx, |s, cx| {
                                    s.catalog.update(cx, |c, cx| c.rescan(id, cx))
                                });
                            },
                        ))
                        .item(PopupMenuItem::new("Remove from Library…").on_click(
                            move |_, w, cx| {
                                let _ = c.update(cx, |s, cx| s.confirm_remove_root(id, w, cx));
                            },
                        ))
                        .separator();
                    Self::library_menu(menu)
                });
            rows.push(row.into_any_element());
        }
        if !self.state.playlists_first {
            rows.extend(self.render_playlists(location, rows.len(), window, cx));
        }
        rows
    }
    /// A section heading: its chevron collapses the section, the heading
    /// opens its overview, and the plus at the right adds a folder or playlist.
    fn section_header<A: Action + Clone>(
        &self,
        (section, title, location): (Section, &'static str, Location),
        current: Option<&Location>,
        (add_label, action): (&'static str, A),
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = current == Some(&location);
        let open = !self.closed(section);
        let m = *materials(cx);
        let browse = self.router.clone();
        let menu_action = action.clone();
        let (toggle, keys) = (cx.weak_entity(), cx.weak_entity());
        let add = crate::row_icon_button::new("add", add_label, IconName::Plus, true, cx)
            .aria_description(add_label)
            .tooltip(move |w, cx| Tooltip::new(add_label).build(w, cx))
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                w.dispatch_action(Box::new(action.clone()), cx);
            });
        self.reorderable(
            section_row(
                title.into(),
                title.into(),
                open,
                selected,
                &m,
                move |_, cx| {
                    let _ = toggle.update(cx, |s, cx| s.set_closed(section, open, cx));
                },
                add,
            ),
            Item::Group(section),
            title.to_owned(),
            cx,
        )
        .mt(px(crate::theme::metrics().section))
        .on_click(move |e, w, cx| {
            Self::open(
                &browse,
                location.clone(),
                e.modifiers().secondary(cx),
                w,
                cx,
            )
        })
        // Left collapses and Right expands, as in the Files tree.
        .on_key_down(move |e, _, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let closed = match e.keystroke.key.as_str() {
                "left" => true,
                "right" => false,
                _ => return,
            };
            let _ = keys.update(cx, |s, cx| s.set_closed(section, closed, cx));
            cx.stop_propagation();
        })
        .context_menu(move |menu, _, _| {
            menu.item(PopupMenuItem::new(add_label).action(Box::new(menu_action.clone())))
        })
        .into_any_element()
    }

    /// The Playlists heading and its rows, the first being row `first`.
    fn render_playlists(
        &self,
        location: Option<Location>,
        first: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let m = *materials(cx);
        let mut playlists = self.catalog.read(cx).playlists.clone();
        order_by(&mut playlists, &self.state.playlists, |p| p.id);
        let mut rows = vec![self.section_header(
            (Section::Playlists, "Playlists", Location::Playlists),
            location.as_ref(),
            ("New Playlist", crate::shell::NewPlaylist),
            cx,
        )];
        if self.state.playlists_closed {
            return rows;
        }
        for p in playlists {
            let id = p.id;
            let selected = location == Some(Location::Playlist(id));
            if let Some(edit) =
                self.name_editor(Subject::Playlist(id), first + rows.len(), window, cx)
            {
                rows.push(edit);
                continue;
            }
            let row = identity_row(
                ("playlist", id as usize).into(),
                self.identity(Subject::Playlist(id), first + rows.len(), window, cx),
                p.name.clone().into(),
                selected,
                &m,
            );
            let (player, catalog, router) = (
                self.player.clone(),
                self.catalog.clone(),
                self.router.clone(),
            );
            let this = cx.weak_entity();
            let name = p.name.clone();
            let row = self.reorderable(row, Item::Playlist(id), name.clone(), cx);
            let movable = self.movable(Item::Playlist(id), cx);
            rows.push(
                playlist_target(
                    Self::opens(row, &self.router, Location::Playlist(id)),
                    id,
                    p.name.clone().into(),
                    catalog.clone(),
                    cx,
                )
                .context_menu(move |menu, w, cx| {
                    let menu =
                        Self::open_items(menu, router.clone(), Location::Playlist(id)).separator();
                    let this = this.clone();
                    let menu = playlist_playback(menu, id, catalog.clone(), player.clone())
                        .separator()
                        .item(PopupMenuItem::new("Rename").on_click({
                            let this = this.clone();
                            move |_, w, cx| {
                                let _ =
                                    this.update(cx, |s, cx| s.rename(Subject::Playlist(id), w, cx));
                            }
                        }));
                    let menu = Self::order_items(menu, this, Item::Playlist(id), movable);
                    playlist_editing(menu, &name, id, catalog.clone(), w, cx)
                })
                .into_any_element(),
            );
        }
        rows
    }
}

/// Play the whole playlist in its own order, play it next, or queue it.
pub(crate) fn playlist_playback(
    menu: PopupMenu,
    id: PlaylistId,
    catalog: Entity<Catalog>,
    player: Entity<Player>,
) -> PopupMenu {
    let play = move |next: Option<bool>, cx: &mut App| {
        let catalog_ = catalog.clone();
        let player = player.clone();
        let Some(store) = catalog_.read(cx).handle() else {
            return;
        };
        let Some(next) = next else {
            play_playlist(&catalog_, &player, id, cx);
            return;
        };
        let keys = store.call(move |s| {
            Ok(s.entries(id)?
                .into_iter()
                .map(|(e, _)| e)
                .collect::<Vec<_>>())
        });
        cx.spawn(async move |cx| {
            let Ok(keys) = keys.await else { return };
            cx.update(|cx| {
                let targets = Targets::Keys(Scope::Playlist(id), keys);
                let command = if next {
                    Command::PlayNext
                } else {
                    Command::Enqueue
                };
                queue_targets(&catalog_, &player, targets, command, cx);
            });
        })
        .detach();
    };
    let play = Arc::new(play);
    let (p1, p2, p3) = (play.clone(), play.clone(), play);
    menu.item(PopupMenuItem::new("Play").on_click(move |_, _, cx| p1(None, cx)))
        .item(PopupMenuItem::new("Play Next").on_click(move |_, _, cx| p2(Some(true), cx)))
        .item(PopupMenuItem::new("Add to Queue").on_click(move |_, _, cx| p3(Some(false), cx)))
}

/// Plays a whole playlist from its first entry, in its own order, whatever
/// a browser shows of it.
pub(crate) fn play_playlist(
    catalog: &Entity<Catalog>,
    player: &Entity<Player>,
    id: PlaylistId,
    cx: &mut App,
) {
    crate::table::play_library(
        catalog,
        player,
        crate::catalog::ListeningList::Playlist(id),
        None,
        Command::Play,
        cx,
    );
}

/// The same destinations serve selected recordings, complete programs and playlists.
pub(crate) fn playlist_destinations(
    mut menu: PopupMenu,
    catalog: &Entity<Catalog>,
    source: PlaylistSource,
    suggested: String,
    cx: &App,
) -> PopupMenu {
    let source = Arc::new(source);
    if !matches!(source.as_ref(), PlaylistSource::Playlist(_)) {
        let destination = catalog.clone();
        let selection = source.clone();
        menu = menu.item(
            PopupMenuItem::new("New Playlist…").on_click(move |_, _, cx| {
                destination.update(cx, |c, cx| {
                    c.create_playlist((*selection).clone(), suggested.clone(), cx)
                });
            }),
        );
        if catalog
            .read(cx)
            .playlists
            .iter()
            .any(|p| source.can_append_to(p.id))
        {
            menu = menu.separator();
        }
    }
    for playlist in &catalog.read(cx).playlists {
        let id = playlist.id;
        if !source.can_append_to(id) {
            continue;
        }
        let (source, catalog) = (source.clone(), catalog.clone());
        menu = menu.item(
            PopupMenuItem::new(playlist.name.clone()).on_click(move |_, _, cx| {
                catalog.update(cx, |c, cx| c.add_to_playlist(id, (*source).clone(), cx));
            }),
        );
    }
    menu.max_h(px(360.)).scrollable(true)
}

/// Change the cover of, duplicate or delete a playlist.
pub(crate) fn playlist_editing(
    menu: PopupMenu,
    name: &str,
    id: PlaylistId,
    catalog: Entity<Catalog>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let source = PlaylistSource::Playlist(id);
    let can_append = catalog.read(cx).playlist(id).is_some_and(|p| p.entries > 0)
        && catalog
            .read(cx)
            .playlists
            .iter()
            .any(|p| source.can_append_to(p.id));
    let menu = menu.when(can_append, |menu| {
        let destinations = PopupMenu::build(window, cx, |m, _, cx| {
            playlist_destinations(m, &catalog, source, String::new(), cx)
        });
        menu.item(PopupMenuItem::submenu(
            "Add to Another Playlist",
            destinations,
        ))
    });
    let name: SharedString = name.to_owned().into();
    let duplicate = catalog.clone();
    menu.item(
        PopupMenuItem::new("Appearance…")
            .on_click(move |_, w, cx| Editor::open(Subject::Playlist(id), name.clone(), w, cx)),
    )
    .item(
        PopupMenuItem::new("Duplicate")
            .on_click(move |_, _, cx| duplicate.update(cx, |c, cx| c.duplicate_playlist(id, cx))),
    )
    .separator()
    .item(
        PopupMenuItem::new("Delete Playlist…")
            .on_click(move |_, w, cx| confirm_delete_playlist(&catalog, id, w, cx)),
    )
}

/// Asks before deleting a playlist. Music files are never changed.
pub(crate) fn confirm_delete_playlist(
    catalog: &Entity<Catalog>,
    id: PlaylistId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(p) = catalog.read(cx).playlist(id).cloned() else {
        return;
    };
    let catalog = catalog.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let catalog = catalog.clone();
        alert
            .title(format!("Delete “{}”?", p.name))
            .description(match p.entries {
                0 => "The playlist is empty. Your music files are not changed.".to_string(),
                1 => "Its one entry will be removed. Your music files are not changed.".into(),
                n => format!("Its {n} entries will be removed. Your music files are not changed."),
            })
            .show_cancel(true)
            .ok_text("Delete Playlist")
            .on_ok(move |_, _, cx| {
                catalog.update(cx, |c, cx| c.delete_playlist(id, cx));
                true
            })
    });
}

/// Adds a folder to the library where it is.
fn add_folder(catalog: &Entity<Catalog>, path: PathBuf, cx: &mut App) {
    catalog.update(cx, |c, cx| c.add_root(path, cx));
}

impl Render for LibraryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let catalog = self.catalog.clone();
        let rows = self.render_rows(window, cx);
        v_flex()
            .id("library-panel")
            .group("library-panel")
            .key_context("Library")
            .track_focus(&self.focus)
            .size_full()
            .bg(m.canvas)
            // A folder from Files, anywhere over the panel, joins the library.
            .drag_over::<DraggedFolder>(move |d, _, _, _| d.bg(m.accent.opacity(0.06)))
            .on_drop(move |d: &DraggedFolder, _, cx| add_folder(&catalog, d.path.clone(), cx))
            .context_menu(|menu, _, _| Self::library_menu(menu))
            .child(
                v_flex()
                    .id("library")
                    .flex_1()
                    .min_h_0()
                    .pt(px(6.))
                    .pb(px(12.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
            .child(
                // Says what a folder dropped here will do, only while one is
                // dragged over the panel.
                h_flex()
                    .hidden()
                    .group_drag_over::<DraggedFolder>("library-panel", |s| s.flex())
                    .flex_shrink_0()
                    .h(px(34.))
                    .mx(px(8.))
                    .mb(px(8.))
                    .px(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(m.accent.opacity(0.5))
                    .text_size(px(12.5))
                    .text_color(m.text)
                    .child(
                        Icon::new(IconName::FolderPlus)
                            .size(px(14.))
                            .text_color(m.accent),
                    )
                    .child("Add folder to Library"),
            )
    }
}

impl PanelContent for Entity<LibraryPanel> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).state()).unwrap_or_default()
    }
    fn watch(&self, cx: &mut Context<super::Panel>) -> Vec<Subscription> {
        vec![cx.subscribe(self, |_, _, _: &LibraryChanged, cx| {
            cx.emit(super::PanelRequest::Changed)
        })]
    }
    fn accepts_folder(&self) -> bool {
        true
    }
    fn drop_folder(&self, path: PathBuf, cx: &mut App) {
        let catalog = self.read(cx).catalog.clone();
        add_folder(&catalog, path, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::LibraryState;
    use crate::{catalog::Targets, store::Scope};

    #[test]
    fn sections_restore_their_disclosure_independently_with_the_scroll_position() {
        // Workspaces saved before Collections could collapse keep Playlists'.
        let state: LibraryState = serde_json::from_value(serde_json::json!({
            "playlists_closed": true, "scroll": 114.
        }))
        .unwrap();
        assert!(state.playlists_closed && !state.collections_closed);
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::json!({"scroll": 114., "playlists_closed": true})
        );
        let state: LibraryState =
            serde_json::from_value(serde_json::json!({"collections_closed": true})).unwrap();
        assert!(state.collections_closed && !state.playlists_closed);
        assert_eq!(
            serde_json::to_value(LibraryState::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn saved_sidebar_order_survives_additions_and_deletions() {
        let ids = super::move_to(&[4, 2, 1], [1, 2, 3].into_iter(), 3, (2, false));
        assert_eq!(ids, [3, 2, 1]);
        // The edge the insertion line shows is where the item lands, in
        // either direction.
        let moved = |from, to| super::move_to(&[], [1, 2, 3].into_iter(), from, to);
        assert_eq!(moved(1, (2, true)), [2, 1, 3]);
        assert_eq!(moved(1, (2, false)), [1, 2, 3]);
        assert_eq!(moved(3, (1, false)), [3, 1, 2]);
        assert_eq!(moved(3, (2, true)), [1, 2, 3]);
        assert_eq!(moved(1, (3, true)), [2, 3, 1]);
        let state = LibraryState {
            collections: ids,
            playlists_first: true,
            ..Default::default()
        };
        let restored: LibraryState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        let mut current = [1, 2, 3, 7];
        super::order_by(&mut current, &restored.collections, |id| *id);
        assert!(restored.playlists_first);
        assert_eq!(current, [3, 2, 1, 7]);
    }

    #[test]
    fn a_playlist_takes_tracks_and_other_playlists_entries_but_not_its_own() {
        assert!(Targets::Keys(Scope::Library(None), vec![1, 2]).can_copy_to(7));
        assert!(Targets::Keys(Scope::Playlist(3), vec![1, 1]).can_copy_to(7));
        assert!(Targets::Keys(Scope::Liked, vec![4]).can_copy_to(7));
        assert!(!Targets::Keys(Scope::Playlist(7), vec![1]).can_copy_to(7));
        assert!(!Targets::Tracks(vec![]).can_copy_to(7));
    }
}
