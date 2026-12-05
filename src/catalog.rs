//! The interface's model of the persistent library: registered collections,
//! playlists, the listener's likes and ratings, and indexing progress.
//!
//! Every surface that changes personal data (track menus, keyboard
//! shortcuts, the rating and like cells, the sidebar) calls these commands,
//! so there is one execution path per operation. Database work runs on the
//! library worker; this entity keeps what the interface draws.
use crate::{
    artwork::identity::{Subject, store::ListedSubjects},
    cache::Cache,
    library::{DiscContext, Track, TrackList},
    queue::Selection,
    store::{
        self, Handle, Locator, Mark, PlaylistId, Progress, ReleaseCoverCandidate, RootId, Row,
        Scope, Store, TrackId,
    },
};
use gpui_kit::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Tracks to act on.
#[derive(Clone)]
pub enum Targets {
    /// Rows of a library view: track ids, or playlist entry ids.
    Keys(Scope, Vec<i64>),
    /// Tracks met while browsing folders. Their identities are found, or
    /// created outside any collection.
    Tracks(Vec<Arc<Track>>),
}
impl Targets {
    fn resolve(self, store: &mut Store) -> anyhow::Result<Vec<TrackId>> {
        match self {
            Self::Tracks(tracks) => store.resolve(&tracks),
            Self::Keys(scope, keys) => store.track_ids(scope, &keys),
        }
    }

    /// The playlist's own occurrences are reordered by its table. Other
    /// sources append references in selection order, including repeats.
    pub fn can_copy_to(&self, playlist: PlaylistId) -> bool {
        !self.is_empty() && !matches!(self, Self::Keys(Scope::Playlist(p), _) if *p == playlist)
    }
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Keys(_, k) => k.is_empty(),
            Self::Tracks(t) => t.is_empty(),
        }
    }
    pub fn len(&self) -> usize {
        match self {
            Self::Keys(_, k) => k.len(),
            Self::Tracks(t) => t.len(),
        }
    }
}

/// What the listener asked to save, resolved on the library worker at activation.
#[derive(Clone)]
pub enum PlaylistSource {
    Selection(Targets),
    Album(store::AlbumId),
    Release(store::AlbumId),
    Playlist(PlaylistId),
}

impl From<Targets> for PlaylistSource {
    fn from(targets: Targets) -> Self {
        Self::Selection(targets)
    }
}

impl PlaylistSource {
    pub fn can_append_to(&self, id: PlaylistId) -> bool {
        match self {
            Self::Selection(targets) => targets.can_copy_to(id),
            Self::Playlist(source) => *source != id,
            _ => true,
        }
    }

    pub(crate) fn resolve(self, store: &mut Store) -> anyhow::Result<Vec<TrackId>> {
        let ids = match self {
            Self::Selection(targets) => return targets.resolve(store),
            Self::Album(id) => store.disc_keys(Scope::Album(id))?,
            Self::Release(id) => store.disc_keys(Scope::Release(id))?,
            Self::Playlist(id) => store
                .entries(id)?
                .into_iter()
                .map(|(_, track)| track)
                .collect(),
        };
        anyhow::ensure!(!ids.is_empty(), "This item has no tracks to add.");
        Ok(ids)
    }
}

/// Source of the ordered occurrence keys for a playback request.
pub enum ListeningList {
    Displayed(Scope, Arc<[i64]>),
    Disc(Scope),
    Collection(Scope, String),
    Playlist(PlaylistId),
    Search(String),
}

impl ListeningList {
    pub fn for_row(scope: Scope, keys: &Arc<[i64]>, chosen: i64, track_only: bool) -> Self {
        if track_only {
            Self::Displayed(scope, Arc::from([chosen]))
        } else if matches!(scope, Scope::Album(_) | Scope::Release(_)) {
            Self::Disc(scope)
        } else {
            Self::Displayed(scope, keys.clone())
        }
    }

    pub(crate) async fn resolve(
        self,
        store: Handle,
        chosen: Option<i64>,
        ticket: store::Ticket,
        generation: u64,
        offline: HashSet<RootId>,
    ) -> anyhow::Result<(Selection, usize, usize)> {
        let (scope, keys) = store
            .query(&ticket, generation, move |s| self.keys(s))
            .await?;
        let mut tracks = Vec::with_capacity(keys.len());
        let mut playlist = match scope {
            Scope::Playlist(id) => Some((id, Vec::with_capacity(keys.len()))),
            _ => None,
        };
        let mut start = None;
        for chunk in keys.chunks(500) {
            let batch = chunk.to_vec();
            let rows = store
                .query(&ticket, generation, move |s| s.rows(scope, &batch))
                .await?;
            let mut files = store::DetachedFiles::default();
            for row in rows {
                anyhow::ensure!(ticket.is_current(generation), store::Canceled);
                if Catalog::available(&row, &offline, &mut files)
                    && (scope != Scope::RecentlyPlayed || row.track.source.is_file())
                {
                    if Some(row.key) == chosen {
                        start = Some(tracks.len());
                    }
                    if let Some((_, entries)) = &mut playlist {
                        entries.push(row.key);
                    }
                    tracks.push(row.track);
                }
            }
        }
        let start = if chosen.is_some() {
            start.ok_or_else(|| anyhow::anyhow!("The selected track is unavailable."))?
        } else {
            0
        };
        anyhow::ensure!(!tracks.is_empty(), "No available tracks in this list.");
        let skipped = keys.len() - tracks.len();
        Ok((
            Selection::from_indexed(tracks.into(), playlist),
            start,
            skipped,
        ))
    }

    fn source(&self, catalog: &Catalog) -> Option<String> {
        let scope = match self {
            Self::Displayed(scope, _) | Self::Disc(scope) => *scope,
            Self::Collection(scope, _) => *scope,
            Self::Playlist(id) => Scope::Playlist(*id),
            Self::Search(query) => return Some(format!("search for “{query}”")),
        };
        match scope {
            Scope::Liked => Some("Favorites".into()),
            Scope::RecentlyPlayed => Some("Recently Played".into()),
            Scope::Playlist(id) => catalog
                .playlists
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone()),
            Scope::Library(None) => Some("Tracks".into()),
            Scope::Library(Some(id)) => catalog
                .collections
                .iter()
                .find(|c| c.root.id == id)
                .map(|c| c.root.name.clone()),
            Scope::Releases => Some("Releases".into()),
            Scope::Album(_) | Scope::Release(_) | Scope::Artist(_) | Scope::ArtistReleases(_) => {
                None
            }
        }
    }

    fn keys(self, store: &Store) -> anyhow::Result<(Scope, Arc<[i64]>)> {
        Ok(match self {
            Self::Displayed(scope, keys) => (scope, keys),
            Self::Disc(scope) => (scope, store.disc_keys(scope)?.into()),
            Self::Collection(scope, search) => {
                (scope, store.collection_keys(scope, search)?.into())
            }
            Self::Playlist(id) => (
                Scope::Playlist(id),
                store
                    .entries(id)?
                    .into_iter()
                    .map(|(entry, _)| entry)
                    .collect(),
            ),
            Self::Search(text) => (Scope::Library(None), store.search_track_keys(&text)?.into()),
        })
    }
}

#[derive(Clone)]
pub struct Collection {
    pub root: store::Root,
    pub online: bool,
    /// What the indexer is doing, while it is busy with this collection.
    pub status: Option<ScanStatus>,
}

/// What the indexer is doing with a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanStatus {
    /// Waiting behind another collection's scan.
    Waiting,
    /// Walking the collection's folders.
    Walking,
    /// The collection is browsable; tags are still being read.
    Indexed { tracks: usize },
    /// Reading tags: `done` of `total` files.
    Reading { done: usize, total: usize },
}

impl ScanStatus {
    /// What the indexer is doing, in words.
    pub fn label(self) -> String {
        match self {
            Self::Waiting => "Waiting to scan".into(),
            Self::Walking => "Scanning".into(),
            Self::Indexed { tracks } => format!("Reading tags · {tracks} tracks"),
            Self::Reading { done, total } => format!("Reading tags · {done} of {total}"),
        }
    }

    /// How far along the scan is: known only while tags are read.
    pub fn phase(self) -> crate::activity::Phase {
        use crate::activity::Phase;
        match self {
            Self::Waiting => Phase::Queued,
            Self::Walking | Self::Indexed { .. } => Phase::Running,
            Self::Reading { done, total } => Phase::Progress(done as f32 / total.max(1) as f32),
        }
    }

    /// The scan's indicator.
    pub fn activity(self, id: impl Into<gpui_kit::ElementId>) -> crate::activity::Activity {
        crate::activity::Activity::new(id, self.label(), self.phase())
    }
}

/// The parts of a playlist that an edit can change.
enum PlaylistEdit {
    Metadata,
    Entries(Vec<store::EntryId>),
    /// The playlist the edit itself creates.
    Created,
}

/// Durable recording marks changed by a single edit.
#[derive(Default)]
pub struct MarkChanges {
    pub ids: HashSet<TrackId>,
    pub locators: HashSet<Locator>,
    transitions: Vec<(Mark, Mark)>,
}

impl MarkChanges {
    pub fn likes_changed(&self) -> bool {
        self.transitions.iter().any(|(a, b)| a.liked != b.liked)
    }

    pub fn ratings_changed(&self) -> bool {
        self.transitions.iter().any(|(a, b)| a.rating != b.rating)
    }

    pub fn changes_filter(&self, terms: &[store::Term]) -> bool {
        terms.iter().any(|term| {
            self.transitions
                .iter()
                .any(|(a, b)| term.mark_matches(*a) != term.mark_matches(*b))
        })
    }
}

pub struct PlaylistEntriesChange {
    pub removed: Vec<store::EntryId>,
    /// Adopting physical tracks can also reconcile metadata for existing entries.
    pub adopted_files: HashSet<String>,
}

pub enum CatalogEvent {
    Marks(MarkChanges),
    PlaylistChanged {
        id: PlaylistId,
        entries: Option<PlaylistEntriesChange>,
    },
    PlayingDisc {
        refresh: bool,
    },
    /// Artwork selection, role or booklet order committed to the catalog.
    ArtworkChanged,
    /// Collections or playlists changed.
    Changed,
    /// Library rows changed; open views should query again.
    Content,
    Listening(Vec<crate::listening::Change>),
    ListeningRemoved,
    SourcesMoved(Vec<PathBuf>),
    /// A registered collection's navigation structure or availability changed.
    Structure(RootId),
    /// A playlist was just created and can be named.
    Created(PlaylistId),
    /// A playlist was deleted or a collection removed from the library.
    Removed(Subject),
    /// Live subjects and issued IDs from one library snapshot.
    Listed(Arc<ListedSubjects>),
    Notice(String),
}
impl EventEmitter<CatalogEvent> for Catalog {}

pub struct Catalog {
    pub(crate) instance: Option<[u8; 16]>,
    store: Option<Handle>,
    /// Applies catalog snapshots and write acknowledgements in library-worker order.
    publication: Option<Task<()>>,
    availability: Option<Task<()>>,
    listening_reads: Option<Handle>,
    statistics_reads: Option<Handle>,
    listening_changes: Option<crate::listening::Changes>,
    cache_dir: Option<PathBuf>,
    pub collections: Vec<Collection>,
    pub playlists: Vec<store::Playlist>,
    /// Each subject's artwork candidates, as [`store::artwork`] chooses them.
    artwork: HashMap<Subject, Arc<[ReleaseCoverCandidate]>>,
    /// Advances whenever the candidates are read again, so cover files that
    /// appeared since are found.
    pub artwork_revision: u64,
    /// Issues generations for reading every subject's candidates, so a
    /// burst of scans reads them once.
    artwork_reads: store::Ticket,
    marks: Arc<HashMap<TrackId, Mark>>,
    located: Arc<HashMap<Locator, TrackId>>,
    listening: Arc<HashMap<TrackId, crate::listening::Totals>>,
    listening_locations: Arc<HashMap<Locator, TrackId>>,
    listening_keys: HashMap<TrackId, Locator>,
    scanning: Option<(RootId, store::ScanMode, Arc<AtomicBool>)>,
    pending: VecDeque<(RootId, store::ScanMode)>,
    pub loaded: bool,
    playing_lookup: store::Ticket,
    playing_track: Option<Arc<Track>>,
    playing_disc: Option<store::query::RegisteredDisc>,
    artwork_watch: Option<Task<()>>,
}

impl Catalog {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::open(Store::location(), cx)
    }

    pub(crate) fn open(path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let cache_dir = path.as_ref().map(|p| p.with_file_name("Cache"));
        let mut this = Self {
            instance: None,
            store: path.map(Handle::spawn),
            publication: None,
            availability: None,
            listening_reads: None,
            statistics_reads: None,
            listening_changes: None,
            cache_dir,
            collections: vec![],
            playlists: vec![],
            artwork: HashMap::new(),
            artwork_revision: 0,
            artwork_reads: Default::default(),
            marks: Arc::default(),
            located: Arc::default(),
            listening: Arc::default(),
            listening_locations: Arc::default(),
            listening_keys: HashMap::new(),
            scanning: None,
            pending: VecDeque::new(),
            loaded: false,
            playing_lookup: Default::default(),
            playing_track: None,
            playing_disc: None,
            artwork_watch: None,
        };
        this.load(true, cx);
        this
    }

    pub fn watch_listening(&mut self, updates: crate::listening::Updates, cx: &mut Context<Self>) {
        let Some(store) = self.listening_handle() else {
            return;
        };
        self.listening_changes = Some(updates.changes.clone());
        let pending = updates.changes.pending();
        let changed = updates.changed;
        let notice = updates.error;
        cx.spawn(async move |this, cx| {
            let mut initial = true;
            let mut index_error = None;
            while initial || changed.recv().await.is_ok() {
                let changes = std::mem::take(&mut *pending.lock().unwrap());
                let notice = notice.lock().unwrap().take();
                if this
                    .update(cx, |_, cx| {
                        if let Some(notice) = notice {
                            cx.emit(CatalogEvent::Notice(format!("Listening history: {notice}")));
                        }
                        if changes.iter().any(|c| c.removed) {
                            cx.emit(CatalogEvent::ListeningRemoved);
                        }
                    })
                    .is_err()
                {
                    break;
                }
                let rebuild = initial || changes.iter().any(|c| c.track.is_none() && c.order);
                initial = false;
                let ids =
                    (!rebuild).then(|| changes.iter().filter_map(|c| c.track).collect::<Vec<_>>());
                let rows = if ids.as_ref().is_some_and(Vec::is_empty) {
                    Ok(Vec::new())
                } else {
                    store.call(move |s| s.listening_index(ids)).await
                };
                if this
                    .update(cx, |state, cx| match rows {
                        Ok(rows) => {
                            index_error = None;
                            if rebuild {
                                state.listening = Arc::default();
                                state.listening_locations = Arc::default();
                                state.listening_keys.clear();
                            }
                            for (id, locator, totals) in rows {
                                if let Some(key) = state.listening_keys.remove(&id)
                                    && state.listening_locations.get(&key) == Some(&id)
                                {
                                    Arc::make_mut(&mut state.listening_locations).remove(&key);
                                }
                                if totals.credited_us == 0 {
                                    Arc::make_mut(&mut state.listening).remove(&id);
                                } else {
                                    Arc::make_mut(&mut state.listening).insert(id, totals);
                                    if let Some(locator) = locator {
                                        state.listening_keys.insert(id, locator.clone());
                                        Arc::make_mut(&mut state.listening_locations)
                                            .insert(locator, id);
                                    }
                                }
                            }
                            if rebuild || !changes.is_empty() {
                                cx.emit(CatalogEvent::Listening(changes));
                            }
                        }
                        Err(e) => {
                            initial = true;
                            let message = format!("Listening history: {e:#}");
                            if index_error.as_ref() != Some(&message) {
                                cx.emit(CatalogEvent::Notice(message.clone()));
                                index_error = Some(message);
                            }
                            if !changes.is_empty() {
                                cx.emit(CatalogEvent::Listening(changes));
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
                if initial {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                }
            }
        })
        .detach();
    }
    pub fn listening_handle(&mut self) -> Option<Handle> {
        if self.listening_reads.is_none() {
            self.listening_reads = self
                .store
                .as_ref()
                .map(|s| Handle::spawn(s.path().to_path_buf()));
        }
        self.listening_reads.clone()
    }
    pub fn statistics_handle(&mut self) -> Option<Handle> {
        if self.statistics_reads.is_none() {
            self.statistics_reads = self
                .store
                .as_ref()
                .map(|s| Handle::spawn(s.path().to_path_buf()));
        }
        self.statistics_reads.clone()
    }
    fn refresh_listening_locations(&self) {
        if let Some(changes) = &self.listening_changes {
            changes.publish(crate::listening::Change {
                track: None,
                order: true,
                removed: false,
            });
        }
    }

    pub fn listening_of(&self, track: &Track) -> crate::listening::Totals {
        track
            .library_id
            .or_else(|| self.listening_locations.get(&Locator::of(track)).copied())
            .and_then(|id| self.listening.get(&id).copied())
            .unwrap_or_default()
    }
    pub fn listening_snapshot(&self) -> impl Fn(&Track) -> crate::listening::Totals + Send + use<> {
        let totals = self.listening.clone();
        let located = self.listening_locations.clone();
        move |track| {
            track
                .library_id
                .or_else(|| located.get(&Locator::of(track)).copied())
                .and_then(|id| totals.get(&id).copied())
                .unwrap_or_default()
        }
    }

    /// Reads collections, playlists and marks; optionally rescans every
    /// collection that is online.
    fn load(&mut self, rescan: bool, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        self.request(
            cx,
            |s| {
                Ok((
                    s.list_subjects()?,
                    s.marks()?,
                    s.artwork_revision()?,
                    s.catalog_instance()?,
                ))
            },
            move |c, (listing, marks, artwork_revision, instance), cx| {
                c.instance = Some(instance);
                let subjects = Arc::new(ListedSubjects::from(&listing));
                let paths: Vec<_> = listing
                    .roots
                    .iter()
                    .map(|r| (r.id, r.path.clone()))
                    .collect();
                c.set_roots(listing.roots);
                c.playlists = listing.playlists;
                c.set_marks(marks);
                c.loaded = true;
                c.reload_artwork(cx);
                c.watch_artwork(artwork_revision, cx);
                cx.emit(CatalogEvent::Listed(subjects));
                cx.emit(CatalogEvent::Changed);
                cx.emit(CatalogEvent::Content);
                cx.notify();
                c.availability = Some(cx.spawn(async move |this, cx| {
                    let availability = cx
                        .background_spawn(async move {
                            paths
                                .into_iter()
                                .map(|(id, path)| (id, path.is_dir()))
                                .collect::<Vec<_>>()
                        })
                        .await;
                    let _ = this.update(cx, |c, cx| {
                        for (id, online) in availability {
                            if let Some(collection) =
                                c.collections.iter_mut().find(|c| c.root.id == id)
                            {
                                if collection.online != online {
                                    cx.emit(CatalogEvent::Structure(id));
                                }
                                collection.online = online;
                                if rescan && online {
                                    c.queue_scan(id, store::ScanMode::Discover, cx);
                                }
                            }
                        }
                        if c.collections.iter().any(|r| !r.online) {
                            cx.emit(CatalogEvent::Content);
                        }
                        cx.notify();
                    });
                }));
            },
        );
    }

    /// Also observes edits made by the headless editor in another process.
    /// A single scalar read runs on the catalog worker; idle artwork never
    /// triggers directory enumeration, image verification or browser refresh.
    fn watch_artwork(&mut self, mut seen: i64, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.artwork_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let Ok(revision) = store.call(|s| s.artwork_revision()).await else {
                    continue;
                };
                if revision != seen {
                    seen = revision;
                    if this
                        .update(cx, |c, cx| {
                            c.artwork_revision += 1;
                            cx.emit(CatalogEvent::ArtworkChanged);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
    }
    fn set_roots(&mut self, roots: Vec<store::Root>) {
        let previous = std::mem::take(&mut self.collections);
        self.collections = roots
            .into_iter()
            .map(|root| {
                let old = previous.iter().find(|c| c.root.id == root.id);
                Collection {
                    online: old.is_none_or(|c| c.online),
                    status: old.and_then(|c| c.status),
                    root,
                }
            })
            .collect();
    }
    /// Reads every subject's candidates again, after the library itself was
    /// read, and looks for cover files anew. Artwork is derived presentation:
    /// while it is read, and if reading it fails, the previous candidates
    /// stay, and nothing else waits for it.
    fn reload_artwork(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let generation = self.artwork_reads.next();
        let pending = store.query(&self.artwork_reads, generation, |s| {
            Ok((s.playlist_artwork(None)?, s.collection_artwork()?))
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |c, cx| match result {
                Ok((playlists, collections)) if c.artwork_reads.is_current(generation) => {
                    c.artwork.clear();
                    c.replace_artwork(|_| false, playlists, Subject::Playlist);
                    c.replace_artwork(|_| false, collections, Subject::Collection);
                    c.artwork_revision += 1;
                    cx.notify();
                }
                Ok(_) => {}
                Err(e) if store::is_canceled(&e) => {}
                Err(e) => eprintln!("Playlist and collection artwork: {e:#}"),
            });
        })
        .detach();
    }
    /// Reads one playlist's candidates again after an edit that committed.
    fn refresh_playlist_artwork(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let pending = store.call(move |s| s.playlist_artwork(Some(id)));
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |c, cx| match result {
                Ok(artwork) => {
                    c.replace_artwork(|s| s == Subject::Playlist(id), artwork, Subject::Playlist);
                    cx.notify();
                }
                Err(e) => eprintln!("Playlist artwork: {e:#}"),
            });
        })
        .detach();
    }
    /// Replaces the candidates of the subjects `replaced` selects.
    fn replace_artwork(
        &mut self,
        replaced: impl Fn(Subject) -> bool,
        artwork: Vec<(i64, Vec<ReleaseCoverCandidate>)>,
        subject: fn(i64) -> Subject,
    ) {
        self.artwork.retain(|s, _| !replaced(*s));
        self.artwork.extend(
            artwork
                .into_iter()
                .map(|(id, sources)| (subject(id), sources.into())),
        );
    }
    /// The releases whose covers can stand for `subject`, in owned order.
    pub fn artwork(&self, subject: Subject) -> Arc<[ReleaseCoverCandidate]> {
        self.artwork.get(&subject).cloned().unwrap_or_default()
    }
    fn set_marks(&mut self, marks: Vec<store::TrackMark>) {
        self.marks = Arc::default();
        self.located = Arc::default();
        self.apply_marks(marks);
    }
    fn apply_marks(&mut self, marks: Vec<store::TrackMark>) {
        for (id, locator, mark) in marks {
            if mark == Mark::default() {
                Arc::make_mut(&mut self.marks).remove(&id);
                if let Some(locator) = locator {
                    Arc::make_mut(&mut self.located).remove(&locator);
                }
            } else {
                Arc::make_mut(&mut self.marks).insert(id, mark);
                if let Some(locator) = locator {
                    Arc::make_mut(&mut self.located).insert(locator, id);
                }
            }
        }
    }
    /// Resolve a physical queue entry once for all indexed browser headers.
    pub fn index_playing(
        &mut self,
        track: Option<Arc<Track>>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        if !refresh && self.playing_track == track {
            return;
        }
        let revision = self.playing_lookup.next();
        self.playing_track = track.clone();
        self.playing_disc = None;
        let (Some(store), Some(track)) = (&self.store, track) else {
            return;
        };
        let lookup = store.query(&self.playing_lookup, revision, move |s| {
            s.registered_disc(&track)
        });
        cx.spawn(async move |this, cx| {
            let disc = lookup.await.unwrap_or_default();
            let _ = this.update(cx, |c, cx| {
                if c.playing_lookup.is_current(revision) {
                    c.playing_disc = disc;
                    cx.emit(CatalogEvent::PlayingDisc { refresh });
                }
            });
        })
        .detach();
    }

    pub fn playing_disc(&self, track: &Track) -> Option<&store::query::RegisteredDisc> {
        self.playing_track.as_ref().filter(|t| t.same_item(track))?;
        self.playing_disc.as_ref()
    }

    pub fn collection(&self, id: RootId) -> Option<&Collection> {
        self.collections.iter().find(|c| c.root.id == id)
    }
    pub fn playlist(&self, id: PlaylistId) -> Option<&store::Playlist> {
        self.playlists.iter().find(|p| p.id == id)
    }
    /// Whether a playlist or collection is in the library.
    pub fn exists(&self, subject: Subject) -> bool {
        match subject {
            Subject::Playlist(id) => self.playlist(id).is_some(),
            Subject::Collection(id) => self.collection(id).is_some(),
        }
    }

    pub fn mark(&self, id: TrackId) -> Mark {
        self.marks.get(&id).copied().unwrap_or_default()
    }
    /// The marks of a track met while browsing.
    pub fn mark_of(&self, t: &Track) -> Mark {
        if let Some(id) = t.library_id {
            return self.mark(id);
        }
        if self.located.is_empty() {
            return Mark::default();
        }
        self.located
            .get(&Locator::of(t))
            .map_or_else(Mark::default, |id| self.mark(*id))
    }

    pub fn folder_marks(&self) -> impl Fn(&Track) -> Mark + use<> {
        let (located, marks) = (self.located.clone(), self.marks.clone());
        move |t| {
            located
                .get(&Locator::of(t))
                .and_then(|id| marks.get(id))
                .copied()
                .unwrap_or_default()
        }
    }

    /// Submit immediately so the store sees input order. Publish on the foreground
    /// in the same order, even when several completed replies are ready together.
    fn request<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&mut Store) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let Some(store) = &self.store else {
            cx.emit(CatalogEvent::Notice("The library is unavailable.".into()));
            return;
        };
        let response = store.call(job);
        let previous = self.publication.take();
        self.publication = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = response.await;
            let _ = this.update(cx, |c, cx| match result {
                Ok(value) => done(c, value, cx),
                Err(e) => cx.emit(CatalogEvent::Notice(format!("{e:#}"))),
            });
        }));
    }

    fn edit_marks(
        &mut self,
        targets: Targets,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Store, &[TrackId]) -> anyhow::Result<()> + Send + 'static,
    ) {
        self.request(
            cx,
            move |s| {
                let ids = targets.resolve(s)?;
                edit(s, &ids)?;
                s.marks_for(&ids)
            },
            |c, marks, cx| {
                let mut changes = MarkChanges::default();
                for (id, locator, mark) in &marks {
                    let before = c.mark(*id);
                    if before != *mark && changes.ids.insert(*id) {
                        changes.transitions.push((before, *mark));
                        changes.locators.extend(locator.iter().cloned());
                    }
                }
                c.apply_marks(marks);
                if !changes.ids.is_empty() {
                    cx.emit(CatalogEvent::Marks(changes));
                }
            },
        );
    }

    /// Runs a playlist edit. Once it commits, the playlists are read again
    /// and the edited playlist's artwork is refreshed separately, so a
    /// failure there cannot turn a committed edit into a reported failure.
    fn edit_playlist<T: Send + 'static>(
        &mut self,
        source: Option<PlaylistSource>,
        change: PlaylistEdit,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Store, Vec<TrackId>) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) -> PlaylistId + 'static,
    ) {
        self.request(
            cx,
            move |s| {
                let (mut adopted_files, mut marks) = (HashSet::new(), Vec::new());
                let ids = match source {
                    Some(PlaylistSource::Selection(Targets::Tracks(tracks))) => {
                        let ids = s.resolve_tracking_files(&tracks, |key| {
                            adopted_files.insert(key.to_owned());
                        })?;
                        marks = s.marks_for(&ids)?;
                        ids
                    }
                    Some(source) => source.resolve(s)?,
                    None => Vec::new(),
                };
                let value = edit(s, ids)?;
                Ok((value, s.playlists()?, marks, adopted_files))
            },
            move |c, (value, playlists, marks, adopted_files), cx| {
                c.apply_marks(marks);
                c.playlists = playlists;
                let id = done(c, value, cx);
                if matches!(change, PlaylistEdit::Created) {
                    cx.emit(CatalogEvent::Created(id));
                }
                if !matches!(change, PlaylistEdit::Metadata) {
                    c.refresh_playlist_artwork(id, cx);
                }
                let entries = match change {
                    PlaylistEdit::Entries(removed) => Some(PlaylistEntriesChange {
                        removed,
                        adopted_files,
                    }),
                    _ => None,
                };
                cx.emit(CatalogEvent::PlaylistChanged { id, entries });
                cx.notify();
            },
        );
    }

    /// Likes every target, or unlikes them all when all are liked.
    pub fn toggle_like(&mut self, targets: Targets, cx: &mut Context<Self>) {
        self.edit_marks(targets, cx, Store::toggle_liked);
    }
    pub fn all_liked(&self, targets: &Targets) -> bool {
        match targets {
            Targets::Tracks(t) => !t.is_empty() && t.iter().all(|t| self.mark_of(t).liked),
            Targets::Keys(scope, k) if !scope.keys_are_entries() => {
                !k.is_empty() && k.iter().all(|id| self.mark(*id).liked)
            }
            Targets::Keys(..) => false,
        }
    }
    pub fn set_liked(&mut self, targets: Targets, liked: bool, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        self.edit_marks(targets, cx, move |s, ids| s.set_liked(ids, liked));
    }
    pub fn rate(&mut self, targets: Targets, stars: u8, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        self.edit_marks(targets, cx, move |s, ids| s.set_rating(ids, stars));
    }

    pub fn add_to_playlist(
        &mut self,
        id: PlaylistId,
        source: impl Into<PlaylistSource>,
        cx: &mut Context<Self>,
    ) {
        let source = source.into();
        if !source.can_append_to(id) {
            return;
        }
        self.edit_playlist(
            Some(source),
            PlaylistEdit::Entries(Vec::new()),
            cx,
            move |s, ids| s.add_entries(id, &ids, None).map(|_| id),
            |_, id, _| id,
        );
    }

    pub fn new_playlist(&mut self, targets: Targets, cx: &mut Context<Self>) {
        self.create_playlist(targets.into(), "New Playlist".into(), cx);
    }

    pub fn create_playlist(
        &mut self,
        source: PlaylistSource,
        suggested: String,
        cx: &mut Context<Self>,
    ) {
        self.edit_playlist(
            Some(source),
            PlaylistEdit::Created,
            cx,
            move |s, ids| {
                let name = s.unique_playlist_name(&suggested)?;
                s.create_playlist(&name, &ids)
            },
            |_, id, _| id,
        );
    }
    pub fn rename_playlist(&mut self, id: PlaylistId, name: String, cx: &mut Context<Self>) {
        if name.trim().is_empty() || self.playlist(id).is_some_and(|p| p.name == name.trim()) {
            return;
        }
        self.edit_playlist(
            None,
            PlaylistEdit::Metadata,
            cx,
            move |s, _| s.rename_playlist(id, &name),
            move |_, _, _| id,
        );
    }
    pub fn delete_playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        self.edit_playlist(
            None,
            PlaylistEdit::Metadata,
            cx,
            move |s, _| s.delete_playlist(id),
            move |c, _, cx| {
                c.artwork.remove(&Subject::Playlist(id));
                cx.emit(CatalogEvent::Removed(Subject::Playlist(id)));
                id
            },
        );
    }
    pub fn duplicate_playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) {
        let destination = crate::artwork::identity::authority(cx)
            .map(|authority| authority.update(cx, |s, _| s.duplicate(Subject::Playlist(id))));
        let base = self
            .playlist(id)
            .map_or_else(|| "Playlist".into(), |p| format!("{} Copy", p.name));
        self.edit_playlist(
            None,
            PlaylistEdit::Created,
            cx,
            move |s, _| {
                let name = s.unique_playlist_name(&base)?;
                let copy = s.duplicate_playlist(id, &name)?;
                if let Some(destination) = destination {
                    let _ = destination.send(Subject::Playlist(copy));
                }
                Ok(copy)
            },
            move |c, copy, _| {
                // Until its own are read, the copy shows the original's
                // artwork, which is the same.
                if let Some(artwork) = c.artwork.get(&Subject::Playlist(id)).cloned() {
                    c.artwork.insert(Subject::Playlist(copy), artwork);
                }
                copy
            },
        );
    }
    pub fn remove_entries(&mut self, id: PlaylistId, entries: Vec<i64>, cx: &mut Context<Self>) {
        self.edit_playlist(
            None,
            PlaylistEdit::Entries(entries.clone()),
            cx,
            move |s, _| s.remove_entries(id, &entries),
            move |_, _, _| id,
        );
    }
    pub fn move_entries(
        &mut self,
        id: PlaylistId,
        entries: Vec<i64>,
        before: Option<store::EntryId>,
        cx: &mut Context<Self>,
    ) {
        self.edit_playlist(
            None,
            PlaylistEdit::Entries(Vec::new()),
            cx,
            move |s, _| s.move_entries(id, &entries, before),
            move |_, _, _| id,
        );
    }

    /// Browsing presents the catalog snapshot. Source-accurate actions resolve
    /// their own availability, including detached media checks.
    pub(crate) fn view_rows(
        &self,
        scope: Scope,
        keys: Vec<i64>,
        ticket: &store::Ticket,
        generation: u64,
    ) -> impl Future<Output = anyhow::Result<Vec<Row>>> + use<> {
        let pending = self
            .store
            .as_ref()
            .map(|s| s.query(ticket, generation, move |s| s.rows(scope, &keys)));
        let offline = self.offline_roots();
        async move {
            let mut rows = pending
                .ok_or_else(|| anyhow::anyhow!("The library is unavailable."))?
                .await?;
            for row in &mut rows {
                row.available = Self::catalog_available(row, &offline);
            }
            Ok(rows)
        }
    }

    pub(crate) fn folder_catalog_rows(
        &self,
        tracks: Vec<Arc<Track>>,
        ticket: &store::Ticket,
        generation: u64,
    ) -> impl Future<Output = anyhow::Result<([u8; 16], Vec<Option<Row>>)>> + use<> {
        let pending = self.store.as_ref().map(|store| {
            store.query(ticket, generation, move |s| {
                Ok((s.catalog_instance()?, s.preview_rows(&tracks)?))
            })
        });
        let offline = self.offline_roots();
        async move {
            let (catalog, mut rows) = pending
                .ok_or_else(|| anyhow::anyhow!("The library is unavailable."))?
                .await?;
            for row in rows.iter_mut().flatten() {
                row.available = Self::catalog_available(row, &offline);
            }
            Ok((catalog, rows))
        }
    }

    fn rows(
        &self,
        scope: Scope,
        keys: Vec<i64>,
        ticket: &store::Ticket,
        generation: u64,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<Vec<Row>>> + use<> {
        let rows = self.view_rows(scope, keys, ticket, generation);
        let ticket = ticket.clone();
        let background = cx.background_executor().clone();
        async move {
            let mut rows = rows.await?;
            background
                .spawn(async move {
                    let mut files = store::DetachedFiles::default();
                    for row in &mut rows {
                        if !ticket.is_current(generation) {
                            return Err(store::Canceled.into());
                        }
                        row.available = row.available
                            && files.available(row)
                            && (scope != Scope::RecentlyPlayed || row.track.source.is_file());
                    }
                    Ok(rows)
                })
                .await
        }
    }

    /// Capture order once. Only one batch of database rows and availability
    /// evidence is retained alongside the queue's shared track descriptors.
    pub fn listening_list(
        &self,
        list: ListeningList,
        chosen: Option<i64>,
        ticket: store::Ticket,
        generation: u64,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<(Selection, usize, usize)>> + use<> {
        let handle = self.handle();
        let offline = self.offline_roots();
        let source = list.source(self);
        cx.background_spawn(async move {
            let store = handle.ok_or_else(|| anyhow::anyhow!("The library is unavailable."))?;
            let (selection, start, skipped) = list
                .resolve(store, chosen, ticket, generation, offline)
                .await?;
            Ok((selection.named(source), start, skipped))
        })
    }

    fn offline_roots(&self) -> HashSet<RootId> {
        self.collections
            .iter()
            .filter(|c| !c.online)
            .map(|c| c.root.id)
            .collect()
    }

    fn catalog_available(row: &Row, offline: &HashSet<RootId>) -> bool {
        row.available
            && !row.root.is_some_and(|id| offline.contains(&id))
            && !row.source_root.is_some_and(|id| offline.contains(&id))
    }

    fn available(row: &Row, offline: &HashSet<RootId>, files: &mut store::DetachedFiles) -> bool {
        Self::catalog_available(row, offline) && files.available(row)
    }

    pub fn queue_selection(
        &self,
        targets: Targets,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<Selection>> + use<> {
        let (tracks, pending) = match targets {
            Targets::Tracks(tracks) => (tracks, None),
            Targets::Keys(scope, keys) => (
                Vec::new(),
                Some((
                    scope,
                    self.rows(scope, keys, &store::Ticket::default(), 0, cx),
                )),
            ),
        };
        async move {
            match pending {
                None => Ok(TrackList::from(tracks).into()),
                Some((scope, rows)) => Ok(Selection::from_rows(
                    scope,
                    rows.await?.into_iter().filter(|r| r.available),
                )),
            }
        }
    }
    /// Resolve an authored sequence independently of the visible search, sort
    /// and loaded page. Unregistered music is read from its own directory.
    pub async fn program(
        catalog: Entity<Self>,
        track: Arc<Track>,
        context: DiscContext,
        ticket: crate::store::Ticket,
        generation: u64,
        cx: &AsyncApp,
    ) -> anyhow::Result<TrackList> {
        if !context.allows(&track) {
            return Ok(Arc::default());
        }
        let store = catalog.read_with(cx, |c, _| c.handle());
        if let Some(store) = store {
            let target = track.clone();
            if let Some(disc) = store.call(move |s| s.registered_disc(&target)).await? {
                let tracks = Self::album_tracks(catalog, disc.album, cx).await?;
                if tracks
                    .iter()
                    .any(|t| t.same_item(&track) && context.allows(t))
                {
                    return Ok(tracks);
                }
                return Ok(Arc::default());
            }
        }
        let anchor = track.disc.as_ref().map_or(&track.source, |d| &d.sheet);
        let folder = anchor
            .parent()
            .ok_or_else(|| anyhow::anyhow!("The CD folder is unavailable."))?
            .to_owned();
        let cache_dir = catalog.read_with(cx, |c, _| c.cache_dir.clone());
        cx.background_spawn(async move {
            let cache = cache_dir.and_then(|dir| Cache::open(&dir).ok());
            crate::discovery::local_program(&folder, &track, context, cache.as_ref(), &|| {
                ticket.is_current(generation)
            })
            .map(|program| program.tracks)
        })
        .await
    }
    pub async fn album_tracks(
        catalog: Entity<Self>,
        album: store::AlbumId,
        cx: &AsyncApp,
    ) -> anyhow::Result<TrackList> {
        Self::authored_tracks(catalog, Scope::Album(album), cx).await
    }
    /// The available tracks of an indexed disc, or of every disc of a
    /// release with [`Scope::Release`], in authored order.
    pub async fn authored_tracks(
        catalog: Entity<Self>,
        scope: Scope,
        cx: &AsyncApp,
    ) -> anyhow::Result<TrackList> {
        let store = catalog
            .read_with(cx, |c, _| c.handle())
            .ok_or_else(|| anyhow::anyhow!("The library is unavailable."))?;
        let keys = store.call(move |s| s.disc_keys(scope)).await?;
        catalog
            .read_with(cx, |c, cx| {
                c.queue_selection(Targets::Keys(scope, keys), cx)
            })
            .await
            .map(|selection| selection.tracks)
    }
    pub fn handle(&self) -> Option<Handle> {
        self.store.clone()
    }

    // Collections

    pub fn add_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.request(
            cx,
            move |s| {
                let id = s.add_root(&path)?;
                Ok((id, s.roots()?))
            },
            |c, (id, roots), cx| {
                c.set_roots(roots);
                c.rescan(id, cx);
                cx.emit(CatalogEvent::Changed);
                cx.notify();
            },
        );
    }
    pub fn rename_root(&mut self, id: RootId, name: String, cx: &mut Context<Self>) {
        if name.trim().is_empty()
            || self
                .collection(id)
                .is_none_or(|c| c.root.name == name.trim())
        {
            return;
        }
        self.request(
            cx,
            move |s| {
                s.rename_root(id, &name)?;
                s.roots()
            },
            |c, roots, cx| {
                c.set_roots(roots);
                cx.emit(CatalogEvent::Changed);
                cx.notify();
            },
        );
    }

    pub fn remove_root(&mut self, id: RootId, cx: &mut Context<Self>) {
        self.pending.retain(|(r, _)| *r != id);
        if let Some((root, _, alive)) = &self.scanning
            && *root == id
        {
            alive.store(false, Ordering::SeqCst);
        }
        self.request(
            cx,
            move |s| {
                s.remove_root(id)?;
                Ok((s.roots()?, s.marks()?))
            },
            move |c, (roots, marks), cx| {
                c.set_roots(roots);
                c.set_marks(marks);
                c.reload_artwork(cx);
                cx.emit(CatalogEvent::Removed(Subject::Collection(id)));
                c.refresh_listening_locations();
                cx.emit(CatalogEvent::Changed);
                cx.emit(CatalogEvent::Content);
                cx.emit(CatalogEvent::Structure(id));
                cx.notify();
            },
        );
    }
    pub fn is_scanning(&self, id: RootId) -> bool {
        self.scanning.as_ref().is_some_and(|(r, _, _)| *r == id)
            || self.pending.iter().any(|(r, _)| *r == id)
    }
    /// Queues a scan. Scans run one at a time on their own thread and
    /// connection; the interface stays responsive and browsable throughout.
    pub fn rescan(&mut self, id: RootId, cx: &mut Context<Self>) {
        self.queue_scan(id, store::ScanMode::Verify, cx);
    }

    fn queue_scan(&mut self, id: RootId, mode: store::ScanMode, cx: &mut Context<Self>) {
        if let Some((_, queued)) = self.pending.iter_mut().find(|(root, _)| *root == id) {
            if mode == store::ScanMode::Verify {
                *queued = mode;
            }
            return;
        }
        if let Some((active, active_mode, _)) = &self.scanning
            && *active == id
            && (*active_mode == store::ScanMode::Verify || mode == store::ScanMode::Discover)
        {
            return;
        }
        self.pending.push_back((id, mode));
        if let Some(c) = self.collections.iter_mut().find(|c| c.root.id == id) {
            c.status = Some(ScanStatus::Waiting);
        }
        self.next_scan(cx);
        cx.notify();
    }
    fn next_scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning.is_some() {
            return;
        }
        let (Some((id, mode)), Some(store)) = (self.pending.pop_front(), self.store.clone()) else {
            return;
        };
        let alive = Arc::new(AtomicBool::new(true));
        self.scanning = Some((id, mode, alive.clone()));
        let path = store.path().to_owned();
        let cache_dir = self.cache_dir.clone();
        let (tx, rx) =
            async_channel::bounded::<Result<Progress, anyhow::Result<store::Summary>>>(4);
        std::thread::Builder::new()
            .name("dekzer-indexer".into())
            .spawn(move || {
                let result = (|| {
                    let mut store = Store::open(&path)?;
                    let cache = cache_dir.and_then(|d| Cache::open(&d).ok());
                    store::scan_root(
                        &mut store,
                        id,
                        cache.as_ref(),
                        mode,
                        &|| alive.load(Ordering::SeqCst),
                        &mut |p| {
                            let _ = tx.send_blocking(Ok(p));
                        },
                    )
                })();
                let _ = tx.send_blocking(Err(result));
            })
            .expect("start library indexer");
        cx.spawn(async move |this, cx| {
            let mut last_refresh = std::time::Instant::now();
            while let Ok(message) = rx.recv().await {
                let finished = message.is_err();
                let refresh = match &message {
                    Ok(Progress::Indexed(_)) | Err(_) => true,
                    Ok(Progress::Reading { done, total }) => {
                        done == total || last_refresh.elapsed().as_millis() > 750
                    }
                    Ok(Progress::Walking) => false,
                };
                if refresh {
                    last_refresh = std::time::Instant::now();
                }
                let _ = this.update(cx, |c, cx| c.scan_progress(id, message, refresh, cx));
                if finished {
                    break;
                }
            }
        })
        .detach();
    }
    fn scan_progress(
        &mut self,
        id: RootId,
        message: Result<Progress, anyhow::Result<store::Summary>>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let status = match &message {
            Ok(Progress::Walking) => Some(ScanStatus::Walking),
            Ok(Progress::Indexed(s)) => Some(ScanStatus::Indexed { tracks: s.tracks }),
            Ok(Progress::Reading { done, total }) => Some(ScanStatus::Reading {
                done: *done,
                total: *total,
            }),
            Err(_) => None,
        };
        if let Some(c) = self.collections.iter_mut().find(|c| c.root.id == id) {
            c.status = status;
        }
        if let Err(result) = message {
            self.scanning = None;
            // Scan transactions can commit file moves before later phases finish,
            // including when a scan is canceled.
            self.refresh_listening_locations();
            cx.emit(CatalogEvent::Structure(id));
            match result {
                Ok(summary) if summary.ambiguous > 0 => cx.emit(CatalogEvent::Notice(format!(
                    "{} moved or copied files could not be matched with certainty. Their earlier entries are kept as missing.",
                    summary.ambiguous
                ))),
                Err(e) if !store::is_canceled(&e) => {
                    cx.emit(CatalogEvent::Notice(format!("Library scan failed: {e:#}")))
                }
                _ => {}
            }
            self.load(false, cx);
            self.next_scan(cx);
        } else if let Ok(Progress::Indexed(summary)) = message {
            self.refresh_listening_locations();
            if !summary.relocated_folders.is_empty() {
                cx.emit(CatalogEvent::SourcesMoved(summary.relocated_folders));
            }
        }
        if refresh {
            cx.emit(CatalogEvent::Content);
        }
        cx.notify();
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        if let Some((_, _, active)) = &self.scanning {
            active.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mark, MarkChanges};
    use crate::store::Term;

    #[test]
    #[ignore = "requires a private Windows desktop"]
    fn completed_physical_mark_writes_publish_every_transition_in_input_order() {
        use super::{Catalog, CatalogEvent, Targets, Track};
        use gpui_kit::*;
        use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

        let profile = tempfile::tempdir().unwrap();
        let music = profile.path().join("Recording.wav");
        crate::audio::tests::fixture(&music, 48_000, 4_800);
        let database = profile.path().join("library.sqlite3");
        let target = Targets::Tracks(vec![Arc::new(Track::file(music))]);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let received = observed.clone();
        gpui_kit::application().run(move |cx| {
            let catalog = cx.new(|cx| Catalog::open(Some(database), cx));
            let subscription = cx.subscribe(&catalog, move |_, event, _| match event {
                CatalogEvent::Marks(changes) => received.borrow_mut().extend(
                    changes
                        .transitions
                        .iter()
                        .map(|(_, m)| Ok((m.liked, m.rating))),
                ),
                CatalogEvent::Notice(message) => received.borrow_mut().push(Err(message.clone())),
                _ => {}
            });
            let last = catalog.update(cx, |c, cx| {
                c.rate(target.clone(), 2, cx);
                c.toggle_like(target.clone(), cx);
                c.rate(target.clone(), 6, cx); // A rejected write must not skip the following reply.
                c.rate(target.clone(), 5, cx);
                c.toggle_like(target.clone(), cx);
                c.rate(target, 1, cx);

                // Keep the foreground in this turn until the real store worker has
                // finished all writes. Every acknowledgement is ready at once.
                let (done, fence) = std::sync::mpsc::channel();
                let _reply = c.handle().unwrap().call(move |_| Ok(done.send(())?));
                fence.recv_timeout(Duration::from_secs(5)).unwrap();
                c.publication.take().unwrap()
            });
            cx.spawn(async move |cx| {
                last.await;
                cx.update(|cx| {
                    drop(subscription);
                    drop(catalog);
                    cx.quit();
                });
            })
            .detach();
        });
        assert_eq!(
            *observed.borrow(),
            [
                Ok((false, 2)),
                Ok((true, 2)),
                Err("A rating has at most five stars".into()),
                Ok((true, 5)),
                Ok((false, 5)),
                Ok((false, 1)),
            ]
        );
    }

    #[test]
    fn mark_edits_only_invalidate_filters_whose_membership_can_change() {
        let changes = MarkChanges {
            transitions: vec![(
                Mark {
                    liked: true,
                    rating: 3,
                },
                Mark {
                    liked: true,
                    rating: 4,
                },
            )],
            ..Default::default()
        };
        assert!(changes.ratings_changed());
        assert!(!changes.likes_changed());
        assert!(changes.changes_filter(&Term::parse("rating:4")));
        for filter in [
            "",
            "title:Opening",
            "liked:true",
            "rating:0",
            "rating:3",
            "rating:5",
        ] {
            assert!(!changes.changes_filter(&Term::parse(filter)), "{filter}");
        }
        let removed = MarkChanges {
            transitions: vec![(
                Mark {
                    liked: true,
                    rating: 3,
                },
                Mark::default(),
            )],
            ..Default::default()
        };
        assert!(removed.changes_filter(&Term::parse("liked:false")));
        assert!(removed.changes_filter(&Term::parse("rating:0")));
    }
}
