//! A disc has an authored CUE program, or a tagged album in one folder.
//! Two identically titled rips in different folders remain distinct.
use crate::playback_indicator::{AncestorPlayback, Playback, SLOT, icon_slot};
use crate::{
    artwork::{
        ThumbnailSource,
        cover::{CoverQuery, FolderCover, Subject, View},
    },
    library::{self, Track},
    store::{AlbumId, AlbumRow, Mark, PlaylistId, RootId, Term},
    table::{
        ARTIST_FIELDS, ColumnInteraction, ContextKind, Field, Layout, SHELF_FIELDS, TableColumns,
        Viewport, reselect,
    },
    theme::materials,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, h_flex,
        table::{Column, ColumnSort, TableDelegate, TableState},
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Tracks,
    Albums,
    Tree,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseLayout {
    #[default]
    Automatic,
    Single,
    Two,
}
impl ReleaseLayout {
    pub const OPTIONS: [(Self, &'static str); 3] = [
        (Self::Automatic, "Automatic"),
        (Self::Single, "Single column"),
        (Self::Two, "Two columns"),
    ];
}

/// How collections are presented and which physical folders include descendants.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPrefs {
    pub mode: ViewMode,
    /// Whether Tracks groups a collection's recordings by release. Tracks
    /// is a flat table unless the listener groups it.
    pub grouped: bool,
    pub release_layout: ReleaseLayout,
    pub subfolders: Vec<SubfolderRule>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubfolderRule {
    pub path: PathBuf,
    pub include: bool,
}
/// Remembered folder choices beyond this many forget the oldest.
const RULES: usize = 256;
impl ViewPrefs {
    /// Whether `folder` is browsed with its subfolders: the choice made for
    /// it or its nearest ancestor, or not.
    pub fn includes_subfolders(&self, folder: &Path) -> bool {
        self.subfolder_rule(folder).is_some_and(|r| r.include)
    }
    pub fn subfolder_rule(&self, folder: &Path) -> Option<&SubfolderRule> {
        self.subfolders
            .iter()
            .filter(|r| library::within(folder, &r.path))
            .max_by_key(|r| r.path.as_os_str().len())
    }
    /// Records a choice for `folder` and everything beneath it, replacing
    /// earlier choices made inside it.
    pub fn set_subfolders(&mut self, folder: &Path, include: bool) {
        self.subfolders
            .retain(|r| !library::within(&r.path, folder));
        self.subfolders.push(SubfolderRule {
            path: folder.to_owned(),
            include,
        });
        let excess = self.subfolders.len().saturating_sub(RULES);
        self.subfolders.drain(..excess);
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DiscId {
    Cue(PathBuf),
    Album(PathBuf, String, Option<u32>),
    /// A disc of a registered collection.
    Library(AlbumId),
}
impl DiscId {
    pub fn of(t: &Track) -> Self {
        match &t.disc {
            Some(d) => Self::Cue(d.sheet.clone()),
            None => Self::Album(
                t.source.parent().unwrap_or(Path::new("")).into(),
                t.album.clone(),
                t.disc_number,
            ),
        }
    }
    pub fn contains(&self, t: &Track) -> bool {
        match (self, &t.disc) {
            (Self::Cue(p), Some(d)) => p == &d.sheet,
            (Self::Album(p, album, n), None) => {
                t.source.parent() == Some(p) && album == &t.album && *n == t.disc_number
            }
            _ => false,
        }
    }
    pub fn album(&self) -> Option<AlbumId> {
        match self {
            Self::Library(id) => Some(*id),
            _ => None,
        }
    }
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Self::Cue(sheet) => sheet.parent(),
            Self::Album(folder, ..) => Some(folder),
            Self::Library(_) => None,
        }
    }
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Cue(a), Self::Cue(b)) => crate::places::same_path(a, b),
            (Self::Album(a, title, number), Self::Album(b, other_title, other_number)) => {
                title == other_title && number == other_number && crate::places::same_path(a, b)
            }
            _ => self == other,
        }
    }
}

/// A disc's place in a release of several discs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Membership {
    /// The release's first disc, which identifies it.
    pub key: DiscId,
    pub title: String,
    pub number: u32,
    /// What this disc adds to the release title, such as `Filthy Kicks`.
    pub subtitle: String,
}

/// A page within a collection: one CD, or every CD of a release.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Page {
    Disc(DiscId),
    /// Identified by its first disc.
    Release(DiscId),
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Disc {
    pub tracks: Vec<Arc<Track>>,
    pub id: DiscId,
    pub root: Option<RootId>,
    pub title: String,
    album_artist: Option<String>,
    pub folder: PathBuf,
    pub(crate) folder_cover: Option<FolderCover>,
    cue_image: Option<PathBuf>,
    year: Option<u32>,
    pub(crate) heading_year: Option<u32>,
    number: Option<u32>,
    format: String,
    pub count: usize,
    duration: f64,
    complete: bool,
    pub release: Option<Arc<Membership>>,
}

/// The discs of the release whose first disc is `key`, in disc order.
pub fn release_discs(discs: &[Arc<Disc>], key: &DiscId) -> Vec<Arc<Disc>> {
    let mut found: Vec<_> = discs
        .iter()
        .filter(|d| d.release.as_ref().is_some_and(|m| m.key.same(key)))
        .cloned()
        .collect();
    found.sort_by_key(|d| d.release.as_ref().map(|m| m.number));
    found
}

/// Which programs supply rows for this physical folder projection.
pub fn folder_discs(programs: &[Arc<Disc>], page: Option<&Page>, grouped: bool) -> Vec<Arc<Disc>> {
    match page {
        Some(Page::Disc(id)) => programs.iter().filter(|d| d.id.same(id)).cloned().collect(),
        Some(Page::Release(key)) => release_discs(programs, key),
        None if grouped => crate::release::ordered(
            programs
                .iter()
                .map(|d| d.release.as_ref().map(|m| (&m.key, m.number))),
        )
        .iter()
        .flat_map(|group| group.indices())
        .map(|&i| programs[i].clone())
        .collect(),
        None if is_single_disc(programs) => programs.to_vec(),
        None => vec![],
    }
}

pub fn is_single_disc(programs: &[Arc<Disc>]) -> bool {
    programs.len() == 1
        && programs[0]
            .tracks
            .first()
            .is_some_and(|t| t.has_disc_context())
}

fn agreed_credit<'a>(credits: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    let mut present = credits.into_iter().flatten();
    let name = present.next()?;
    let key = name.to_lowercase();
    present
        .all(|credit| credit.to_lowercase() == key)
        .then(|| name.to_owned())
}

/// A row in a browser directory.
#[derive(Clone, Serialize, Deserialize)]
pub enum Shelf {
    Disc(Arc<Disc>),
    Release(Arc<Release>),
    Link(ShelfLink, String),
    /// An artist in the Artists list.
    Artist(Arc<crate::store::ArtistRow>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShelfLink {
    Collection(RootId),
    Playlist(PlaylistId),
}
impl ShelfLink {
    pub fn location(self) -> crate::browser::Location {
        use crate::browser::Location;
        match self {
            Self::Collection(id) => Location::Library(Some(id)),
            Self::Playlist(id) => Location::Playlist(id),
        }
    }
    pub fn subject(self) -> crate::artwork::identity::Subject {
        use crate::artwork::identity::Subject;
        match self {
            Self::Collection(id) => Subject::Collection(id),
            Self::Playlist(id) => Subject::Playlist(id),
        }
    }
}
impl Shelf {
    pub fn key(&self) -> crate::table::RowKey {
        match self {
            Self::Disc(d) => crate::table::RowKey::Disc(d.id.clone()),
            Self::Release(r) => crate::table::RowKey::Release(r.key.clone()),
            Self::Link(link, _) => crate::table::RowKey::Link(*link),
            Self::Artist(artist) => crate::table::RowKey::Artist(artist.id),
        }
    }

    /// Where activating the row goes, for rows that name another destination.
    pub fn destination(&self) -> Option<crate::browser::Location> {
        match self {
            Self::Link(link, _) => Some(link.location()),
            Self::Artist(artist) => Some(crate::browser::Location::Artist {
                id: artist.id,
                name: artist.name.clone(),
            }),
            Self::Disc(_) | Self::Release(_) => None,
        }
    }
}

/// The discs of one release as the Releases list shows them.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Release {
    pub key: DiscId,
    pub title: String,
    pub discs: Vec<Arc<Disc>>,
    folder: PathBuf,
    album_artist: Option<String>,
    year: Option<u32>,
    format: String,
    count: usize,
    duration: f64,
    complete: bool,
}

mod paging;
pub(crate) use paging::{ShelfIndex, ShelfPage};

pub struct Discs {
    rows: Vec<Shelf>,
    page: Option<ShelfPage>,
    original: Arc<[Shelf]>,
    pub(crate) shelf_layout: Layout,
    directory_layout: Layout,
    /// The Artists list: each artist and how many tracks it has.
    pub(crate) artist_layout: Layout,
    columns: ColumnInteraction,
    pub(crate) sort: Option<(Field, ColumnSort)>,
    pub directory_label: Option<&'static str>,
    pub empty: SharedString,
    /// Where the commands of the rows' menus go.
    pub browser: Option<WeakEntity<crate::browser::Browser>>,
    /// Opens a row's destination in another browser.
    pub router: Option<Entity<crate::panels::Router>>,
    pub tracks: Option<WeakEntity<TableState<crate::table::MusicTable>>>,
}
impl Discs {
    pub fn new(
        browser: WeakEntity<crate::browser::Browser>,
        tracks: WeakEntity<TableState<crate::table::MusicTable>>,
        shelf_layout: Layout,
        artist_layout: Layout,
    ) -> Self {
        Self {
            browser: Some(browser),
            router: None,
            tracks: Some(tracks),
            rows: Vec::new(),
            page: None,
            original: Arc::default(),
            shelf_layout,
            directory_layout: Layout::for_fields(&[Field::Title]),
            artist_layout,
            columns: ColumnInteraction::default(),
            sort: None,
            directory_label: None,
            empty: SharedString::default(),
        }
    }

    pub(crate) fn row_height(&self) -> f32 {
        if self.directory_label == Some(ARTIST) {
            crate::table::row_height()
        } else {
            crate::table::artwork_row_height(SHELF_COVER)
        }
    }
    /// Whether the rows are playlists or collections, each presented by its
    /// identity, name and contents. The list needs no column heading: the
    /// tab and the breadcrumb already name it.
    pub(crate) fn lists_identities(&self) -> bool {
        self.directory_label.is_some_and(|label| label != ARTIST)
    }
    /// What a playlist or collection holds, or why it cannot be browsed,
    /// and the indexer's work on a collection.
    fn link_detail(
        &self,
        link: ShelfLink,
        cx: &App,
    ) -> Option<(String, bool, Option<crate::catalog::ScanStatus>)> {
        let browser = self.browser.as_ref()?.upgrade()?;
        let catalog = browser.read(cx).catalog.read(cx);
        Some(match link {
            ShelfLink::Playlist(id) => {
                let p = catalog.playlist(id)?;
                let text = if p.entries == 0 {
                    "Empty".into()
                } else {
                    Disc::extent(1, p.entries, p.duration.unwrap_or(0.), p.duration.is_some())
                };
                (text, true, None)
            }
            ShelfLink::Collection(id) => {
                let c = catalog.collection(id)?;
                if !c.online {
                    ("Not available".into(), false, None)
                } else {
                    // While indexing, the extent grows beside the indicator.
                    let status = c.status.filter(|_| catalog.is_scanning(id));
                    let extent = if c.root.tracks == 0 && status.is_some() {
                        String::new()
                    } else {
                        Disc::extent(1, c.root.tracks, c.root.duration, true)
                    };
                    (extent, true, status)
                }
            }
        })
    }

    pub(crate) fn set_rows(&mut self, rows: Vec<Shelf>) {
        self.page = None;
        self.original = rows.into();
        self.project();
    }

    fn project(&mut self) {
        self.rows.clear();
        let Some((field, direction)) = self.sort() else {
            self.rows.extend(self.original.iter().cloned());
            return;
        };
        ordered_shelf(&self.original, field, direction, &mut self.rows);
    }

    fn column_field(&self, col: usize) -> Field {
        self.layout().fields().nth(col).unwrap_or(Field::Title)
    }

    fn update_order(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        if table.delegate().page.is_some() {
            if let Some(browser) = table.delegate().browser.clone() {
                cx.defer(move |cx| {
                    let _ = browser.update(cx, |b, cx| b.refresh_paged_shelf(cx));
                });
            }
            return;
        }
        let row_height = table.delegate().row_height();
        let key = |index| table.delegate().rows.get(index).map(Shelf::key);
        let selected = table.selected_row().and_then(key);
        let viewport = Viewport::capture(table, row_height, key);
        table.delegate_mut().project();
        let position = |key: &_| {
            table
                .delegate()
                .rows
                .iter()
                .position(|row| row.key() == *key)
        };
        let row = selected.as_ref().and_then(position);
        reselect(table, row, cx);
        viewport.restore(table, row_height, |key| {
            table
                .delegate()
                .rows
                .iter()
                .position(|row| row.key() == *key)
        });
    }

    fn row_playback(&self, row: &Shelf, cx: &App) -> Option<Playback> {
        let table = self.tracks.as_ref()?.upgrade()?;
        let tracks = table.read(cx).delegate();
        match row {
            Shelf::Disc(disc) => tracks.disc_playback(disc, cx),
            Shelf::Release(release) => release
                .discs
                .iter()
                .find_map(|disc| tracks.disc_playback(disc, cx)),
            Shelf::Link(..) | Shelf::Artist(_) => None,
        }
    }

    /// Top-level albums and releases. Each release owns its numbered discs.
    pub fn releases(discs: Vec<Arc<Disc>>) -> Vec<Shelf> {
        let order = crate::release::ordered(
            discs
                .iter()
                .map(|d| d.release.as_ref().map(|m| (&m.key, m.number))),
        );
        let mut rows = Vec::with_capacity(discs.len());
        for item in order {
            let indices = match item {
                crate::release::Ordered::Disc(index) => {
                    rows.push(Shelf::Disc(discs[index].clone()));
                    continue;
                }
                crate::release::Ordered::Release(indices) => indices,
            };
            let found: Vec<_> = indices
                .into_iter()
                .map(|index| discs[index].clone())
                .collect();
            let first = &found[0];
            let m = first.release.as_ref().expect("release member");
            rows.push(Shelf::Release(Arc::new(Release {
                key: m.key.clone(),
                title: m.title.clone(),
                album_artist: agreed_credit(found.iter().map(|disc| disc.album_artist.as_deref())),
                folder: first
                    .folder
                    .ancestors()
                    .find(|dir| found.iter().all(|d| d.folder.starts_with(dir)))
                    .unwrap_or(Path::new(""))
                    .to_owned(),
                year: first.heading_year,
                format: if found.iter().all(|d| d.format == first.format) {
                    first.format.clone()
                } else {
                    "Mixed".into()
                },
                count: found.iter().map(|d| d.count).sum(),
                duration: found.iter().map(|d| d.duration).sum(),
                complete: found.iter().all(|d| d.complete),
                discs: found,
            })));
        }
        rows
    }
    pub fn group<'a>(
        rows: impl IntoIterator<Item = &'a Arc<Track>>,
        root: &Path,
    ) -> Vec<Arc<Disc>> {
        let mut positions = HashMap::new();
        let mut items: Vec<Disc> = Vec::new();
        let mut folders: Vec<PathBuf> = Vec::new();
        let mut last: Option<usize> = None;
        for t in rows {
            // A disc's tracks arrive together, so most rows belong to the
            // disc before them and need no key of their own.
            if let Some(i) = last.filter(|&i| items[i].id.contains(t)) {
                items[i].add(t);
                continue;
            }
            let id = DiscId::of(t);
            let i = *positions.entry(id.clone()).or_insert_with(|| {
                let folder = t
                    .disc
                    .as_ref()
                    .map_or(&t.source, |d| &d.sheet)
                    .parent()
                    .unwrap_or(Path::new(""));
                let title = if !t.album.is_empty() {
                    t.album.clone()
                } else if let Some(d) = &t.disc {
                    library::name(&d.sheet)
                } else {
                    library::folder_name(folder)
                };
                let i = items.len();
                folders.push(folder.to_owned());
                items.push(Disc {
                    tracks: Vec::new(),
                    id,
                    root: None,
                    title,
                    album_artist: None,
                    folder: folder.strip_prefix(root).unwrap_or(folder).into(),
                    folder_cover: None,
                    cue_image: None,
                    year: t.year,
                    heading_year: t.year,
                    number: t.disc_number,
                    format: t.format(),
                    count: 0,
                    duration: 0.,
                    complete: true,
                    release: None,
                });
                i
            });
            items[i].add(t);
            last = Some(i);
        }
        let candidates: Vec<_> = items
            .iter()
            .zip(&folders)
            .map(|(d, folder)| crate::release::Candidate {
                folder,
                title: &d.title,
                number: d.number,
            })
            .collect();
        let releases = crate::release::releases(&candidates);
        drop(candidates);
        let mut folder_counts = HashMap::new();
        for folder in &folders {
            *folder_counts.entry(folder.as_path()).or_insert(0) += 1;
        }
        let mut grouped = vec![false; items.len()];
        for g in releases {
            let key = items[g.discs[0]].id.clone();
            let release_representative = items[g.discs[0]].tracks[0].source.clone();
            let year = crate::release::agreed_year(g.discs.iter().map(|&i| items[i].year));
            let scope = folder_artwork_scope(&g.discs, &folders, &folder_counts, &items, root);
            for (n, &i) in g.discs.iter().enumerate() {
                grouped[i] = true;
                items[i].heading_year = year;
                items[i].release = Some(Arc::new(Membership {
                    key: key.clone(),
                    title: g.title.clone(),
                    number: n as u32 + 1,
                    subtitle: g.subtitles[n].clone(),
                }));
                if let Some(scope) = &scope {
                    items[i].folder_cover = Some(FolderCover {
                        scope: scope.clone(),
                        number: n as u32 + 1,
                        representative: items[i].tracks[0].source.clone(),
                        release_representative: release_representative.clone(),
                    });
                }
            }
        }
        for i in 0..items.len() {
            if !grouped[i]
                && items[i].tracks.iter().any(|t| t.has_disc_context())
                && let Some(scope) =
                    folder_artwork_scope(&[i], &folders, &folder_counts, &items, root)
            {
                let representative = items[i].tracks[0].source.clone();
                items[i].folder_cover = Some(FolderCover {
                    scope,
                    number: items[i].number.unwrap_or(1),
                    release_representative: representative.clone(),
                    representative,
                });
            }
        }
        // Discs keep the order their first tracks were found in, which is
        // folder order. Discs found later are added below the ones on screen
        // rather than among them, and arriving tags never reorder the list.
        items
            .into_iter()
            .map(|mut disc| {
                disc.album_artist = agreed_credit(
                    disc.tracks
                        .iter()
                        .map(|track| track.album_artist.as_deref()),
                );
                if matches!(disc.id, DiscId::Album(..)) {
                    disc.tracks.sort_by_key(|t| t.number.unwrap_or(u32::MAX));
                } else if let Some(first) = disc.tracks.first()
                    && disc.tracks.iter().all(|t| t.source == first.source)
                {
                    disc.cue_image = Some(first.source.clone());
                }
                Arc::new(disc)
            })
            .collect()
    }
}
fn folder_artwork_scope(
    members: &[usize],
    folders: &[PathBuf],
    counts: &HashMap<&Path, usize>,
    discs: &[Disc],
    root: &Path,
) -> Option<Arc<crate::release::artwork::Scope>> {
    use crate::release::artwork::Scope;
    let mut scope = Scope::from_discs(members.iter().enumerate().map(|(n, &i)| {
        let number = if members.len() == 1 {
            discs[i].number.unwrap_or(1)
        } else {
            n as u32 + 1
        };
        (number, folders[i].clone())
    }))
    .ok()?;
    if discs.len() == 1 {
        scope.include_exclusive_parent(root);
    }
    if members.iter().any(|&i| counts[folders[i].as_path()] != 1)
        || (counts.contains_key(scope.root())
            && !members.iter().any(|&i| folders[i] == scope.root()))
    {
        return None;
    }
    Some(Arc::new(scope))
}

/// Reconcile releases from indexed candidates belonging to this branch.
pub(crate) fn tree_releases(discs: &mut [Arc<Disc>]) {
    let candidates = discs
        .iter()
        .map(|d| crate::release::Candidate {
            folder: &d.folder,
            title: &d.title,
            number: d.number,
        })
        .collect::<Vec<_>>();
    let releases = crate::release::releases(&candidates);
    for release in releases {
        let key = discs[release.discs[0]].id.clone();
        let year = crate::release::agreed_year(release.discs.iter().map(|&i| discs[i].year));
        for (i, (at, subtitle)) in release.discs.into_iter().zip(release.subtitles).enumerate() {
            let disc = Arc::get_mut(&mut discs[at]).expect("fresh projection");
            disc.heading_year = year;
            disc.release = Some(Arc::new(Membership {
                key: key.clone(),
                title: release.title.clone(),
                number: i as u32 + 1,
                subtitle,
            }));
        }
    }
}

impl Disc {
    /// Registered discs resolve the active recording through the catalog's
    /// index. Folder discs already hold their actual track list.
    pub(crate) fn owns_playback(&self, track: &Track, catalog: &crate::catalog::Catalog) -> bool {
        match self.id {
            DiscId::Library(id) => catalog
                .playing_disc(track)
                .is_some_and(|disc| disc.album == id),
            _ => self.id.contains(track) && self.tracks.iter().any(|t| t.same_item(track)),
        }
    }

    fn add(&mut self, t: &Arc<Track>) {
        self.tracks.push(t.clone());
        self.count += 1;
        self.duration += t.duration.unwrap_or(0.);
        self.complete &= t.duration.is_some();
        if self.format != "Mixed"
            && !t
                .source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(&self.format))
        {
            self.format = "Mixed".into();
        }
    }
    /// A disc of a collection view. Reads the cover's file stamp, so it is
    /// built off the interface thread.
    pub fn from_album(a: AlbumRow) -> Self {
        Self {
            tracks: Vec::new(),
            id: DiscId::Library(a.id),
            root: a.root,
            title: a.title,
            album_artist: a.album_artist,
            folder: a.folder,
            folder_cover: None,
            cue_image: a.cue_image,
            year: a.year,
            heading_year: a.heading_year,
            number: a.disc_number,
            format: a.format,
            count: a.count,
            duration: a.duration,
            complete: a.complete,
            release: a.release.map(|r| {
                Arc::new(Membership {
                    key: DiscId::Library(r.first),
                    title: r.title,
                    number: r.number,
                    subtitle: r.subtitle,
                })
            }),
        }
    }
    /// How a disc is named beneath its release: `CD 2`, and its subtitle.
    pub fn member_label(&self) -> Option<(String, &str)> {
        let m = self.release.as_ref()?;
        Some((format!("CD {}", m.number), m.subtitle.as_str()))
    }
    pub(crate) fn cover_query(&self, view: View, revision: u64) -> Option<CoverQuery> {
        let subject = match &self.id {
            DiscId::Library(member) => Subject::CatalogAlbum(*member),
            _ => Subject::Folder {
                track: self.tracks.first()?.as_ref().into(),
                cover: self.folder_cover.clone(),
            },
        };
        Some(CoverQuery {
            subject,
            view,
            revision,
        })
    }

    pub(crate) fn section_cover(
        &self,
        size: f32,
        listing: u64,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(ThumbnailSource, Arc<RenderImage>)> {
        self.cover_query(View::Disc, listing)?
            .image(None, size, window, cx)
    }

    /// The name a release gives this disc, or its own title.
    pub fn release_title(&self) -> &str {
        self.release.as_ref().map_or(&self.title, |m| &m.title)
    }
    pub fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    pub fn year(&self) -> Option<u32> {
        self.year
    }
    pub fn format(&self) -> &str {
        &self.format
    }
    pub fn is_complete(&self) -> bool {
        self.complete
    }
    pub(crate) fn playlist_name(&self) -> String {
        self.release.as_ref().map_or_else(
            || self.title.clone(),
            |release| format!("{} · {}", release.title, self.disc_label()),
        )
    }

    /// The disc's name within its release, such as `CD 2`. A disc without
    /// a number is named by its title.
    pub fn disc_label(&self) -> String {
        match self.release.as_ref().map(|m| m.number).or(self.number) {
            Some(number) => format!("CD {number}"),
            None => self.title.clone(),
        }
    }
    /// What discs and tracks add up to: `2 CDs · 7 tracks · 31:34`.
    pub fn extent(discs: usize, count: usize, duration: f64, complete: bool) -> String {
        let mut parts = Vec::new();
        if discs > 1 {
            parts.push(format!("{discs} CDs"));
        }
        parts.push(format!(
            "{count} {}",
            if count == 1 { "track" } else { "tracks" }
        ));
        if complete && duration > 0. {
            parts.push(library::clock(duration));
        }
        parts.join("  ·  ")
    }

    /// A group's heading in a track table, `row` being the table's row
    /// height. A release heading spans two rows and leads with its artwork,
    /// title and credit; a disc divider spans one and names a disc of a
    /// release. Neither depends on which track columns are shown.
    /// `title_x` is where the tracks' titles start, which a release page's
    /// disc label lines up with.
    pub(crate) fn heading(
        &self,
        section: &crate::table::Section,
        row: f32,
        title_x: f32,
        art: Option<Arc<RenderImage>>,
        playback: AncestorPlayback,
        cx: &App,
    ) -> Div {
        use crate::theme::size;
        let m = *materials(cx);
        let edge = heading_art(row);
        let block = gpui_kit::component::v_flex().w_full().flex_shrink_0();
        match section.kind {
            crate::table::Heading::Album(totals) => {
                let mut credit = Vec::new();
                if let Some(artist) = self.album_artist() {
                    credit.push(artist.to_owned());
                }
                if let Some(year) = self.heading_year {
                    credit.push(year.to_string());
                }
                block.child(
                    h_flex()
                        .h(px(row * crate::table::RELEASE_ROWS as f32))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .px(px(size::INSET))
                        .gap(px(size::INSET))
                        .child(playback.on_artwork(crate::table::cover_tile(edge, art, cx), cx))
                        .child(
                            gpui_kit::component::v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(size::text()))
                                        .text_color(playback.title_color(m.text, m.accent))
                                        .child(self.release_title().to_owned()),
                                )
                                .when(!credit.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(size::text_small()))
                                            .text_color(m.text_muted)
                                            .child(credit.join("  ·  ")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(size::text_small()))
                                .text_color(m.text_faint)
                                .font_features(crate::theme::number_features())
                                .child(Self::extent(
                                    totals.discs,
                                    totals.count,
                                    totals.duration,
                                    totals.complete,
                                )),
                        ),
                )
            }
            crate::table::Heading::Divider {
                grouped,
                count,
                duration,
            } => {
                let subtitle = self
                    .release
                    .as_ref()
                    .map(|m| m.subtitle.clone())
                    .filter(|s| !s.is_empty());
                let extent = div()
                    .flex_shrink_0()
                    .text_size(px(size::text_small()))
                    .text_color(m.text_faint)
                    .font_features(crate::theme::number_features())
                    .child(Self::extent(
                        1,
                        count,
                        duration.unwrap_or_default(),
                        duration.is_some(),
                    ));
                let subtitle = subtitle.map(|subtitle| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(size::text_small()))
                        .text_color(m.text_muted)
                        .child(subtitle)
                });
                block.child(if grouped {
                    // The compact divider keeps its disc icon until the CD
                    // is the most specific visible playback owner.
                    let leading = playback.marker(cx).map_or_else(
                        || {
                            icon_slot(
                                Icon::new(IconName::Disc3)
                                    .size(px(size::ICON_SMALL))
                                    .text_color(m.text_faint),
                            )
                        },
                        icon_slot,
                    );
                    h_flex()
                        .relative()
                        .h(px(row * section.span as f32))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .pl(px(title_x.max(size::INSET + size::ICON + size::GAP)))
                        .pr(px(size::INSET))
                        .gap(px(size::GAP))
                        .child(
                            div()
                                .absolute()
                                .left(px(size::INSET))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .child(leading),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(size::text_small()))
                                .text_color(playback.title_color(m.text_muted, m.accent))
                                .child(self.disc_label()),
                        )
                        .children(subtitle)
                        .child(div().flex_1())
                        .child(extent)
                } else {
                    // A CD of a release page names itself where the titles
                    // start. The space above it, not a rule, separates it
                    // from the CD before.
                    gpui_kit::component::v_flex()
                        .size_full()
                        .justify_end()
                        .child(
                            h_flex()
                                .relative()
                                .h(px(crate::theme::metrics().row))
                                .w_full()
                                .items_center()
                                .pl(px(title_x))
                                .pr(px(size::INSET))
                                .gap(px(size::GAP))
                                .children(playback.in_gutter(title_x - size::INSET - SLOT / 2., cx))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(size::title()))
                                        .text_color(playback.title_color(m.text, m.accent))
                                        .child(self.disc_label()),
                                )
                                .children(subtitle)
                                .child(div().flex_1())
                                .child(extent),
                        )
                })
            }
        }
    }
    pub fn duration(&self) -> f64 {
        self.duration
    }
    pub(crate) fn label(&self, field: Field) -> String {
        let member = self.member_label();
        match field {
            Field::Title => match &member {
                Some((number, sub)) if !sub.is_empty() => format!("{number} · {sub}"),
                Some((number, _)) => number.clone(),
                None => self.title.clone(),
            },
            // A release names its year once, above its discs.
            Field::Year if member.is_none() => self.year.map(|v| v.to_string()).unwrap_or_default(),
            Field::Artist if member.is_none() => self.album_artist.clone().unwrap_or_default(),
            Field::Count => self.count.to_string(),
            Field::Length if self.complete => library::clock(self.duration),
            Field::Format => self.format.clone(),
            Field::Path if member.is_some() => self
                .folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Field::Path => self.folder.display().to_string(),
            _ => String::new(),
        }
    }
}
impl Release {
    pub(crate) fn label(&self, field: Field) -> String {
        match field {
            Field::Title => self.title.clone(),
            Field::Artist => self.album_artist.clone().unwrap_or_default(),
            Field::Year => self.year.map(|v| v.to_string()).unwrap_or_default(),
            Field::Count => self.count.to_string(),
            Field::Length if self.complete => library::clock(self.duration),
            Field::Format => self.format.clone(),
            Field::Path => self.folder.display().to_string(),
            _ => String::new(),
        }
    }
}
impl Shelf {
    pub(crate) fn label(&self, field: Field) -> String {
        match self {
            Self::Disc(d) => d.label(field),
            Self::Release(r) => r.label(field),
            Self::Link(_, title) => title.clone(),
            Self::Artist(artist) => match field {
                Field::Count => artist.tracks.to_string(),
                _ => artist.name.clone(),
            },
        }
    }
}
/// The directory label of the Artists list.
pub const ARTIST: &str = "Artist";
/// The artwork of a release in the Releases list, beside two lines of text.
const SHELF_COVER: f32 = 44.;

pub(crate) fn shelf_order(parent: &Shelf, field: Field) -> (u64, String) {
    match field {
        Field::Year | Field::Count | Field::Length => {
            let (year, count, duration) = match parent {
                Shelf::Disc(d) => (d.year, d.count, d.duration),
                Shelf::Release(r) => (r.year, r.count, r.duration),
                Shelf::Link(..) => (None, 0, 0.),
                Shelf::Artist(artist) => (None, artist.tracks, 0.),
            };
            let number = match field {
                Field::Year => u64::from(year.unwrap_or(0)),
                Field::Count => count as u64,
                _ => duration.max(0.).to_bits(),
            };
            (number, String::new())
        }
        _ => (0, parent.label(field).to_lowercase()),
    }
}

fn ordered_shelf(source: &[Shelf], field: Field, direction: ColumnSort, output: &mut Vec<Shelf>) {
    output.extend_from_slice(source);
    output.sort_by_cached_key(|row| shelf_order(row, field));
    if direction == ColumnSort::Descending {
        output.reverse();
    }
}

impl TableColumns for Discs {
    fn layout(&self) -> &Layout {
        match self.directory_label {
            Some(ARTIST) => &self.artist_layout,
            Some(_) => &self.directory_layout,
            None => &self.shelf_layout,
        }
    }
    fn layout_mut(&mut self) -> &mut Layout {
        match self.directory_label {
            Some(ARTIST) => &mut self.artist_layout,
            Some(_) => &mut self.directory_layout,
            None => &mut self.shelf_layout,
        }
    }
    fn interaction(&self) -> &ColumnInteraction {
        &self.columns
    }
    fn interaction_mut(&mut self) -> &mut ColumnInteraction {
        &mut self.columns
    }
    fn browser(&self) -> Option<WeakEntity<crate::browser::Browser>> {
        self.browser.clone()
    }
    fn sort(&self) -> Option<(Field, ColumnSort)> {
        self.sort.filter(|(field, _)| match self.directory_label {
            Some(ARTIST) => self.artist_layout.has(*field),
            Some(_) => false,
            None => self.shelf_layout.has(*field),
        })
    }
    fn sort_rows(table: &mut TableState<Self>, field: Field, cx: &mut Context<TableState<Self>>) {
        let next = crate::table::next_sort(table.delegate().sort(), field);
        table.delegate_mut().sort = next;
        Self::update_order(table, cx);
    }
    fn clear_sort_if_hidden(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let shelf = table.delegate();
        if shelf.sort.is_some() && shelf.sort().is_none() && shelf.directory_label.is_none() {
            table.delegate_mut().sort = None;
            Self::update_order(table, cx);
        }
    }
    fn default_layout(&self) -> Layout {
        match self.directory_label {
            Some(ARTIST) => Layout::new(ContextKind::Artists),
            Some(_) => Layout::for_fields(&[Field::Title]),
            None => Layout::new(ContextKind::Shelf),
        }
    }
    fn available_fields(&self) -> &'static [Field] {
        match self.directory_label {
            Some(ARTIST) => ARTIST_FIELDS,
            Some(_) => &[Field::Title],
            None => SHELF_FIELDS,
        }
    }
    fn sortable_field(&self, field: Field) -> bool {
        match self.directory_label {
            Some(ARTIST) => ARTIST_FIELDS.contains(&field),
            Some(_) => false,
            None => true,
        }
    }
    fn column_label(&self, field: Field) -> &'static str {
        match field {
            Field::Title => self.directory_label.unwrap_or("Release"),
            Field::Artist => "Album Artist",
            Field::Path => "Folder",
            _ => field.label(),
        }
    }
    fn column_heading(&self, field: Field) -> &'static str {
        self.column_label(field)
    }
}

impl TableDelegate for Discs {
    fn columns_count(&self, _: &App) -> usize {
        self.layout().fields().len()
    }
    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        self.resize_header(cx)
    }
    fn rows_count(&self, _: &App) -> usize {
        self.page
            .as_ref()
            .map_or(self.rows.len(), |page| page.index.len)
    }
    fn column(&self, i: usize, _: &App) -> Column {
        self.table_column(i)
    }
    fn move_column(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.move_table_column(from, to, window, cx);
    }
    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_heading(ix, cx)
    }
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_tail()
    }
    fn cell_label(&self, r: usize, c: usize, cx: &App) -> Option<SharedString> {
        let row = self.row(r)?;
        let field = self.column_field(c);
        let label = row.label(field);
        if field == Field::Title
            && let Some(playback) = self.row_playback(row, cx)
        {
            return Some(format!("{label} · {}", playback.label()).into());
        }
        Some(label.into())
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .items_center()
            .px(px(12.))
            .text_size(px(crate::theme::size::text()))
            .text_color(materials(cx).text_muted)
            .child(self.empty.clone())
    }
    fn visible_rows_changed(
        &mut self,
        visible: Range<usize>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.request_shelf_page(visible, cx);
        if let Some(browser) = self.browser.clone() {
            cx.defer_in(window, move |_, _, cx| {
                let _ = browser.update(cx, |_, cx| cx.emit(crate::browser::ViewChanged));
            });
        }
    }
    fn render_td(
        &mut self,
        r: usize,
        c: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let m = *materials(cx);
        let field = self.column_field(c);
        let cell = h_flex()
            .size_full()
            .min_w_0()
            .gap(px(10.))
            .text_size(px(crate::theme::size::text()))
            .when(field.right_aligned(), |d| {
                d.justify_end()
                    .font_features(crate::theme::number_features())
            })
            .text_color(if field == Field::Title {
                m.text
            } else {
                m.text_muted
            });
        let Some(row) = self.row(r) else {
            return cell;
        };
        let (first, view, artist, discs) = match row {
            Shelf::Disc(d) => (d, View::Release, d.album_artist.clone(), 1),
            Shelf::Release(rel) => (
                &rel.discs[0],
                View::Release,
                rel.album_artist.clone(),
                rel.discs.len(),
            ),
            Shelf::Link(link, title) => {
                let (link, title) = (*link, title.clone());
                let (detail, online, status) = self
                    .link_detail(link, cx)
                    .unwrap_or_else(|| (String::new(), true, None));
                let identity = if online {
                    crate::artwork::identity::tile(link.subject(), SHELF_COVER, window, cx)
                } else {
                    crate::artwork::identity::unavailable(SHELF_COVER, cx)
                };
                return cell
                    .gap(px(crate::theme::size::INSET))
                    .when(!online, |d| d.opacity(0.55))
                    .child(identity)
                    .child(
                        gpui_kit::component::v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(
                                gpui_kit::component::h_flex()
                                    .min_w_0()
                                    .gap(px(6.))
                                    .when_some(status, |d, status| {
                                        d.child(status.activity(("shelf-activity", r)))
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(crate::theme::size::text_small()))
                                            .text_color(m.text_muted)
                                            .font_features(crate::theme::number_features())
                                            .child(detail),
                                    ),
                            ),
                    );
            }
            Shelf::Artist(artist) => {
                if field != Field::Title {
                    return cell.child(div().truncate().child(row.label(field)));
                }
                let name = artist.name.clone();
                let releases = artist.releases;
                return cell
                    .child(
                        Icon::new(IconName::UserRound)
                            .size(px(16.))
                            .text_color(m.text_faint),
                    )
                    .child(
                        div()
                            .id(("artist-name", artist.id.0 as usize))
                            .truncate()
                            .child(name)
                            .tooltip(move |w, cx| {
                                let label = if releases == 1 {
                                    "1 associated release".into()
                                } else {
                                    format!("{releases} associated releases")
                                };
                                gpui_kit::component::tooltip::Tooltip::new(label).build(w, cx)
                            }),
                    );
            }
        };
        if field != Field::Title {
            // Names end in an ellipsis; a folder path keeps both ends.
            return cell.child(
                div()
                    .truncate()
                    .when(field == Field::Path, |d| d.text_ellipsis_middle())
                    .child(row.label(field)),
            );
        }
        // A release reads as one: its artwork, its title and, unless a
        // column already shows it, its credit beneath.
        let revision = self
            .tracks
            .as_ref()
            .and_then(|table| table.upgrade())
            .map_or(0, |table| table.read(cx).delegate().cover_revision(cx));
        let cover = first
            .cover_query(view, revision)
            .and_then(|query| query.image(None, SHELF_COVER, window, cx))
            .map(|(_, image)| image);
        let playback = AncestorPlayback::new(self.row_playback(row, cx), true);
        let mut second = Vec::new();
        if !self.layout().has(Field::Artist)
            && let Some(artist) = artist
        {
            second.push(artist);
        }
        if discs > 1 {
            second.push(format!("{discs} CDs"));
        }
        let label = row.label(Field::Title);
        cell.gap(px(crate::theme::size::INSET))
            .child(playback.on_artwork(crate::table::cover_tile(SHELF_COVER, cover, cx), cx))
            .child(
                gpui_kit::component::v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .id(("disc-title", crate::table::stable_element_key(row.key())))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(playback.title_color(m.text, m.accent))
                            .child(label.clone())
                            .tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(label.clone())
                                    .build(w, cx)
                            }),
                    )
                    .when(!second.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(crate::theme::size::text_small()))
                                .text_color(m.text_muted)
                                .child(second.join("  \u{b7}  ")),
                        )
                    }),
            )
    }
    fn context_menu(
        &mut self,
        ix: usize,
        menu: gpui_kit::component::menu::PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::component::menu::PopupMenu {
        let (Some(browser), Some(row)) = (self.browser.clone(), self.row(ix)) else {
            return menu;
        };
        match row {
            Shelf::Disc(d) => crate::table::disc_menu(menu, d, browser, window, cx),
            Shelf::Release(r) => crate::table::release_items(
                menu,
                r.key.clone(),
                r.title.clone(),
                r.discs.first().and_then(|d| d.root),
                browser,
                window,
                cx,
            ),
            Shelf::Link(..) | Shelf::Artist(_) => {
                let Some(location) = row.destination() else {
                    return menu;
                };
                let open = location.clone();
                let playlist = match row {
                    Shelf::Link(ShelfLink::Playlist(id), name) => Some((*id, name.clone())),
                    _ => None,
                };
                let collection = match row {
                    Shelf::Link(ShelfLink::Collection(id), name) => Some((*id, name.clone())),
                    _ => None,
                };
                let parts = browser.upgrade().map(|b| {
                    let b = b.read(cx);
                    (
                        b.catalog.clone(),
                        b.table.read(cx).delegate().player.clone(),
                    )
                });
                let menu = menu.item(
                    gpui_kit::component::menu::PopupMenuItem::new("Open").on_click(
                        move |_, window, cx| {
                            let _ = browser.update(cx, |b, cx| b.show(open.clone(), window, cx));
                        },
                    ),
                );
                let menu = match &self.router {
                    Some(router) => crate::panels::Destination::View(location)
                        .open_in_new_tab(menu, router.clone()),
                    None => menu,
                };
                use crate::panels::library::{playlist_editing, playlist_playback};
                match (playlist, collection, parts) {
                    (Some((id, name)), _, Some((catalog, player))) => {
                        let menu = playlist_playback(menu.separator(), id, catalog.clone(), player);
                        playlist_editing(menu.separator(), &name, id, catalog, window, cx)
                    }
                    (_, Some((id, name)), _) => menu.separator().item(
                        gpui_kit::component::menu::PopupMenuItem::new("Appearance…").on_click(
                            move |_, w, cx| {
                                crate::artwork::identity::Editor::open(
                                    crate::artwork::identity::Subject::Collection(id),
                                    name.clone().into(),
                                    w,
                                    cx,
                                )
                            },
                        ),
                    ),
                    _ => menu,
                }
            }
        }
    }
}

/// The artwork edge of a release heading in a table of `row` high rows.
pub(crate) fn heading_art(row: f32) -> f32 {
    (row * crate::table::RELEASE_ROWS as f32 - 16.).clamp(40., 72.)
}

/// Whether tracks credit more than one artist: a compilation, which needs
/// its Artist column. `credit` is the release's album artist, if any.
pub fn credits_vary<'a>(credit: Option<&str>, artists: impl IntoIterator<Item = &'a str>) -> bool {
    let mut first = credit.map(|c| c.trim().to_lowercase());
    for artist in artists {
        let artist = artist.trim().to_lowercase();
        if artist.is_empty() {
            continue;
        }
        match &first {
            Some(credit) if *credit != artist => return true,
            Some(_) => {}
            None => first = Some(artist),
        }
    }
    false
}

/// Whether a folder track matches every search term. The same terms filter
/// library views in SQL; `mark` is only consulted for `rating:` and `liked:`.
pub fn matches(t: &Track, terms: &[Term], mark: impl Fn() -> Mark) -> bool {
    terms.iter().all(|term| term.matches(t, &mark))
}

#[cfg(test)]
mod tests {
    use super::ViewPrefs;
    use std::path::Path;
    #[test]
    fn subfolder_choices_hold_inside_a_folder_only() {
        let mut prefs = ViewPrefs::default();
        let archive = Path::new(r"C:\Music\Archive");
        let disc = Path::new(r"C:\Music\Archive\1995\CD1");
        assert!(!prefs.includes_subfolders(archive));
        prefs.set_subfolders(archive, true);
        assert!(prefs.includes_subfolders(archive));
        assert!(prefs.includes_subfolders(Path::new(r"c:\music\archive\\")));
        assert!(prefs.includes_subfolders(disc));
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Music")));
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Music\Archive 2")));
        // An exception inside the collection, then the collection again.
        prefs.set_subfolders(disc, false);
        assert!(!prefs.includes_subfolders(disc));
        assert!(prefs.includes_subfolders(Path::new(r"C:\Music\Archive\1995")));
        prefs.set_subfolders(archive, true);
        assert!(prefs.includes_subfolders(disc));
        assert_eq!(prefs.subfolders.len(), 1);
        // Turning a folder back to itself leaves no rule behind.
        prefs.set_subfolders(archive, false);
        assert_eq!(prefs.subfolders.len(), 1);
        assert!(!prefs.includes_subfolders(disc));
    }
    #[test]
    fn a_presentation_preference_round_trips_independently_of_folder_scope() {
        let prefs: ViewPrefs = serde_json::from_str(r#"{"mode":"albums"}"#).unwrap();
        assert_eq!(prefs.mode, super::ViewMode::Albums);
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Users\Me\Music")));
        let again: ViewPrefs =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(again.mode, super::ViewMode::Albums);
        assert!(again.subfolders.is_empty());
    }
}

#[cfg(test)]
mod release_tests {
    use super::{Discs, Shelf};
    use crate::library::Track;
    use std::{path::Path, sync::Arc};

    fn track(path: &str, album: &str) -> Arc<Track> {
        let mut t = Track::file(Path::new(path).into());
        t.album = album.into();
        Arc::new(t)
    }

    #[test]
    fn a_page_is_a_compilation_only_when_its_tracks_credit_other_artists() {
        use super::credits_vary;
        assert!(!credits_vary(
            Some("Aurora Fields"),
            ["Aurora Fields", " aurora fields", ""]
        ));
        assert!(!credits_vary(None, ["Solo", "Solo"]));
        assert!(credits_vary(Some("Various"), ["DJ Paul", "Predator"]));
        assert!(credits_vary(None, ["Kestrel Park", "Mona Vale"]));
        assert!(credits_vary(
            Some("Aurora Fields"),
            ["Aurora Fields", "Aurora Fields feat. Orla"]
        ));
    }
    #[test]
    fn overview_keeps_release_order_and_owns_both_discs() {
        // Discovery or a year typo can put the second disc first.
        let rows = [
            track(r"M:\Live\CD2\a.wav", "Live (CD2)"),
            track(r"M:\Single\a.wav", "Single"),
            track(r"M:\Live\CD1\a.wav", "Live (CD1)"),
        ];
        let discs = Discs::group(&rows, Path::new(r"M:\"));
        assert_eq!(discs.len(), 3);
        let mut shelf = Discs::releases(discs);
        let labels: Vec<String> = shelf
            .iter()
            .map(|r| match r {
                Shelf::Release(r) => format!("release {} {}", r.title, r.discs.len()),
                Shelf::Link(_, title) => title.clone(),
                Shelf::Artist(artist) => artist.name.clone(),
                Shelf::Disc(d) => match d.member_label() {
                    Some((n, _)) => n,
                    None => d.title.clone(),
                },
            })
            .collect();
        assert_eq!(labels, ["Single", "release Live 2"]);
        // Put the standalone album after the two-disc release. It must sort independently.
        shelf.reverse();
        let mut sorted = Vec::new();
        super::ordered_shelf(
            &shelf,
            crate::table::Field::Title,
            gpui_kit::component::table::ColumnSort::Descending,
            &mut sorted,
        );
        assert_eq!(
            sorted.iter().map(Shelf::key).collect::<Vec<_>>(),
            [1, 0].map(|i| shelf[i].key())
        );
        let discs = shelf.iter().filter(|r| matches!(r, Shelf::Disc(_))).count();
        assert_eq!(discs, 1);
    }
}
