pub(crate) mod artwork_library;
mod breadcrumb;
mod navigation;
mod sequential;
mod tree;
use crate::{
    catalog::{Catalog, CatalogEvent},
    collection::{Disc, DiscId, Discs, Membership, Page, Shelf, ShelfLink, ViewMode, ViewPrefs},
    discovery::Scanner,
    folders::{Folders, TreeReveal},
    library::{self, Track, TrackList},
    player::{Player, PlayerEvent},
    store::{PlaylistId, RootId, Scope, Term, Ticket},
    table::{
        ContextKind, Field, Grouping, Layouts, MusicTable, RowKey, Sections, reselect,
        scroll_to_top, set_rows_in_place,
    },
};
pub(crate) use breadcrumb::{BreadcrumbChoice, BreadcrumbChoices};
use gpui_kit::{
    component::{
        WindowExt,
        input::{InputEvent, InputState},
        table::{ColumnSort, TableEvent, TableState},
    },
    prelude::*,
    *,
};
pub use navigation::continue_cd;
use navigation::{Arrival, History, Pending};
pub(crate) use navigation::{Route, SavedVisit};
pub(crate) use sequential::SequenceKind;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tree::TreeTable;
pub(crate) use tree::{Expansion, TreeId};

/// A folder that has not listed anything by then says it is opening, rather
/// than flashing that message for every folder.
const OPENING_NOTICE: Duration = Duration::from_millis(250);

const HISTORY: usize = 100;

/// What the Recordings panel shows: a folder on disk, read as it is, or a
/// view of the persistent library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Location {
    Folder(PathBuf),
    /// One registered collection, or all of them.
    Library(Option<RootId>),
    Album {
        root: Option<RootId>,
        id: crate::store::AlbumId,
        title: String,
    },
    /// Every disc of an indexed release, identified by its first disc.
    Release {
        root: Option<RootId>,
        id: crate::store::AlbumId,
        title: String,
    },
    Liked,
    RecentlyPlayed,
    Playlist(PlaylistId),
    Collections,
    Playlists,
    /// Every artist of the library.
    Artists,
    /// One artist: the tracks it performs and the releases it appears on.
    Artist {
        id: crate::store::ArtistId,
        name: String,
    },
    Artwork {
        root: Option<RootId>,
        release: Option<(crate::store::AlbumId, String)>,
    },
    /// Every release of the library.
    Releases,
}
impl Location {
    pub fn artwork() -> Self {
        Self::Artwork {
            root: None,
            release: None,
        }
    }
    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Folder(_))
    }
    /// A list of other destinations rather than of music.
    pub fn is_directory(&self) -> bool {
        matches!(self, Self::Collections | Self::Playlists | Self::Artists)
    }
    /// How this destination can be shown, its default first. What a
    /// destination holds and how it is shown are separate: Releases always
    /// lists releases, while a collection or an artist can be shown as
    /// tracks or as releases, and only folders and collections as a tree.
    pub fn presentations(&self) -> &'static [ViewMode] {
        match self {
            Self::Folder(_) | Self::Library(_) => {
                &[ViewMode::Tracks, ViewMode::Albums, ViewMode::Tree]
            }
            Self::Artist { .. } => &[ViewMode::Tracks, ViewMode::Albums],
            Self::Releases => &[ViewMode::Albums],
            _ => &[],
        }
    }
    fn presentation(&self, mode: ViewMode) -> Option<ViewMode> {
        let choices = self.presentations();
        choices
            .contains(&mode)
            .then_some(mode)
            .or_else(|| choices.first().copied())
    }
    fn unavailable(&self, catalog: &Catalog) -> Option<&'static str> {
        if !catalog.loaded {
            return None;
        }
        match *self {
            Self::Library(Some(r))
            | Self::Album { root: Some(r), .. }
            | Self::Release { root: Some(r), .. }
                if catalog.collection(r).is_none() =>
            {
                Some("This collection is no longer in the Library.")
            }
            Self::Playlist(p) if catalog.playlist(p).is_none() => {
                Some("This playlist was removed.")
            }
            _ => None,
        }
    }
}

/// What to do with a file once its folder is open.
#[derive(Clone)]
pub enum Reveal {
    Play(PathBuf, u64),
    Select(PathBuf),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Destination {
    Current(Option<crate::queue::PlaylistOccurrence>),
    Library,
    Files,
    Playlist(crate::queue::PlaylistOccurrence),
}

pub struct ViewChanged;
impl EventEmitter<ViewChanged> for Browser {}

pub struct Browser {
    /// The current folder, or the last one while a library view is shown.
    pub path: PathBuf,
    pub location: Location,
    pub folder_count: usize,
    pub notice: Option<String>,
    /// Discovery of the open folder is running.
    pub busy: bool,
    /// Times navigation to listed rows while the playback trace records.
    pub(crate) navigation_trace: crate::diagnostics::NavigationTrace,
    /// It has run long enough to say so.
    pub slow: bool,
    /// The open folder is shown with its subfolders, as a collection.
    pub subfolders: bool,
    pub folders: Entity<Folders>,
    pub table: Entity<TableState<MusicTable>>,
    pub(crate) release_scroll: gpui_kit::component::VirtualListScrollHandle,
    pub filter_open: bool,
    pub search: Entity<InputState>,
    pub catalog: Entity<Catalog>,
    /// The Place the open folder is shown under in Files, when one was chosen.
    pub tree_root: Option<PathBuf>,
    /// The browser that receives navigation from Library and Files.
    pub(crate) active: bool,
    history: History,
    shelf_origin: Option<navigation::ShelfOrigin>,
    pending: Option<Pending>,
    folder_child: Option<PathBuf>,
    window: AnyWindowHandle,
    navigation: u64,
    intent: Ticket,
    programs: Arc<[Arc<Disc>]>,
    folder_sequence: Arc<sequential::Sequence>,
    folder_traversal: sequential::FolderTraversal,
    indexed_sequence: sequential::IndexedSequence,
    folder_ready: bool,
    explicit_file: Option<PathBuf>,
    raw: Vec<Option<Arc<Track>>>,
    pub prefs: ViewPrefs,
    pub discs: Entity<TableState<Discs>>,
    pub(crate) tree: Entity<TableState<TreeTable>>,
    /// A CD or release page of the open folder's collection.
    pub page: Option<Page>,
    /// The release of the CD page shown, folder or indexed.
    pub membership: Option<Arc<Membership>>,
    /// A short pane shows a playlist's header in a single line.
    pub(crate) compact_playlist_header: bool,
    membership_pending: bool,
    pub count: usize,
    pub duration: Option<f64>,
    unreadable: Arc<std::collections::HashSet<PathBuf>>,
    equivalent_sheets: std::collections::HashMap<PathBuf, PathBuf>,
    scanner: Scanner,
    task: Option<Task<()>>,
    selected: Option<RowKey>,
    generation: u64,
    query: String,
    albums: Ticket,
    shelf_loading: bool,
    /// The path editor Ctrl+L opens in this browser's header.
    pub address: Option<WeakEntity<crate::location::LocationBar>>,
    /// The dock panel showing this browser, whose commands its header offers.
    pub pane: Option<WeakEntity<crate::panels::Panel>>,
    /// Where the browser asks for other panels, such as an Artwork panel.
    pub(crate) router: Option<Entity<crate::panels::Router>>,
    /// The page's artwork, shown in place of its tracks.
    pub(crate) artwork: Option<Artwork>,
    pub(crate) visual_library: Option<Entity<artwork_library::ArtworkLibrary>>,
    /// How this browser's artwork reader presents a release, kept across
    /// the pages it opens on.
    pub(crate) reader: crate::panels::artwork::Preferences,
    pub(crate) presented: bool,
}

/// A release page's artwork reader, and the image to show once the page's
/// discs are known.
pub(crate) struct Artwork {
    pub viewer: Entity<crate::panels::artwork::ArtworkViewer>,
    pub path: Option<PathBuf>,
    _events: Subscription,
}
pub fn music_home() -> PathBuf {
    crate::places::known_path(crate::places::Known::Music)
        .or_else(|| crate::places::known_path(crate::places::Known::Home))
        .unwrap_or_else(|| PathBuf::from("."))
}
impl Browser {
    /// Empties the filter, shows every row again and returns to the table.
    pub fn dismiss_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.begin_navigation(cx);
            self.clear_search(window, cx);
            self.filter(cx);
        }
        self.set_filter_open(false, window, cx);
    }
    pub fn set_filter_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_open != open {
            self.filter_open = open;
            cx.emit(ViewChanged);
        }
        if open {
            self.search.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        } else {
            self.list_focus(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub fn new(
        player: Entity<Player>,
        catalog: Entity<Catalog>,
        folders: Entity<Folders>,
        columns: Layouts,
        prefs: ViewPrefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let shelf_layout = columns.shelf.clone();
        let artist_layout = columns.artists.clone();
        let table = cx.new(|cx| {
            let mut table = crate::table::managed_table(
                MusicTable::new(player.clone(), catalog.clone(), columns, this.clone()),
                window,
                cx,
            )
            .select_on_modifier_click(false);
            MusicTable::bind_focus(&mut table, window, cx);
            table
        });
        let release_scroll = table
            .read(cx)
            .vertical_scroll_handle
            .0
            .borrow()
            .base_handle
            .clone()
            .into();
        cx.observe(&table, |_, table, cx| {
            if table.read(cx).delegate().is_listing() {
                cx.notify();
            }
        })
        .detach();
        let discs = cx.new(|cx| {
            let discs = Discs::new(this.clone(), table.downgrade(), shelf_layout, artist_layout);
            crate::table::managed_table(discs, window, cx)
        });
        cx.subscribe_in(
            &discs,
            window,
            |b: &mut Self, _, event, window, cx| match event {
                TableEvent::DoubleClickedRow(i) => b.show_disc(*i, window, cx),
                TableEvent::SelectRow(_)
                | TableEvent::ClearSelection
                | TableEvent::MoveColumn(_, _) => cx.emit(ViewChanged),
                _ => {}
            },
        )
        .detach();
        let tree = cx.new(|cx| {
            crate::table::managed_table(
                TreeTable::new(this.clone(), catalog.clone(), player.clone()),
                window,
                cx,
            )
        });
        cx.subscribe_in(&tree, window, |b: &mut Self, _, event, w, cx| match event {
            TableEvent::SelectRow(row) => {
                b.tree.update(cx, |t, _| {
                    if t.selected_row() == Some(*row) {
                        t.delegate_mut().on_selection(*row);
                    }
                });
                cx.emit(ViewChanged);
            }
            TableEvent::DoubleClickedRow(row) => b.activate_tree(*row, w, cx),
            TableEvent::MoveColumn(_, _) => cx.emit(ViewChanged),
            _ => {}
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        cx.subscribe(&player, |b: &mut Self, _, ev, cx| {
            // Only the active browser starts playback from its selection.
            if matches!(ev, PlayerEvent::PlaySelection) && !b.active {
                return;
            }
            if matches!(ev, PlayerEvent::TrackChanged) {
                b.table.update(cx, |t, cx| {
                    t.delegate_mut().update_playing_folder_release(cx)
                });
            }
            if b.listing_tree() {
                match ev {
                    PlayerEvent::PlaySelection => b.play_tree_selection(cx),
                    PlayerEvent::TrackChanged | PlayerEvent::StateChanged => {
                        b.tree.update(cx, |_, cx| cx.notify())
                    }
                    _ => {}
                }
                return;
            }
            if matches!(ev, PlayerEvent::TrackChanged | PlayerEvent::StateChanged)
                && b.listing_discs()
            {
                b.discs.update(cx, |_, cx| cx.notify());
            }
            b.table.update(cx, |t, cx| match ev {
                PlayerEvent::TrackChanged | PlayerEvent::StateChanged => cx.notify(),
                PlayerEvent::PlaySelection => t.delegate().play(
                    t.delegate()
                        .cursor_row(t.selected_row())
                        .unwrap_or_else(|| t.delegate().first_track()),
                    cx,
                ),
                _ => {}
            })
        })
        .detach();
        cx.subscribe(&search, |s: &mut Self, e, ev, cx| {
            // An empty filter folds back into its button when left.
            if matches!(ev, InputEvent::Blur) {
                if s.filter_open && e.read(cx).value().is_empty() {
                    s.filter_open = false;
                    cx.emit(ViewChanged);
                }
                cx.notify();
                return;
            }
            if matches!(ev, InputEvent::Change) {
                cx.emit(ViewChanged);
                let query = e.read(cx).value().trim().to_lowercase();
                if s.query == query {
                    return;
                }
                s.cancel_pending(cx);
                s.query = query;
                s.filter(cx);
                cx.notify();
            }
        })
        .detach();
        // Table key bindings can consume these before a raw key handler runs.
        cx.observe_keystrokes(|b, event, window, cx| {
            let key = &event.keystroke;
            if !key.modifiers.alt
                && matches!(
                    key.key.as_str(),
                    "up" | "down" | "pageup" | "pagedown" | "home" | "end" | "enter" | "escape"
                )
                && b.list_focus(cx).contains_focused(window, cx)
            {
                b.cancel_context_for_input(cx);
            }
        })
        .detach();
        cx.subscribe_in(
            &table,
            window,
            |b: &mut Self, t, event, w, cx| match event {
                TableEvent::SelectRow(i) => {
                    let keyboard = w.last_input_was_keyboard();
                    let previous = b.selected.clone();
                    if t.update(cx, |t, cx| {
                        MusicTable::select_heading_as_one(t, *i, previous.as_ref(), keyboard, cx)
                    }) {
                        return;
                    }
                    b.selected = t.read(cx).delegate().selected_key(*i);
                    t.update(cx, |t, cx| {
                        t.delegate_mut().clear_marks();
                        t.delegate_mut().set_primary(b.selected.clone());
                        cx.notify();
                    });
                    cx.emit(ViewChanged);
                }
                TableEvent::ClearSelection => {
                    t.update(cx, |t, _| t.delegate_mut().set_primary(None));
                    if t.read(cx).delegate().has_selection_cursor() {
                        b.selected = None;
                    }
                    cx.emit(ViewChanged);
                }
                TableEvent::DoubleClickedRow(i) => b.activate(*i, w, cx),
                TableEvent::MoveColumn(_, _) => cx.emit(ViewChanged),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &catalog,
            window,
            |b: &mut Self, _, event, window, cx| match event {
                CatalogEvent::PlayingDisc { .. } => {
                    b.table.update(cx, |_, cx| cx.notify());
                    if b.listing_discs() {
                        b.discs.update(cx, |_, cx| cx.notify());
                    } else if b.listing_tree() {
                        b.tree.update(cx, |_, cx| cx.notify());
                    }
                }
                CatalogEvent::Content => b.library_changed(cx),
                CatalogEvent::ArtworkChanged => {
                    if matches!(b.location, Location::Artwork { .. }) {
                        b.open_visual_library(cx);
                    }
                    b.table.update(cx, |_, cx| cx.notify());
                    b.discs.update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
                CatalogEvent::PlaylistChanged { id, entries } => {
                    if b.location == Location::Playlists {
                        b.filter(cx);
                    } else if b.location == Location::Playlist(*id) {
                        if let Some(notice) = b.location.unavailable(b.catalog.read(cx)) {
                            b.notice = Some(notice.into());
                            b.library_changed(cx);
                        } else if let Some(change) = entries {
                            b.table.update(cx, |t, cx| {
                                t.delegate_mut().playlist_entries_changed(*id, change, cx);
                            });
                        }
                        cx.notify();
                    }
                }
                CatalogEvent::Marks(changes) => b.marks_changed(changes, cx),
                CatalogEvent::Listening(changes) => {
                    let order = changes.is_empty() || changes.iter().any(|change| change.order);
                    b.table
                        .update(cx, |t, cx| MusicTable::listening_changed(t, order, cx));
                }
                CatalogEvent::SourcesMoved(folders) => {
                    if b.location.is_folder()
                        && folders.iter().any(|folder| {
                            crate::store::path_key(folder) == crate::store::path_key(&b.path)
                                || b.subfolders && crate::library::within(folder, &b.path)
                        })
                    {
                        b.reload(window, cx);
                    }
                }
                CatalogEvent::Structure(root) => {
                    if matches!(b.location, Location::Library(None))
                        || b.library_root() == Some(*root)
                    {
                        b.invalidate_tree(cx);
                    }
                    b.refresh_indexed_sequence(*root, cx);
                    b.refresh_folder_traversal(cx);
                }
                CatalogEvent::Changed => {
                    if b.listing_tree() && matches!(b.location, Location::Library(_)) {
                        b.refresh_tree(cx);
                    }
                    if let Some(notice) = b.location.unavailable(b.catalog.read(cx)) {
                        b.notice = Some(notice.into());
                        b.finish_listing(cx);
                    } else if b.location.is_directory() {
                        b.filter(cx);
                    }
                    b.refresh_folder_traversal(cx);
                    cx.notify();
                }
                CatalogEvent::Notice(_)
                    if b.location.is_directory() && !b.catalog.read(cx).loaded =>
                {
                    b.notice = Some("The Library is unavailable.".into());
                    b.finish_listing(cx);
                }
                _ => {}
            },
        )
        .detach();
        // Identities, and the artwork and contents they summarize, are drawn
        // by the playlist header and the Playlists and Collections lists.
        let shows_identities = |b: &mut Self, cx: &mut Context<Self>| {
            if matches!(
                b.location,
                Location::Playlists | Location::Collections | Location::Playlist(_)
            ) {
                b.discs.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        };
        cx.observe(&catalog, move |b, _, cx| shows_identities(b, cx))
            .detach();
        if let Some(identities) = crate::artwork::identity::authority(cx) {
            cx.observe(&identities, move |b, _, cx| shows_identities(b, cx))
                .detach();
        }
        Self {
            path: PathBuf::new(),
            location: Location::Folder(PathBuf::new()),
            folders,
            table,
            release_scroll,
            filter_open: false,
            search,
            catalog,
            tree_root: None,
            navigation_trace: Default::default(),
            active: false,
            folder_ready: false,
            explicit_file: None,
            raw: vec![],
            prefs,
            discs,
            tree,
            page: None,
            membership: None,
            compact_playlist_header: false,
            membership_pending: false,
            count: 0,
            duration: None,
            unreadable: Default::default(),
            equivalent_sheets: Default::default(),
            scanner: Scanner::new(),
            task: None,
            selected: None,
            generation: Default::default(),
            query: String::new(),
            programs: Arc::default(),
            folder_sequence: Default::default(),
            folder_traversal: Default::default(),
            indexed_sequence: Default::default(),
            history: History::default(),
            shelf_origin: None,
            pending: None,
            folder_child: None,
            window: window.window_handle(),
            navigation: 0,
            intent: Ticket::default(),
            notice: None,
            busy: false,
            slow: false,
            subfolders: false,
            folder_count: 0,
            albums: Ticket::default(),
            shelf_loading: false,
            address: None,
            pane: None,
            router: None,
            artwork: None,
            visual_library: None,
            reader: Default::default(),
            presented: false,
        }
    }
    pub(crate) fn navigation_ticket(&self) -> Ticket {
        self.intent.clone()
    }
    pub fn navigation_is_current(&self, revision: u64) -> bool {
        self.intent.is_current(revision)
    }
    /// Makes this the browser the address bar, Files and the player's
    /// Play button address, or stops it being that.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        cx.notify();
        if !active {
            self.begin_navigation(cx);
            return;
        }
        self.sync_tree(cx);
        let can_start = if self.listing_tree() {
            self.tree_can_start(cx)
        } else {
            self.count > 0
        };
        self.table
            .read(cx)
            .delegate()
            .player
            .clone()
            .update(cx, |p, cx| {
                if p.can_start != can_start {
                    p.can_start = can_start;
                    cx.notify();
                }
            });
    }
    /// Shows this browser's folder in Files, or keeps its last folder in
    /// view without highlighting it while a library view is shown.
    fn sync_tree(&self, cx: &mut App) {
        self.sync_tree_with(TreeReveal::PreserveExpansion, cx);
    }
    fn sync_tree_with(&self, reveal: TreeReveal, cx: &mut App) {
        if !self.active {
            return;
        }
        let path = self.path.clone();
        let root = self.tree_root.clone();
        let folder = self.location.is_folder();
        self.folders.update(cx, |f, cx| {
            if path.as_os_str().is_empty() {
                return;
            }
            if folder {
                f.show(&path, root.as_deref(), reveal, cx);
                if let Some(child) = &self.folder_child {
                    f.reveal_child(child, cx);
                }
            } else {
                if f.is_empty() {
                    f.show(&path, None, TreeReveal::PreserveExpansion, cx);
                }
                f.set_highlight(false, cx);
            }
        });
    }
    pub fn list_focus(&self, cx: &App) -> FocusHandle {
        if let Some(library) = &self.visual_library {
            library.read(cx).focus.clone()
        } else if self.is_page()
            && let Some(reader) = &self.artwork
        {
            reader.viewer.read(cx).focus_handle()
        } else if self.listing_tree() {
            self.tree.read(cx).focus_handle(cx)
        } else if self.listing_shelf() {
            self.discs.read(cx).focus_handle(cx)
        } else {
            self.table.read(cx).focus_handle(cx)
        }
    }
    /// Releases applies to collections: a folder shown with its
    /// subfolders, or a library collection. A folder on its own lists its
    /// recordings.
    pub fn can_list_discs(&self) -> bool {
        match self.location {
            // A folder without subfolders is one album or a loose set even
            // inside a collection: its tracks are what it has to show.
            Location::Folder(_) => self.subfolders && self.folder_count > 0,
            Location::Library(_) | Location::Artist { .. } | Location::Releases => true,
            _ => false,
        }
    }
    /// How the destination shown can be presented, when there is a choice.
    pub fn presentations(&self) -> &'static [ViewMode] {
        if self.page.is_some() {
            return &[];
        }
        self.location.presentations()
    }
    /// Whether the destination offers a choice of presentation.
    pub fn has_presentations(&self) -> bool {
        self.presentations().len() > 1
    }
    /// The presentation in effect: the chosen one where the destination
    /// offers it, otherwise the destination's own.
    pub fn presentation(&self) -> Option<ViewMode> {
        self.page
            .is_none()
            .then(|| self.location.presentation(self.prefs.mode))
            .flatten()
    }

    pub fn listing_discs(&self) -> bool {
        self.presentation() == Some(ViewMode::Albums)
    }

    pub(crate) fn folder_scope(&self) -> Option<bool> {
        (self.location.is_folder() && self.page.is_none() && !self.listing_tree())
            .then_some(self.subfolders)
    }
    pub fn listing_shelf(&self) -> bool {
        self.listing_discs() || self.location.is_directory()
    }
    /// The library view the table shows, if any.
    pub(crate) fn scope(&self) -> Option<Scope> {
        Some(match &self.location {
            Location::Folder(_)
            | Location::Collections
            | Location::Playlists
            | Location::Artists
            | Location::Artwork { .. } => return None,
            Location::Releases => Scope::Releases,
            Location::Artist { id, .. } if self.listing_discs() => Scope::ArtistReleases(*id),
            Location::Artist { id, .. } => Scope::Artist(*id),
            Location::Library(root) => Scope::Library(*root),
            Location::Album { id, .. } => Scope::Album(*id),
            Location::Release { id, .. } => Scope::Release(*id),
            Location::Liked => Scope::Liked,
            Location::RecentlyPlayed => Scope::RecentlyPlayed,
            Location::Playlist(p) => Scope::Playlist(*p),
        })
    }
    /// The collection a library page belongs to.
    fn library_root(&self) -> Option<RootId> {
        match self.location {
            Location::Library(root)
            | Location::Album { root, .. }
            | Location::Release { root, .. } => root,
            _ => None,
        }
    }
    /// A CD or release page of a collection, folder or indexed.
    pub(super) fn enter_artwork(
        &mut self,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::panels::{
            RouterEvent,
            artwork::{ArtworkViewer, Chrome, ViewerEvent},
        };
        let catalog = self.catalog.clone();
        let viewer = cx.new(|cx| ArtworkViewer::new(Chrome::Browser, &catalog, cx));
        let events = cx.subscribe_in(&viewer, window, |b: &mut Self, _, e, window, cx| match e {
            ViewerEvent::Close => b.close_artwork(window, cx),
            ViewerEvent::Browse(location) => b.show(location.clone(), window, cx),
            ViewerEvent::ShowInPanel(pin) => {
                if let Some(router) = &b.router {
                    let pin = pin.clone();
                    router.update(cx, |_, cx| cx.emit(RouterEvent::ShowArtwork(pin)));
                }
            }
            ViewerEvent::Changed => {
                if let Some(artwork) = &b.artwork {
                    b.reader = artwork.viewer.read(cx).preferences();
                }
                cx.emit(ViewChanged)
            }
            ViewerEvent::Associate(_) | ViewerEvent::Examined => {}
        });
        let reader = self.reader;
        viewer.update(cx, |v, cx| {
            v.set_preferences(reader, cx);
            v.set_presented(self.presented, cx)
        });
        if self.presented {
            viewer.read(cx).focus_handle().focus(window, cx);
        }
        self.artwork = Some(Artwork {
            viewer,
            path,
            _events: events,
        });
        self.open_artwork(cx);
    }

    /// Give the reader its release once the page's discs are listed: the
    /// catalog owner of an indexed page, or the folders of a folder page.
    /// A CD page starts at that CD's artwork.
    pub(crate) fn open_artwork(&mut self, cx: &mut Context<Self>) {
        use crate::artwork::subject::{Request, Subject};
        use crate::panels::artwork::Start;
        let Some(artwork) = &self.artwork else { return };
        if artwork.viewer.read(cx).has_release() || self.busy {
            return;
        }
        let table = self.table.read(cx).delegate();
        let Some(first) = table.page_discs.first().cloned() else {
            return;
        };
        let request = match &first.id {
            DiscId::Library(member) => Request::Subject(Subject::Catalog(*member)),
            _ => {
                let Some(track) = first.tracks.first().cloned() else {
                    return;
                };
                Request::Track {
                    track,
                    scope: first.folder_cover.as_ref().map(|c| c.scope.clone()),
                }
            }
        };
        let membership = first.release.clone().or_else(|| self.membership.clone());
        let title = membership
            .as_ref()
            .map_or_else(|| first.title.clone(), |m| m.title.clone());
        let disc_page = matches!(self.program_page(), Some(Page::Disc(_)));
        let start = match (&artwork.path, &membership) {
            (Some(path), _) => Start::Path(path.clone()),
            (None, Some(m)) if disc_page => Start::Disc(m.number),
            _ => Start::Front,
        };
        artwork
            .viewer
            .update(cx, |v, cx| v.open(request, title, start, cx));
    }

    pub fn is_page(&self) -> bool {
        self.page.is_some()
            || matches!(
                self.location,
                Location::Album { .. } | Location::Release { .. }
            )
    }
    pub(crate) fn program_page(&self) -> Option<Page> {
        match &self.location {
            Location::Album { id, .. } => Some(Page::Disc(DiscId::Library(*id))),
            Location::Release { id, .. } => Some(Page::Release(DiscId::Library(*id))),
            _ => self.page.clone(),
        }
    }

    pub(crate) fn playlist_source(&self, page: &Page) -> Option<crate::catalog::PlaylistSource> {
        use crate::catalog::{PlaylistSource, Targets};
        match page {
            Page::Disc(DiscId::Library(id)) => Some(PlaylistSource::Album(*id)),
            Page::Release(DiscId::Library(id)) => Some(PlaylistSource::Release(*id)),
            _ if self.busy => None,
            _ => {
                let tracks: Vec<_> =
                    crate::collection::folder_discs(&self.programs, Some(page), true)
                        .iter()
                        .flat_map(|disc| disc.tracks.iter().cloned())
                        .collect();
                (!tracks.is_empty()).then_some(PlaylistSource::Selection(Targets::Tracks(tracks)))
            }
        }
    }

    /// The release shown, or the one the CD shown belongs to.
    pub fn release_key(&self) -> Option<DiscId> {
        match (&self.location, &self.page) {
            (Location::Release { id, .. }, _) => Some(DiscId::Library(*id)),
            (_, Some(Page::Release(key))) => Some(key.clone()),
            _ => self.membership.as_ref().map(|m| m.key.clone()),
        }
    }
    /// Whether the page shown lists every CD of the release `key`.
    pub fn shows_release(&self, key: &DiscId) -> bool {
        match (&self.location, &self.page) {
            (Location::Release { id, .. }, _) => *key == DiscId::Library(*id),
            (_, Some(Page::Release(shown))) => shown == key,
            _ => false,
        }
    }
    fn page_available(&self) -> bool {
        match &self.page {
            Some(Page::Disc(id)) => self.programs.iter().any(|d| d.id.same(id)),
            Some(Page::Release(key)) => self
                .programs
                .iter()
                .any(|d| d.release.as_ref().is_some_and(|r| r.key.same(key))),
            None => true,
        }
    }
    pub fn show_disc(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.discs.read(cx).delegate().row(ix).cloned() {
            Some(Shelf::Disc(d)) => self.open_disc(&d, window, cx),
            Some(Shelf::Release(r)) => self.open_release(
                &r.key,
                r.title.clone(),
                r.discs.first().and_then(|d| d.root),
                window,
                cx,
            ),
            Some(row @ (Shelf::Link(..) | Shelf::Artist(_))) => {
                if let Some(location) = row.destination() {
                    self.show(location, window, cx)
                }
            }
            None => {}
        }
    }
    pub(crate) fn cancel_track_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.table.update(cx, |t, cx| {
            t.delegate_mut().clear_marks();
            t.clear_selection(cx);
            cx.notify();
        });
    }

    pub fn activate(&mut self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        let table = self.table.read(cx).delegate();
        if let Some(section) = table.header(ix) {
            let disc = section.disc.clone();
            if let Some(member) = section.release() {
                let (key, title) = (member.key.clone(), member.title.clone());
                self.open_release(&key, title, disc.root, w, cx);
            } else {
                self.open_disc(&disc, w, cx);
            }
        } else {
            self.table.update(cx, |t, cx| t.delegate().play(ix, cx));
        }
    }
    pub fn open_disc(&mut self, d: &Disc, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = d.id.album() {
            let root = d.root.or_else(|| self.library_root());
            self.open_indexed_program(
                Location::Album {
                    root,
                    id,
                    title: d.title.clone(),
                },
                w,
                cx,
            );
            // Known from the list it was opened from; the store confirms it.
            self.membership = d.release.clone();
        } else {
            self.show_page(Page::Disc(d.id.clone()), w, cx);
        }
    }
    /// Opens the page listing every CD of a release.
    pub fn open_release(
        &mut self,
        key: &DiscId,
        title: String,
        root: Option<RootId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let DiscId::Library(id) = key {
            let root = root.or_else(|| self.library_root());
            self.open_indexed_program(
                Location::Release {
                    root,
                    id: *id,
                    title,
                },
                w,
                cx,
            );
        } else {
            self.show_page(Page::Release(key.clone()), w, cx);
        }
    }
    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let route = Route::new(self.location.clone(), Some(page));
        self.move_to(route, Arrival::Regular, window, cx);
    }
    fn clear_search(&mut self, window: &mut Window, cx: &mut App) {
        self.query.clear();
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
    }
    fn reset_table(&mut self, cx: &mut App) {
        self.selected = None;
        self.table.update(cx, |t, cx| {
            t.delegate_mut().clear_marks();
            t.delegate_mut().set_primary(None);
            t.delegate_mut().sort = None;
            t.delegate_mut().reset_release_layout();
            t.clear_selection(cx);
            scroll_to_top(t);
        });
        self.discs.update(cx, |t, cx| {
            t.clear_selection(cx);
            t.delegate_mut().set_rows(Vec::new());
            scroll_to_top(t);
        });
    }
    /// Shows the open folder with or without its subfolders, and remembers
    /// the choice for it and the folders inside it.
    pub fn set_subfolders(&mut self, include: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Location::Folder(path) = &self.location else {
            return;
        };
        if self.folder_scope().is_none_or(|current| current == include) {
            return;
        }
        self.prefs.set_subfolders(path, include);
        self.subfolders = include;
        self.reload(window, cx);
        cx.emit(ViewChanged);
        cx.notify();
    }
    /// Whether Tracks is grouped by release here, when it can be: in a
    /// collection, or a folder shown with its subfolders.
    pub fn grouping(&self) -> Option<bool> {
        let groupable = match self.location {
            Location::Library(Some(_)) => true,
            Location::Folder(_) => self.can_list_discs(),
            _ => false,
        };
        (groupable && self.page.is_none() && self.presentation() == Some(ViewMode::Tracks))
            .then_some(self.prefs.grouped)
    }
    pub fn set_grouped(&mut self, grouped: bool, cx: &mut Context<Self>) {
        if self.grouping().is_none_or(|current| current == grouped) {
            return;
        }
        self.prefs.grouped = grouped;
        self.filter(cx);
        cx.emit(ViewChanged);
        cx.notify();
    }
    pub fn view(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.presentation() == Some(mode) && self.prefs.mode == mode {
            return;
        }
        self.navigation_trace.begin();
        let had_list_focus = self.list_focus(cx).is_focused(window);
        let was_tree = self.listing_tree();
        if let Location::Album { root, .. } | Location::Release { root, .. } = self.location {
            let location = self
                .shelf_origin
                .as_ref()
                .map_or(Location::Library(root), navigation::ShelfOrigin::location);
            self.up_to_collection(location, mode, window, cx);
        } else if self.page.is_some() {
            self.up_to_collection(self.location.clone(), mode, window, cx);
        } else {
            self.cancel_pending(cx);
            self.prefs.mode = mode;
            if self.listing_tree() && self.location.is_folder() && self.busy {
                self.generation += 1;
                self.task.take();
                self.busy = false;
                self.folder_ready = false;
            }
            if was_tree && !self.listing_tree() {
                self.stop_tree_jobs(cx);
            }
            if was_tree && self.location.is_folder() {
                let path = self.path.clone();
                self.load_from(
                    path,
                    None,
                    self.tree_root.clone(),
                    TreeReveal::PreserveExpansion,
                    window,
                    cx,
                );
            } else {
                self.filter(cx);
            }
            self.refresh_folder_traversal(cx);
        }
        cx.emit(ViewChanged);
        if had_list_focus {
            self.list_focus(cx).focus(window, cx);
        }
        cx.notify();
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        self.albums.next();
        self.shelf_loading = false;
        if matches!(self.location, Location::Artwork { .. }) {
            self.open_visual_library(cx);
        } else if self.listing_tree() {
            self.refresh_tree(cx);
        } else if self.location.is_directory() {
            self.filter_directory(cx);
        } else if let Some(scope) = self.scope() {
            self.filter_library(scope, cx);
        } else {
            self.filter_folder(false, cx);
        }
    }
    /// Projects the folder's tracks. `discovered` keeps the rows on screen
    /// in place while discovery adds to them.
    fn filter_folder(&mut self, discovered: bool, cx: &mut App) {
        let terms = Term::parse(&self.query);
        let catalog = self.catalog.read(cx);
        let single_disc = crate::collection::is_single_disc(&self.programs);
        let grouped = match &self.page {
            None => self.can_list_discs() && self.prefs.grouped,
            // A disc page is one group, headed once by its artwork.
            Some(Page::Release(_) | Page::Disc(_)) => true,
        };
        let shelf = self.listing_discs();
        let mut groups = Vec::new();
        let mut rows = Vec::new();
        let matches =
            |t: &&Arc<Track>| crate::collection::matches(t, &terms, || catalog.mark_of(t));
        let discs =
            crate::collection::folder_discs(&self.programs, self.page.as_ref(), grouped || shelf);
        if !grouped && !shelf && !single_disc && self.page.is_none() {
            rows.extend(self.raw.iter().flatten().filter(matches).cloned());
        } else {
            for disc in &discs {
                let start = rows.len();
                rows.extend(disc.tracks.iter().filter(matches).cloned());
                if (grouped || shelf) && rows.len() > start {
                    groups.push((
                        disc.clone(),
                        rows.len() - start,
                        rows[start..].iter().map(|t| t.duration).sum(),
                    ));
                }
            }
        }
        let rows: TrackList = rows.into();
        self.count = rows.len();
        self.duration = rows.iter().map(|t| t.duration).sum();
        self.membership = match &self.page {
            Some(Page::Disc(_)) => discs.first().and_then(|d| d.release.clone()),
            _ => None,
        };
        if shelf {
            self.set_discs(groups.iter().map(|(d, _, _)| d.clone()).collect(), cx);
        }
        let page_discs: Arc<[Arc<Disc>]> = if self.page.is_some() {
            discs.iter().cloned().collect()
        } else {
            Arc::default()
        };
        let grouping = if self.page.is_some() {
            Grouping::Discs
        } else {
            Grouping::Releases
        };
        let sections = Sections::new(groups, grouping);
        let only_folders = !self.busy
            && self.query.is_empty()
            && !self.subfolders
            && self.folder_count > 0
            && self.raw.iter().flatten().next().is_none();
        let empty: SharedString = if self.busy {
            if self.slow {
                "Opening folder…".into()
            } else {
                SharedString::default()
            }
        } else if !self.query.is_empty() {
            crate::table::NO_MATCHES.into()
        } else if self.notice.is_some() && self.raw.is_empty() && self.folder_count == 0 {
            SharedString::default()
        } else if only_folders {
            "No recordings in this folder".into()
        } else if self.subfolders {
            "No supported recordings in this folder or its subfolders".into()
        } else {
            "No supported recordings in this folder".into()
        };
        let active = self.active;
        self.table.update(cx, |t, cx| {
            if let Some(selected) = t.selected_row().and_then(|i| t.delegate().selected_key(i)) {
                self.selected = Some(selected);
            }
            if t.delegate().has_selection_cursor() {
                self.selected = None;
            }
            let selected = self.selected.as_ref();
            let can_start = !rows.is_empty();
            if active {
                t.delegate().player.update(cx, |p, cx| {
                    if p.can_start != can_start {
                        p.can_start = can_start;
                        cx.notify();
                    }
                });
            }
            if self.page.is_some() {
                let credit = discs.first().and_then(|d| d.album_artist());
                let artists = discs
                    .iter()
                    .flat_map(|d| &d.tracks)
                    .map(|t| t.artist.as_str());
                MusicTable::set_page_tracks(t, credit, artists, cx);
            } else {
                let context = if grouped || single_disc {
                    ContextKind::Disc
                } else {
                    ContextKind::Mixed
                };
                MusicTable::set_context(t, context, cx);
            }
            t.delegate_mut().media_revision = self.generation;
            t.delegate_mut()
                .set_folder_programs(self.programs.clone(), cx);
            t.delegate_mut().page_discs = page_discs;
            t.delegate_mut().folder_page = self.page.clone();
            t.delegate_mut().scanning_folder = self.busy.then(|| crate::table::ScanningFolder {
                path: self.path.clone(),
                recursive: self.subfolders,
                explicit: self.explicit_file.clone(),
                grouped,
                search: self.query.clone(),
            });
            t.delegate_mut().empty = empty;
            t.delegate_mut().offer_subfolders = only_folders;
            t.delegate_mut().offer_library = false;
            t.delegate_mut().unreadable = self.unreadable.clone();
            if discovered {
                set_rows_in_place(t, rows, sections, cx);
            } else {
                t.delegate_mut().set_rows(rows, sections, cx);
            }
            let ix = selected.and_then(|item| t.delegate().position(item));
            reselect(t, ix, cx);
            cx.notify();
        });
    }
    fn set_discs(&mut self, items: Vec<Arc<Disc>>, cx: &mut App) {
        self.set_shelf(Discs::releases(items), None, cx);
    }
    fn set_shelf(&mut self, rows: Vec<Shelf>, label: Option<&'static str>, cx: &mut App) {
        let empty = if self.busy || self.notice.is_some() {
            ""
        } else {
            match (label, self.query.is_empty()) {
                (Some("Collection"), true) => "No collections",
                (Some("Collection"), false) => "No matching collections",
                (Some(crate::collection::ARTIST), true) => "No artists",
                (Some(crate::collection::ARTIST), false) => "No matching artists",
                (Some(_), true) => "No playlists",
                (Some(_), false) => "No matching playlists",
                (None, true) => "No releases",
                (None, false) => "No matching releases",
            }
        };
        self.discs.update(cx, |table, cx| {
            let height = table.delegate().row_height();
            let selected = table
                .selected_row()
                .and_then(|i| table.delegate().key_at(i));
            let viewport =
                crate::table::Viewport::capture(table, height, |i| table.delegate().key_at(i));
            table.delegate_mut().empty = empty.into();
            if table.delegate().directory_label != label {
                table.delegate_mut().directory_label = label;
                table.refresh(cx);
            }
            table.delegate_mut().set_rows(rows);
            let height = table.delegate().row_height();
            let ix = selected.and_then(|k| table.delegate().position(&k));
            reselect(table, ix, cx);
            viewport.restore(table, height, |key| table.delegate().position(key));
            cx.notify();
        });
    }
    pub(crate) fn refresh_paged_shelf(&mut self, cx: &mut Context<Self>) {
        let artists = self.location == Location::Artists;
        if !artists && self.location != Location::Releases {
            return;
        }
        let Some(store) = self.catalog.read(cx).handle() else {
            return;
        };
        if artists {
            self.table.update(cx, |t, cx| {
                t.delegate_mut()
                    .set_rows(Arc::default(), Sections::default(), cx)
            });
        }
        let table = self.discs.read(cx);
        let d = table.delegate();
        let sort = d.sort.filter(|(field, _)| {
            if artists {
                d.artist_layout.has(*field)
            } else {
                d.shelf_layout.has(*field)
            }
        });
        let selected = table.selected_row().and_then(|r| d.key_at(r));
        let view = crate::table::Viewport::capture(table, d.row_height(), |i| d.key_at(i));
        let mut keys = self
            .pending
            .as_ref()
            .map_or_else(Vec::new, Pending::shelf_keys);
        keys.extend(selected.clone());
        keys.extend(view.anchor.clone());
        let location = self.location.clone();
        let search = self.query.clone();
        let ticket = self.albums.clone();
        let generation = ticket.next();
        self.shelf_loading = true;
        self.busy = artists;
        let watch = ticket.clone();
        let reader = store.query(&self.albums, generation, move |s| {
            s.reader(watch, generation)
        });
        cx.spawn(async move |browser, cx| {
            let result = match reader.await {
                Ok(store) => {
                    cx.background_spawn(async move {
                        let index = crate::collection::ShelfIndex::build(
                            &store, artists, &search, sort, ticket, generation,
                        )?;
                        let (page, rows) =
                            crate::collection::ShelfPage::initial(index.snapshot, &keys, &store)?;
                        anyhow::Ok((page, rows, index.count, index.duration))
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            let _ = browser.update(cx, |b, cx| {
                if !b.albums.is_current(generation) || b.location != location {
                    return;
                }
                b.shelf_loading = false;
                b.busy = false;
                let label = artists.then_some(crate::collection::ARTIST);
                match result {
                    Ok((page, rows, count, duration)) => {
                        b.count = count;
                        b.duration = duration;
                        b.discs.update(cx, |table, cx| {
                            let d = table.delegate_mut();
                            d.directory_label = label;
                            d.empty = match (artists, b.query.is_empty()) {
                                (true, true) => "No artists",
                                (true, false) => "No matching artists",
                                (false, true) => "No releases",
                                (false, false) => "No matching releases",
                            }
                            .into();
                            d.install_page(page, rows);
                            table.refresh(cx);
                            let pos = selected
                                .as_ref()
                                .and_then(|key| table.delegate().position(key));
                            reselect(table, pos, cx);
                            view.restore(table, table.delegate().row_height(), |k| {
                                table.delegate().position(k)
                            });
                            cx.notify();
                        });
                    }
                    Err(err) if crate::store::is_canceled(&err) => return,
                    Err(err) => {
                        b.notice = Some(format!("{err:#}"));
                        b.set_shelf(Vec::new(), label, cx);
                    }
                }
                b.finish_listing(cx);
                cx.emit(ViewChanged);
                cx.notify();
            });
        })
        .detach();
    }
    fn filter_directory(&mut self, cx: &mut Context<Self>) {
        if self.location == Location::Artists {
            self.refresh_paged_shelf(cx);
            return;
        }
        let catalog = self.catalog.read(cx);
        let (label, rows): (_, Vec<_>) = if self.location == Location::Collections {
            (
                "Collection",
                catalog
                    .collections
                    .iter()
                    .map(|c| Shelf::Link(ShelfLink::Collection(c.root.id), c.root.name.clone()))
                    .collect(),
            )
        } else {
            (
                "Playlist",
                catalog
                    .playlists
                    .iter()
                    .map(|p| Shelf::Link(ShelfLink::Playlist(p.id), p.name.clone()))
                    .collect(),
            )
        };
        let loaded = catalog.loaded;
        let rows = rows.into_iter().filter(|row| {
            matches!(row, Shelf::Link(_, name) if name.to_lowercase().contains(&self.query))
        }).collect();
        self.table.update(cx, |t, cx| {
            t.delegate_mut()
                .set_rows(Arc::default(), Sections::default(), cx);
            if self.active {
                t.delegate().player.update(cx, |p, cx| {
                    p.can_start = false;
                    cx.notify();
                });
            }
        });
        self.set_shelf(rows, Some(label), cx);
        if loaded {
            self.finish_listing(cx);
        }
    }
    fn filter_library(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.busy = false;
        let empty: SharedString = if !self.query.is_empty() {
            crate::table::NO_MATCHES.into()
        } else {
            match &self.location {
                Location::Liked => {
                    "No favorites yet. Add a track from its menu or with Alt+L.".into()
                }
                Location::RecentlyPlayed => "Qualified plays will appear here.".into(),
                Location::Playlist(_) => {
                    "Drag tracks here or use Add\u{a0}to\u{a0}Playlist.".into()
                }
                // Only a loaded library is known to be empty.
                Location::Library(_)
                    if self.catalog.read(cx).loaded
                        && self.catalog.read(cx).collections.is_empty() =>
                {
                    "Add a music folder to the library to browse it here.".into()
                }
                _ => "No tracks found yet".into(),
            }
        };
        let offer_library = matches!(self.location, Location::Library(_))
            && self.catalog.read(cx).loaded
            && self.catalog.read(cx).collections.is_empty();
        self.table.update(cx, |t, _| {
            t.delegate_mut().empty = empty;
            t.delegate_mut().offer_subfolders = false;
            t.delegate_mut().offer_library = offer_library;
        });
        let search = self.query.clone();
        if self.listing_discs() {
            self.load_albums(cx);
        }
        let grouped = match scope {
            Scope::Release(_) | Scope::Album(_) => true,
            Scope::Library(Some(_)) => self.prefs.grouped,
            _ => false,
        } && !self.listing_discs();
        self.table.update(cx, |t, cx| {
            let context = match scope {
                Scope::Playlist(_) => ContextKind::Playlist,
                Scope::Liked => ContextKind::Favorites,
                Scope::Album(_) | Scope::Release(_) => ContextKind::Release,
                Scope::Library(Some(_)) if grouped => ContextKind::Disc,
                _ => ContextKind::Mixed,
            };
            MusicTable::set_context(t, context, cx);
            t.delegate_mut().show_library(
                scope,
                search,
                grouped,
                self.pending.as_ref().and_then(Pending::indexed_child),
                cx,
            )
        });
    }
    fn load_albums(&mut self, cx: &mut Context<Self>) {
        if self.location == Location::Releases {
            self.refresh_paged_shelf(cx);
            return;
        }
        let location = self.location.clone();
        let (Location::Library(_) | Location::Releases | Location::Artist { .. }, Some(store)) =
            (&location, self.catalog.read(cx).handle())
        else {
            return;
        };
        let search = self.query.clone();
        let scope = self.scope().expect("library shelf has a scope");
        let generation = self.albums.next();
        self.shelf_loading = true;
        let albums = store.query(&self.albums, generation, move |s| {
            s.collection_albums(scope, &search)
        });
        let ticket = self.albums.clone();
        cx.spawn(async move |this, cx| {
            let result = match albums.await {
                Ok(albums) => {
                    cx.background_spawn(async move {
                        let mut items = Vec::with_capacity(albums.len());
                        let mut count = 0;
                        let mut duration = Some(0.);
                        for album in albums {
                            if !ticket.is_current(generation) {
                                return Err(crate::store::Canceled.into());
                            }
                            count += album.count;
                            duration = duration
                                .filter(|_| album.complete)
                                .map(|sum| sum + album.duration);
                            items.push(Arc::new(Disc::from_album(album)));
                        }
                        Ok((Discs::releases(items), count, duration))
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |b, cx| {
                if !b.albums.is_current(generation) || b.location != location || !b.listing_discs()
                {
                    return;
                }
                b.shelf_loading = false;
                let (rows, count, duration) = match result {
                    Ok(shelf) => shelf,
                    Err(e) if crate::store::is_canceled(&e) => return,
                    Err(e) => {
                        b.notice = Some(format!("{e:#}"));
                        (Vec::new(), 0, None)
                    }
                };
                b.count = count;
                b.duration = duration;
                b.set_shelf(rows, None, cx);
                b.finish_listing(cx);
                cx.notify();
            });
        })
        .detach();
    }
    /// The table finished listing a library view.
    pub fn library_listed(&mut self, count: usize, duration: Option<f64>, cx: &mut Context<Self>) {
        if self.listing_tree() {
            return;
        }
        if self.scope().is_some() && self.active {
            self.table
                .read(cx)
                .delegate()
                .player
                .clone()
                .update(cx, |p, cx| {
                    if p.can_start != (count > 0) {
                        p.can_start = count > 0;
                        cx.notify();
                    }
                });
        }
        if self.scope().is_some() && !self.listing_discs() {
            self.count = count;
            self.duration = duration;
            if self.pending.is_none() {
                self.table.update(cx, |t, cx| {
                    if t.selected_row().is_none()
                        && !t.delegate().has_selection_cursor()
                        && let Some(row) = self
                            .selected
                            .as_ref()
                            .and_then(|key| t.delegate().position(key))
                    {
                        reselect(t, Some(row), cx);
                    }
                });
            }
            if self.query.is_empty()
                && count == 0
                && self.notice.is_none()
                && matches!(
                    self.location,
                    Location::Album { .. } | Location::Release { .. }
                )
            {
                self.notice = Some("This CD or release is unavailable.".into());
            }
            self.finish_listing(cx);
            cx.notify();
        }
    }
    /// Likes, ratings, playlists or an index scan changed library rows.
    fn marks_changed(&mut self, changes: &crate::catalog::MarkChanges, cx: &mut Context<Self>) {
        if self.location.is_directory() {
            return;
        }
        let filtered = changes.changes_filter(&Term::parse(&self.query));
        if self.listing_tree() || self.listing_discs() {
            if filtered {
                self.filter(cx);
            }
            return;
        }
        if self.location.is_folder() && filtered {
            self.filter_folder(false, cx);
            return;
        }
        self.table.update(cx, |t, cx| {
            MusicTable::marks_changed(t, changes, filtered, cx)
        });
    }

    fn library_changed(&mut self, cx: &mut Context<Self>) {
        if self.listing_tree()
            || self.location.is_directory()
            || matches!(self.location, Location::Artwork { .. })
        {
            self.filter(cx);
            return;
        }
        match self.scope() {
            Some(scope) if self.listing_discs() => self.filter_library(scope, cx),
            Some(_) => self.table.update(cx, |t, cx| t.delegate_mut().query(cx)),
            // Folder rows only need filtering again when marks decide them.
            None if Term::parse(&self.query)
                .iter()
                .any(|t| matches!(t, Term::Rating(_) | Term::Liked(_))) =>
            {
                self.filter_folder(false, cx)
            }
            None => self.table.update(cx, |_, cx| cx.notify()),
        }
    }

    /// Opens a folder and records the current view in the Back history.
    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_revealing(path, None, window, cx);
    }
    pub fn open_revealing(
        &mut self,
        path: PathBuf,
        reveal: Option<Reveal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(
            Route::new(Location::Folder(path), None),
            reveal.map_or(Arrival::Regular, Arrival::File),
            window,
            cx,
        );
    }
    /// Opens a folder as Files shows it under `root`.
    pub fn open_in(
        &mut self,
        path: PathBuf,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(
            Route::new(Location::Folder(path), None),
            Arrival::Place(root),
            window,
            cx,
        );
    }
    /// Shows a library view and records the current view in the history.
    pub fn show(&mut self, location: Location, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Route::new(location, None), Arrival::Regular, window, cx);
    }
    pub fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let revision = self.begin_navigation(cx);
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open music folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = result.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |b, w, cx| {
                    if b.navigation_is_current(revision) {
                        b.open(path, w, cx);
                    }
                });
            }
        })
        .detach();
    }
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_navigation(cx);
        match self.location.clone() {
            Location::Folder(_) => {
                let path = self.path.clone();
                self.folders.update(cx, |f, cx| f.refresh(&path, cx));
                self.folder_ready = false;
                self.restore_visit(self.saved_visit(cx), window, cx);
            }
            Location::Library(root)
            | Location::Album { root, .. }
            | Location::Release { root, .. } => {
                let ids: Vec<RootId> = match root {
                    Some(r) => vec![r],
                    None => self
                        .catalog
                        .read(cx)
                        .collections
                        .iter()
                        .map(|c| c.root.id)
                        .collect(),
                };
                self.catalog.update(cx, |c, cx| {
                    for id in ids {
                        c.rescan(id, cx);
                    }
                });
            }
            _ => self.library_changed(cx),
        }
    }
    /// Opens `path` and lists it. `root` is the Place Files shows it in.
    fn load_from(
        &mut self,
        path: PathBuf,
        reveal: Option<Reveal>,
        root: Option<PathBuf>,
        tree_reveal: TreeReveal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let revision = self.generation;
        let file_intent = reveal.as_ref().map(|_| self.intent.next());
        let timing = std::env::var_os("DEKZER_TRACE_DISCOVERY").map(|_| std::time::Instant::now());
        self.task.take();
        self.location = Location::Folder(path.clone());
        let events = (!self.listing_tree()).then(|| {
            self.scanner
                .open(path.clone(), self.subfolders, self.explicit_file.clone())
        });
        cx.emit(ViewChanged);
        self.tree_root = root;
        self.path = path;
        self.sync_tree_with(tree_reveal, cx);
        self.folder_ready = false;
        self.busy = events.is_some();
        self.slow = false;
        self.raw.clear();
        self.programs = Arc::default();
        self.folder_sequence = Default::default();
        self.folder_traversal = Default::default();
        self.unreadable = Default::default();
        self.equivalent_sheets.clear();
        self.notice = None;
        self.folder_count = 0;
        self.filter(cx);
        cx.notify();
        let Some(events) = events else {
            self.finish_listing(cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OPENING_NOTICE).await;
            let _ = this.update(cx, |b, cx| {
                if b.generation == revision && b.busy {
                    b.slow = true;
                    b.filter_folder(true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut reveal = reveal;
            let mut first = true;
            let mut complete = true;
            let mut handling = (0usize, std::time::Duration::ZERO, std::time::Duration::ZERO);
            while let Ok(batch) = events.recv().await {
                complete &= batch.incomplete.is_empty();
                let started = timing.map(|_| std::time::Instant::now());
                if this
                    .update_in(cx, |b, window, cx| {
                        if b.generation != revision {
                            return;
                        }
                        if let Some(root) = batch.root {
                            // The scope remains reusable when individual
                            // recordings or descendant folders report warnings.
                            b.folder_ready = true;
                            b.folder_count = root.dirs.len();
                            let path = b.path.clone();
                            b.folders
                                .update(cx, |f, cx| f.listed(&path, &root.dirs, cx));
                        }
                        if !batch.unreadable.is_empty() {
                            Arc::make_mut(&mut b.unreadable).extend(batch.unreadable);
                        }
                        b.equivalent_sheets.extend(batch.equivalent_sheets);
                        if let Some(Page::Disc(DiscId::Cue(sheet))) = &b.page
                            && let Some(canonical) = b.alternate_sheet(sheet)
                        {
                            b.page = Some(Page::Disc(DiscId::Cue(canonical.to_owned())));
                        }
                        if b.notice.is_none() {
                            b.notice = batch.notice;
                        }
                        for (i, track) in batch.rows {
                            if i == b.raw.len() {
                                b.raw.push(track);
                            } else {
                                b.raw[i] = track;
                            }
                        }
                        b.programs = Discs::group(b.raw.iter().flatten(), &b.path).into();
                        b.albums.next();
                        b.filter_folder(true, cx);
                        if first && b.count > 0 {
                            first = false;
                            if let Some(start) = timing {
                                eprintln!(
                                    "Discovery {revision} first table update {:?} ({} tracks)",
                                    start.elapsed(),
                                    b.count
                                );
                            }
                        }
                        if file_intent.is_some_and(|ticket| b.navigation_is_current(ticket))
                            && let Some(request) = &reveal
                            && b.reveal(request, window, cx)
                        {
                            reveal = None;
                            b.cancel_pending(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                if let Some(started) = started {
                    let spent = started.elapsed();
                    handling = (handling.0 + 1, handling.1 + spent, handling.2.max(spent));
                }
            }
            let _ = this.update(cx, |b, cx| {
                if b.generation == revision {
                    b.busy = false;
                    b.folder_ready &= complete;
                    if b.folder_ready {
                        b.folder_sequence =
                            Arc::new(sequential::Sequence::folder(&b.programs, &b.unreadable));
                    }
                    if let Some(start) = timing {
                        eprintln!(
                            "Discovery {revision} finished {:?} ({} tracks; {} batches, interface {:?}, longest {:?})",
                            start.elapsed(),
                            b.raw.iter().flatten().count(),
                            handling.0,
                            handling.1,
                            handling.2
                        );
                    }
                    if file_intent.is_some_and(|ticket| b.navigation_is_current(ticket))
                        && reveal.is_some()
                        && b.notice.is_none()
                    {
                        b.notice = Some("This track is unavailable.".into());
                    }
                    if b.page.is_some() && !b.page_available() && b.notice.is_none() {
                        b.notice = Some("This CD or release is unavailable.".into());
                    }
                    b.filter(cx);
                    b.refresh_folder_traversal(cx);
                    b.finish_listing(cx);
                    cx.notify();
                }
            });
        }));
    }
    fn alternate_sheet(&self, sheet: &Path) -> Option<&Path> {
        self.equivalent_sheets
            .get(sheet)
            .or_else(|| {
                self.equivalent_sheets
                    .iter()
                    .find_map(|(alias, canonical)| {
                        crate::places::same_path(alias, sheet).then_some(canonical)
                    })
            })
            .map(PathBuf::as_path)
    }
    fn reveal(&mut self, request: &Reveal, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let table = self.table.read(cx).delegate();
        let item = (0..table.len())
            .filter_map(|i| table.track(i))
            .find(|t| match request {
                Reveal::Select(path) | Reveal::Play(path, _) => {
                    let path = self.alternate_sheet(path).unwrap_or(path);
                    crate::places::same_path(&t.source, path)
                        || t.disc
                            .as_ref()
                            .is_some_and(|d| crate::places::same_path(&d.sheet, path))
                }
            })
            .cloned();
        let Some(item) = item else { return false };
        if self.listing_discs() {
            let list_had_focus = self.list_focus(cx).is_focused(window);
            self.page = Some(Page::Disc(DiscId::of(&item)));
            self.filter(cx);
            if list_had_focus {
                self.list_focus(cx).focus(window, cx);
            }
        }
        self.table.update(cx, |t, cx| {
            let found = (0..t.delegate().len())
                .find(|&i| t.delegate().track(i).is_some_and(|t| t.same_item(&item)));
            if let Some(i) = found {
                t.set_selected_row(i, cx);
                t.scroll_to_row(i, cx);
                if let Reveal::Play(path, generation) = request
                    && t.delegate()
                        .player
                        .read(cx)
                        .play_request
                        .is_current(*generation)
                {
                    if path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
                    {
                        t.delegate().play_page(&Page::Disc(DiscId::of(&item)), cx);
                    } else {
                        t.delegate().play(i, cx);
                    }
                }
            }
        });
        true
    }
    /// A short name for the current view.
    /// Whether the collection this browser lists is still being indexed,
    /// so an empty list is not yet known to be empty.
    pub(crate) fn indexing(&self, cx: &App) -> bool {
        let catalog = self.catalog.read(cx);
        match &self.location {
            Location::Library(Some(r)) => catalog.is_scanning(*r),
            Location::Library(None) => catalog
                .collections
                .iter()
                .any(|c| catalog.is_scanning(c.root.id)),
            _ => false,
        }
    }

    pub fn title(&self, cx: &App) -> String {
        self.route_label(&self.route(), cx)
    }

    fn location_label(&self, location: &Location, cx: &App) -> String {
        let catalog = self.catalog.read(cx);
        match location {
            Location::Folder(path) => breadcrumb::folder_label(path),
            Location::Library(None) => "Tracks".into(),
            Location::Library(Some(r)) => catalog
                .collection(*r)
                .map_or_else(|| "Collection".into(), |c| c.root.name.clone()),
            Location::Album { title, .. } | Location::Release { title, .. } => title.clone(),
            Location::Liked => "Favorites".into(),
            Location::RecentlyPlayed => "Recently Played".into(),
            Location::Collections => "Collections".into(),
            Location::Playlists => "Playlists".into(),
            Location::Playlist(p) => catalog
                .playlist(*p)
                .map_or_else(|| "Playlist".into(), |p| p.name.clone()),
            Location::Artists => "Artists".into(),
            Location::Artist { name, .. } => name.clone(),
            Location::Artwork {
                release: Some((_, name)),
                ..
            } => name.clone(),
            Location::Artwork { root: Some(id), .. } => catalog
                .collection(*id)
                .map_or_else(|| "Artwork".into(), |c| c.root.name.clone()),
            Location::Artwork { .. } => "Artwork".into(),
            Location::Releases => "Releases".into(),
        }
    }
}
