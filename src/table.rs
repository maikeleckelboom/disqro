//! The track table shared by folder listings, collections, Favorites and
//! playlists. Columns, selection, menus and the like and rating cells are the
//! same everywhere; only where rows come from differs.
mod analysis_cells;
mod columns;
mod layout;
mod playback;
pub(crate) mod release_list;
mod thumbnails;
mod transfer;
use crate::playback_indicator::{AncestorPlayback, Playback, PlaybackOwner, TITLE_CUE_GAP};
use crate::{
    audio::Command,
    catalog::{Catalog, Targets},
    collection::{Disc, DiscId, Page},
    library::{DiscTrack, Track, TrackList, clock},
    player::Player,
    shell::{
        ActivateTrackLike, ClearRating, OpenTrackArtist, RateFive, RateFour, RateOne, RateThree,
        RateTwo, ToggleLike,
    },
    store::{self, Mark, PlaylistId, Row, Scope, Ticket},
    theme::materials,
};
#[cfg(test)]
use columns::resize_owner;
pub(crate) use columns::{
    ColumnInteraction, TableColumns, browser_table, fit_columns, managed_table,
};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        Icon, Sizable, VirtualListScrollHandle,
        button::Button,
        h_flex,
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
        rating::Rating,
        table::{Column, ColumnSort, TableDelegate, TableState},
    },
    prelude::*,
    *,
};
pub(crate) use layout::{ARTIST_FIELDS, Layout, SHELF_FIELDS};
pub use layout::{ContextKind, Layouts};
pub(crate) use playback::{ScanningFolder, play_library};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::Arc,
};
pub use transfer::{DraggedTracks, playlist_target};

/// The standard row of the current density, which holds a default 24-pixel
/// cover.
pub(crate) fn row_height() -> f32 {
    crate::theme::metrics().row
}
const CELL_X: f32 = crate::theme::size::INSET;
/// Cover thumbnails fill the column between its padding, from compact to
/// large. Rows grow to keep a larger cover whole.
pub(crate) const COVER_X: f32 = 8.;
const THUMBNAIL: f32 = 24.;
const LARGE_THUMBNAIL: f32 = 96.;
pub(crate) const COVER_WIDTH: f32 = THUMBNAIL + 2. * COVER_X;
pub(crate) const COVER_MAX_WIDTH: f32 = LARGE_THUMBNAIL + 2. * COVER_X;
/// The width saved for the original heart-only column. The text heading
/// supplies its own display minimum while older layouts keep this value.
pub(crate) const FAVORITE_WIDTH: f32 = 36.;

pub(crate) fn cover_edge(width: f32) -> f32 {
    (width - 2. * COVER_X)
        .clamp(THUMBNAIL, LARGE_THUMBNAIL)
        .round()
}

/// Keep the same top row when a different thumbnail size changes the row pitch.
pub(crate) fn cover_row_height<D: TableDelegate>(
    table: &TableState<D>,
    previous: f32,
    edge: f32,
) -> f32 {
    let (old, new) = (artwork_row_height(previous), artwork_row_height(edge));
    if old != new {
        let scroll = table.vertical_scroll_handle.0.borrow();
        let offset = scroll.base_handle.offset();
        scroll
            .base_handle
            .set_offset(point(offset.x, offset.y * (new / old)));
    }
    new
}

/// Rows keep the standard row's margin around a larger cover.
pub(crate) fn artwork_row_height(edge: f32) -> f32 {
    let row = row_height();
    (edge + (row - THUMBNAIL).max(0.)).max(row)
}

/// A cover thumbnail, or the one fallback every artwork slot shares
/// ([`crate::artwork::absent_cover`]). A slot is never left blank, whether
/// the release has no artwork or its image is still loading.
pub(crate) fn cover_tile(edge: f32, image: Option<Arc<RenderImage>>, cx: &App) -> Div {
    let radius = if edge > 40. { 4. } else { 2. };
    match image {
        Some(image) => div()
            .size(px(edge))
            .flex_shrink_0()
            .rounded(px(radius))
            .overflow_hidden()
            .child(img(image).size_full().object_fit(ObjectFit::Cover)),
        None => crate::artwork::absent_cover(edge, radius, cx),
    }
}
/// Library rows kept in memory beyond the visible range.
const ROW_CACHE: usize = 4096;
const PREFETCH: usize = 64;

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Field {
    Number,
    Count,
    /// The track's artwork: an image column, compact by default and
    /// resizable up to a large cover, that never sorts.
    Cover,
    Waveform,
    Analysis,
    Title,
    Artist,
    Album,
    Rating,
    Length,
    Format,
    Disc,
    Year,
    Path,
    Plays,
    LastPlayed,
    ListeningTime,
    Favorite,
}
impl Field {
    const ALL: [Self; 17] = [
        Self::Number,
        Self::Cover,
        Self::Waveform,
        Self::Analysis,
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::Rating,
        Self::Length,
        Self::Format,
        Self::Disc,
        Self::Year,
        Self::Path,
        Self::Plays,
        Self::LastPlayed,
        Self::ListeningTime,
        Self::Favorite,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Number => "#",
            Self::Count => "Tracks",
            Self::Cover => "Cover",
            Self::Waveform => "Waveform",
            Self::Analysis => "Analysis",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Rating => "Rating",
            Self::Length => "Time",
            Self::Format => "Format",
            Self::Disc => "Disc",
            Self::Year => "Year",
            Self::Path => "File Path",
            Self::Favorite => "Favorite",
            Self::Plays => "Plays",
            Self::LastPlayed => "Last Played",
            Self::ListeningTime => "Listening Time",
        }
    }
    fn heading(self) -> &'static str {
        match self {
            // Artwork and hearts explain themselves, so their narrow columns
            // print no heading.
            Self::Cover | Self::Favorite => "",
            f => f.label(),
        }
    }
    fn menu_label(self) -> &'static str {
        match self {
            Self::Number => "Track Number",
            Self::Length => "Duration",
            f => f.label(),
        }
    }
    fn width(self) -> f32 {
        match self {
            Self::Cover => COVER_WIDTH,
            Self::Waveform => 128.,
            Self::Analysis => 172.,
            Self::Number => 36.,
            Self::Count => 68.,
            Self::Favorite => FAVORITE_WIDTH,
            Self::Title => 200.,
            Self::Artist => 135.,
            Self::Album => 148.,
            Self::Rating => 100.,
            Self::Length => 60.,
            Self::Format | Self::Year | Self::Disc => 64.,
            Self::Path => 330.,
            Self::Plays => 64.,
            Self::LastPlayed => 152.,
            Self::ListeningTime => 120.,
        }
    }
    fn min_width(self) -> f32 {
        match self {
            Self::Cover | Self::Favorite => self.width(),
            Self::Number => 32.,
            Self::Title => 146.,
            Self::Year | Self::Disc | Self::Count => 48.,
            Self::Rating => 96.,
            Self::Length | Self::Format => 48.,
            _ => 72.,
        }
    }
    fn max_width(self) -> f32 {
        match self {
            Self::Cover => COVER_MAX_WIDTH,
            Self::Waveform => 320.,
            _ => 1200.,
        }
    }
    /// The horizontal padding inside each cell and heading of the column.
    fn padding(self) -> f32 {
        match self {
            // Track numbers sit close to the titles they count.
            Self::Cover | Self::Number => COVER_X,
            _ => CELL_X,
        }
    }
    pub(crate) fn right_aligned(self) -> bool {
        matches!(
            self,
            Self::Number | Self::Count | Self::Length | Self::Plays | Self::ListeningTime
        )
    }
    pub(crate) fn value(self, t: &Track, mark: Mark) -> String {
        match self {
            Self::Number => t
                .display_number()
                .map(|n| n.to_string())
                .unwrap_or_default(),
            Self::Analysis | Self::Waveform | Self::Cover | Self::Favorite | Self::Count => {
                String::new()
            }
            Self::Title => t.title.clone(),
            Self::Artist => t.artist.clone(),
            Self::Album => t.album.clone(),
            Self::Rating => match mark.rating {
                0 => String::new(),
                1 => "1 star".into(),
                n => format!("{n} stars"),
            },
            Self::Length => t.duration.map(clock).unwrap_or_default(),
            Self::Format => t.format(),
            Self::Disc => t.disc_number.map(|n| n.to_string()).unwrap_or_default(),
            Self::Year => t.year.map(|n| n.to_string()).unwrap_or_default(),
            Self::Path => t.source.display().to_string(),
            Self::Plays | Self::LastPlayed | Self::ListeningTime => {
                unreachable!("listening field is formatted from totals")
            }
        }
    }
    fn listening(self) -> bool {
        matches!(self, Self::Plays | Self::LastPlayed | Self::ListeningTime)
    }
    fn display(self, t: &Track, mark: Mark, catalog: &Catalog) -> String {
        use crate::listening::{duration, local_date};
        match self {
            Self::Plays => catalog.listening_of(t).plays.to_string(),
            Self::LastPlayed => catalog
                .listening_of(t)
                .last_played
                .map_or_else(|| "Never".into(), |at| local_date(at, "%Y-%m-%d %H:%M")),
            Self::ListeningTime => duration(catalog.listening_of(t).credited_us),
            _ => self.value(t, mark),
        }
    }
    fn order(self) -> Option<store::Order> {
        use store::Order as O;
        Some(match self {
            Self::Analysis | Self::Waveform | Self::Cover | Self::Favorite | Self::Count => {
                return None;
            }
            Self::Number => O::Number,
            Self::Title => O::Title,
            Self::Artist => O::Artist,
            Self::Album => O::Album,
            Self::Rating => O::Rating,
            Self::Length => O::Length,
            Self::Format => O::Format,
            Self::Disc => O::Disc,
            Self::Year => O::Year,
            Self::Path => O::Path,
            Self::Plays => O::Plays,
            Self::LastPlayed => O::LastPlayed,
            Self::ListeningTime => O::ListeningTime,
        })
    }
    fn sortable(self) -> bool {
        self.order().is_some()
    }
}
pub(crate) fn next_sort(
    current: Option<(Field, ColumnSort)>,
    field: Field,
) -> Option<(Field, ColumnSort)> {
    match current {
        Some((f, ColumnSort::Ascending)) if f == field => Some((field, ColumnSort::Descending)),
        Some((f, ColumnSort::Descending)) if f == field => None,
        _ => Some((field, ColumnSort::Ascending)),
    }
}

/// What an empty table says when its filter matched nothing.
pub const NO_MATCHES: &str = "No matching tracks";

/// A row's identity for selection: a physical file or authored segment in a
/// folder, or a library view key. Tags and positions are deliberately
/// absent, so a refresh or sort keeps the same selection.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum RowKey {
    Disc(DiscId),
    /// A release heading or shelf entry, identified by its first disc.
    Release(DiscId),
    Link(crate::collection::ShelfLink),
    Artist(crate::store::ArtistId),
    Track(PathBuf, Option<DiscTrack>),
    Tree(crate::browser::TreeId),
    Key(i64),
}
pub(crate) fn key(t: &Track) -> RowKey {
    RowKey::Track(t.source.clone(), t.disc.clone())
}

/// The rows of a library view: every key, and the rows near the visible
/// range, fetched page by page from the library worker.
struct Paged {
    catalog: Option<[u8; 16]>,
    scope: Scope,
    search: String,
    keys: Arc<[i64]>,
    playlist_tracks: Vec<i64>,
    requested_child: Option<Scope>,
    child_row: Option<(Scope, i64)>,
    cache: HashMap<i64, Row>,
    loaded: bool,
    refresh_metadata: bool,
    /// Adopted file keys awaiting publication of the latest playlist order.
    playlist_edit: Option<HashSet<String>>,
    grouped: bool,
}

impl Paged {
    fn trim_cache(&mut self, visible: Range<usize>) {
        if self.cache.len() <= ROW_CACHE {
            return;
        }
        let lo = visible.start.saturating_sub(ROW_CACHE / 4);
        let hi = (visible.end + ROW_CACHE / 4).min(self.keys.len());
        let keep: HashSet<_> = self.keys[lo.min(hi)..hi].iter().copied().collect();
        self.cache.retain(|key, _| keep.contains(key));
    }
}

enum Contents {
    Folder {
        original: TrackList,
        sorted: TrackList,
    },
    Library(Box<Paged>),
}
/// How a track listing introduces its groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    /// Grouped tracks: each release by its artwork and identity, and the
    /// discs of a multi-disc release by their own dividers.
    Releases,
    /// A release or CD page, whose header names the release: discs are
    /// divided only when there are several.
    Discs,
}
/// The rows a release heading spans. Rows are uniform, so a heading taller
/// than a track takes several of them and draws across them.
pub(crate) const RELEASE_ROWS: usize = 2;
/// A release page's list rows: one line, or two when a compilation in a
/// narrow list names each track's artist beneath its title.
pub(crate) const LISTING_ROW: f32 = 36.;
pub(crate) const LISTING_ROW_TWO_LINES: f32 = 52.;
/// A list this wide gives a compilation's artists a column of their own
/// beside the titles, so every track keeps to one line.
pub(crate) const LISTING_ARTIST_COLUMN: f32 = 520.;
/// A CD's divider on a release page. The space above its name separates
/// the CDs; no rule is drawn.
pub(crate) const LISTING_DIVIDER: f32 = 48.;

fn listing_pitch(compilation: bool, wide: bool) -> f32 {
    if compilation && !wide {
        LISTING_ROW_TWO_LINES
    } else {
        LISTING_ROW
    }
}
/// Fixed number and duration gutters keep release rows aligned.
pub(crate) const LISTING_NUMBER: f32 = 28.;
const LISTING_TIME: f32 = 52.;
/// Where a release page's titles start, past the number gutter.
pub(crate) const LISTING_TITLE_X: f32 = CELL_X + LISTING_NUMBER + crate::theme::size::INSET;

/// What a release heading sums up: its discs shown, their tracks and time.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Totals {
    pub discs: usize,
    pub count: usize,
    pub duration: f64,
    pub complete: bool,
}

/// Section offsets are in the displayed table; track keys and pages stay dense.
#[derive(Clone, Default)]
pub struct Sections(Arc<[Section]>);
pub(crate) struct Section {
    /// The first row of the heading.
    header: usize,
    /// Physical rows occupied by this one selectable heading.
    pub(crate) span: usize,
    end: usize,
    before: usize,
    pub(crate) kind: Heading,
    pub(crate) disc: Arc<Disc>,
}

#[derive(Clone, Copy)]
pub(crate) enum Heading {
    Album(Totals),
    Divider {
        grouped: bool,
        count: usize,
        duration: Option<f64>,
    },
}

impl Section {
    fn playback_owner(&self) -> PlaybackOwner {
        match self.kind {
            Heading::Album(_) => PlaybackOwner::Release,
            Heading::Divider { .. } => PlaybackOwner::Disc,
        }
    }

    pub(crate) fn release(&self) -> Option<&crate::collection::Membership> {
        match self.kind {
            Heading::Album(_) => self.disc.release.as_deref(),
            Heading::Divider { .. } => None,
        }
    }

    fn key(&self) -> RowKey {
        match self.release() {
            Some(member) => RowKey::Release(member.key.clone()),
            None => RowKey::Disc(self.disc.id.clone()),
        }
    }

    fn matches(&self, key: &RowKey) -> bool {
        match (self.release(), key) {
            (Some(member), RowKey::Release(id)) => member.key.same(id),
            (None, RowKey::Disc(id)) => self.disc.id.same(id),
            _ => false,
        }
    }
}
impl Sections {
    pub fn new(
        groups: impl IntoIterator<Item = (Arc<Disc>, usize, Option<f64>)>,
        grouping: Grouping,
    ) -> Self {
        let groups: Vec<_> = groups
            .into_iter()
            .filter(|(_, count, _)| *count > 0)
            .collect();
        if grouping == Grouping::Discs && groups.len() < 2 {
            return Self::default();
        }
        let release_of = |i: usize| groups[i].0.release.as_ref().map(|m| &m.key);
        let mut sections = Vec::with_capacity(groups.len());
        let (mut row, mut before) = (0, 0);
        let mut push = |disc: &Arc<Disc>, kind, span, count| {
            let end = row + span + count;
            sections.push(Section {
                header: row,
                span,
                end,
                before,
                kind,
                disc: disc.clone(),
            });
            row = end;
            before += span;
        };
        for (i, (disc, count, duration)) in groups.iter().enumerate() {
            let key = release_of(i);
            let continues = key.is_some() && i > 0 && release_of(i - 1) == key;
            let release = grouping == Grouping::Releases && !continues;
            let divider = grouping == Grouping::Discs || key.is_some();
            if release {
                let mut totals = Totals {
                    complete: true,
                    ..Totals::default()
                };
                let members = groups[i..]
                    .iter()
                    .enumerate()
                    .take_while(|(j, _)| *j == 0 || key.is_some() && release_of(i + j) == key);
                for (_, (_, count, duration)) in members {
                    totals.discs += 1;
                    totals.count += count;
                    totals.duration += duration.unwrap_or_default();
                    totals.complete &= duration.is_some();
                }
                push(
                    disc,
                    Heading::Album(totals),
                    RELEASE_ROWS,
                    if divider { 0 } else { *count },
                );
            }
            if divider {
                push(
                    disc,
                    Heading::Divider {
                        grouped: grouping == Grouping::Releases,
                        count: *count,
                        duration: *duration,
                    },
                    1,
                    *count,
                );
            }
        }
        Self(sections.into())
    }
    /// Every heading row.
    fn rows(&self) -> usize {
        self.0.last().map_or(0, |s| s.before + s.span)
    }
    /// The section whose heading or tracks include `row`.
    fn locate(&self, row: usize) -> Option<&Section> {
        let i = self.0.partition_point(|section| section.header <= row);
        self.0.get(i.checked_sub(1)?)
    }
    /// The section `row` is a heading row of, and which of its rows it is.
    pub(crate) fn heading(&self, row: usize) -> Option<(&Section, usize)> {
        let section = self.locate(row)?;
        (row < section.header + section.span).then(|| (section, row - section.header))
    }
    /// Normalize a pointer hit or a keyboard step into a continuation row.
    fn selection_target(
        &self,
        row: usize,
        previous: Option<&RowKey>,
        keyboard: bool,
    ) -> Option<usize> {
        let (section, slot) = self.heading(row)?;
        if slot == 0 {
            return None;
        }
        Some(
            if keyboard && previous.is_some_and(|key| section.matches(key)) {
                section.header + section.span
            } else {
                section.header
            },
        )
    }
    fn parent(&self, row: usize) -> Option<&Disc> {
        let section = self.locate(row)?;
        (row >= section.header + section.span && row < section.end).then_some(&section.disc)
    }
    /// The heading rows above `row`.
    fn preceding(&self, row: usize) -> usize {
        self.locate(row).map_or(0, |section| {
            section.before + (row - section.header).min(section.span)
        })
    }
    fn data_index(&self, row: usize) -> Option<usize> {
        self.heading(row)
            .is_none()
            .then(|| row - self.preceding(row))
    }
    fn display_index(&self, index: usize) -> usize {
        let count = self
            .0
            .partition_point(|section| section.header - section.before <= index);
        match count.checked_sub(1) {
            Some(i) => index + self.0[i].before + self.0[i].span,
            None => index,
        }
    }
}
struct Rows {
    data: Contents,
    sections: Sections,
}
impl Rows {
    fn len(&self) -> usize {
        self.sections.rows()
            + match &self.data {
                Contents::Folder { sorted, .. } => sorted.len(),
                Contents::Library(p) => p.keys.len(),
            }
    }
    fn key(&self, row: usize) -> Option<RowKey> {
        if let Some((section, _)) = self.sections.heading(row) {
            return Some(section.key());
        }
        let ix = self.sections.data_index(row)?;
        match &self.data {
            Contents::Folder { sorted, .. } => sorted.get(ix).map(|t| key(t)),
            Contents::Library(p) => p.keys.get(ix).map(|k| RowKey::Key(*k)),
        }
    }
    fn position(&self, k: &RowKey) -> Option<usize> {
        if matches!(k, RowKey::Disc(_) | RowKey::Release(_)) {
            return self
                .sections
                .0
                .iter()
                .find(|section| section.matches(k))
                .map(|section| section.header);
        }
        let ix = match (&self.data, k) {
            (Contents::Folder { sorted, .. }, RowKey::Track(source, disc)) => sorted
                .iter()
                .position(|t| &t.source == source && &t.disc == disc),
            (Contents::Library(p), RowKey::Key(k)) => p.keys.iter().position(|x| x == k),
            _ => None,
        }?;
        Some(self.sections.display_index(ix))
    }
    fn track_key(&self, track: &Track, library_id: Option<i64>) -> Option<RowKey> {
        match &self.data {
            Contents::Folder { sorted, .. } => {
                sorted.iter().find(|t| t.same_item(track)).map(|t| key(t))
            }
            Contents::Library(p) => {
                let id = library_id.or(track.library_id).or_else(|| {
                    p.cache
                        .values()
                        .find(|r| r.track.same_item(track))
                        .map(|r| r.id)
                })?;
                let identities = if p.scope.keys_are_entries() {
                    &p.playlist_tracks[..]
                } else {
                    &p.keys
                };
                let index = identities.iter().position(|&k| k == id)?;
                Some(RowKey::Key(p.keys[index]))
            }
        }
    }

    fn playlist_row_matches(
        &self,
        row: usize,
        occurrence: crate::queue::PlaylistOccurrence,
    ) -> Option<bool> {
        let Contents::Library(p) = &self.data else {
            return None;
        };
        let Scope::Playlist(playlist) = p.scope else {
            return None;
        };
        Some(
            playlist == occurrence.playlist
                && self.sections.data_index(row).and_then(|i| p.keys.get(i))
                    == Some(&occurrence.entry),
        )
    }

    fn row(&self, row: usize) -> Option<&Row> {
        match &self.data {
            Contents::Library(p) => p.cache.get(p.keys.get(self.sections.data_index(row)?)?),
            Contents::Folder { .. } => None,
        }
    }
    /// Range selection visits tracks; ordinary arrow navigation can still focus a CD header.
    fn adjacent_track(&self, current: Option<usize>, direction: isize) -> Option<usize> {
        let last = self.len().checked_sub(1)?;
        let first = self.sections.display_index(0);
        let step = |i: usize| i.saturating_add_signed(direction).clamp(first, last);
        let mut next = current.map_or(first, step);
        while self.sections.heading(next).is_some() {
            let after = step(next);
            if after == next {
                break;
            }
            next = after;
        }
        Some(next)
    }
    fn track(&self, row: usize) -> Option<&Arc<Track>> {
        match &self.data {
            Contents::Folder { sorted, .. } => sorted.get(self.sections.data_index(row)?),
            Contents::Library(_) => self.row(row).map(|r| &r.track),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Selection {
    marked: Arc<HashSet<RowKey>>,
    anchor: Option<RowKey>,
    cursor: Option<RowKey>,
    #[serde(skip)]
    ordered: std::cell::OnceCell<Arc<Targets>>,
}
impl Selection {
    pub fn len(&self) -> usize {
        self.marked.len()
    }

    fn modify(
        &mut self,
        rows: &Rows,
        primary: Option<usize>,
        at: usize,
        range: bool,
        additive: bool,
    ) {
        self.ordered.take();
        let marked = Arc::make_mut(&mut self.marked);
        if marked.is_empty()
            && let Some(k) = primary
                .and_then(|i| rows.key(i))
                .filter(|k| matches!(k, RowKey::Track(..) | RowKey::Key(_)))
        {
            marked.insert(k.clone());
            self.anchor = Some(k);
        }
        let Some(clicked) = rows
            .key(at)
            .filter(|k| matches!(k, RowKey::Track(..) | RowKey::Key(_)))
        else {
            return;
        };
        self.cursor = Some(clicked.clone());
        if range {
            let from = self
                .anchor
                .as_ref()
                .and_then(|k| rows.position(k))
                .unwrap_or(at);
            if !additive {
                marked.clear();
            }
            marked.extend(
                (from.min(at)..=from.max(at))
                    .filter_map(|i| rows.key(i))
                    .filter(|k| matches!(k, RowKey::Track(..) | RowKey::Key(_))),
            );
            self.anchor.get_or_insert(clicked);
        } else {
            if !marked.remove(&clicked) {
                marked.insert(clicked.clone());
            }
            self.anchor = Some(clicked);
        }
    }
}

pub struct MusicTable {
    rows: Rows,
    /// The discs of the release or CD page shown, which its header names.
    pub page_discs: Arc<[Arc<Disc>]>,
    /// Whether the page shown credits several artists, so each of its rows
    /// names its artist: beside the title in a wide list, beneath it in a
    /// narrow one.
    compilation: bool,
    /// Whether the page's list is wide enough for an artist column.
    listing_wide: bool,
    /// The first row of the heading under the pointer, which lights up as
    /// one block across its rows.
    hovered_heading: Option<usize>,
    folder_sections: Sections,
    programs: Arc<[Arc<Disc>]>,
    playing_folder_release: Option<DiscId>,
    pub folder_page: Option<Page>,
    pub scanning_folder: Option<ScanningFolder>,
    pub layouts: Layouts,
    context: ContextKind,
    columns: ColumnInteraction,
    /// The painted cover edge and the row height that keeps it whole. They
    /// follow the Cover column live, including while its boundary is dragged.
    cover: f32,
    row_height: f32,
    /// The cover edge of the saved layout, which chooses the decoded size.
    /// It holds still while a column boundary is dragged.
    settled_cover: f32,
    pub media_revision: u64,
    cover_programs: HashMap<DiscId, Arc<Disc>>,
    pub sort: Option<(Field, ColumnSort)>,
    selection: Selection,
    primary: Option<RowKey>,
    focus: Option<FocusHandle>,
    pub player: Entity<Player>,
    pub catalog: Entity<Catalog>,
    browser: WeakEntity<crate::browser::Browser>,
    /// What an empty table says: loading, no match, or only subfolders.
    pub empty: SharedString,
    /// An empty folder with subfolders offers to include them.
    pub offer_subfolders: bool,
    /// An empty library offers to add a music folder.
    pub offer_library: bool,
    /// Folder sources whose audio header could not be read.
    pub unreadable: Arc<HashSet<PathBuf>>,
    keys_ticket: Ticket,
    page_ticket: Ticket,
    visible: Range<usize>,
    thumbnails: thumbnails::WindowDemand,
    analysis: analysis_cells::AnalysisCells,
    release_layout: release_list::ReleaseLayout,
    /// Bumps when the table switches views; late results are dropped.
    view: u64,
}

/// Restores the selection after the rows changed under it. The view stays
/// where the listener left it: GPUI Kit scrolls to a newly selected row,
/// which would pull the view back to the selection on every update.
pub fn reselect<D: TableDelegate>(
    t: &mut TableState<D>,
    ix: Option<usize>,
    cx: &mut Context<TableState<D>>,
) {
    match ix {
        Some(ix) if t.selected_row() == Some(ix) => {}
        Some(ix) => {
            t.set_selected_row(ix, cx);
            t.vertical_scroll_handle
                .0
                .borrow_mut()
                .deferred_scroll_to_item = None;
        }
        None if t.selected_row().is_some() => t.clear_selection(cx),
        None => {}
    }
}
/// Replaces the rows of a folder view while it is being discovered. Once
/// the listener has scrolled, the row at the top of the view stays there
/// when rows are sorted in or removed above it.
pub fn set_rows_in_place(
    t: &mut TableState<MusicTable>,
    rows: TrackList,
    sections: Sections,
    cx: &mut Context<TableState<MusicTable>>,
) {
    let top = top_anchor(t);
    t.delegate_mut().set_rows(rows, sections, cx);
    restore_anchor(t, &top);
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Viewport {
    pub(crate) anchor: Option<RowKey>,
    within_row: f32,
    /// Physical continuation row within a logical heading. Older bookmarks start at its top.
    heading_slot: usize,
    scroll: f32,
    horizontal: f32,
}
impl Viewport {
    pub fn capture<D: TableDelegate>(
        table: &TableState<D>,
        height: f32,
        key: impl FnOnce(usize) -> Option<RowKey>,
    ) -> Self {
        let offset = table.vertical_scroll_handle.0.borrow().base_handle.offset();
        let scroll = (-f32::from(offset.y)).max(0.);
        let first = (scroll / height) as usize;
        Self {
            anchor: (scroll > 0.).then(|| key(first)).flatten(),
            heading_slot: 0,
            within_row: scroll - first as f32 * height,
            scroll,
            horizontal: (-f32::from(table.horizontal_scroll_handle.offset().x)).max(0.),
        }
    }

    pub fn restore<D: TableDelegate>(
        &self,
        table: &TableState<D>,
        height: f32,
        position: impl FnOnce(&RowKey) -> Option<usize>,
    ) {
        let y = self.offset_for(height, position);
        // UniformList clamps against the destination's content during prepaint.
        let mut scroll = table.vertical_scroll_handle.0.borrow_mut();
        scroll.deferred_scroll_to_item = None;
        scroll.base_handle.set_offset(point(px(0.), px(-y.max(0.))));
        table
            .horizontal_scroll_handle
            .set_offset(point(px(-self.horizontal.max(0.)), px(0.)));
    }

    pub fn is_at_start(&self) -> bool {
        self.scroll == 0. && self.horizontal == 0.
    }
    fn offset_for(&self, height: f32, position: impl FnOnce(&RowKey) -> Option<usize>) -> f32 {
        self.anchor
            .as_ref()
            .and_then(position)
            .map_or(self.scroll, |row| {
                row as f32 * height + self.within_row.clamp(0., height - 0.01)
            })
    }
}
pub(crate) fn top_anchor(t: &TableState<MusicTable>) -> Viewport {
    if t.delegate().is_listing() {
        return release_list::bookmark(t);
    }
    let rows = &t.delegate().rows;
    let mut slot = 0;
    let mut view = Viewport::capture(t, t.delegate().row_height, |row| {
        slot = rows.sections.heading(row).map_or(0, |(_, slot)| slot);
        rows.key(row)
    });
    view.heading_slot = slot;
    view
}
pub(crate) fn restore_anchor(t: &mut TableState<MusicTable>, viewport: &Viewport) {
    if t.delegate().is_listing() {
        release_list::restore(t, viewport);
        return;
    }
    let rows = &t.delegate().rows;
    viewport.restore(t, t.delegate().row_height, |key| {
        let first = rows.position(key)?;
        Some(
            first
                + rows
                    .sections
                    .heading(first)
                    .map_or(0, |(s, _)| viewport.heading_slot.min(s.span - 1)),
        )
    });
}
/// Starts a newly opened view at its first row.
pub fn scroll_to_top<D: TableDelegate>(t: &mut TableState<D>) {
    let mut scroll = t.vertical_scroll_handle.0.borrow_mut();
    scroll.deferred_scroll_to_item = None;
    scroll.base_handle.set_offset(point(px(0.), px(0.)));
}

/// Whole-program commands capture the musical identity, independent of the table selection.
fn program_actions(
    menu: PopupMenu,
    page: Page,
    name: String,
    browser: WeakEntity<crate::browser::Browser>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let Some(browser) = browser.upgrade() else {
        return menu;
    };
    let (play, add) = match &page {
        Page::Disc(_) => ("Play CD", "Add CD to Playlist"),
        Page::Release(_) => ("Play Release", "Add Release to Playlist"),
    };
    let b = browser.read(cx);
    let table = b.table.downgrade();
    let source = b.playlist_source(&page);
    let catalog = b.catalog.clone();
    let prepare = crate::musical_analysis::presentation::Preparation::program(
        catalog.read(cx).instance,
        &page,
        name.clone(),
    );
    let menu = menu.item(PopupMenuItem::new(play).on_click(move |_, _, cx| {
        let _ = table.update(cx, |t, cx| t.delegate().play_page(&page, cx));
    }));
    let menu = match source {
        Some(source) => {
            let destinations = PopupMenu::build(window, cx, |m, _, cx| {
                crate::panels::library::playlist_destinations(m, &catalog, source, name, cx)
            });
            menu.item(PopupMenuItem::submenu(add, destinations))
        }
        None => menu.item(PopupMenuItem::new(add).disabled(true)),
    };
    menu.when_some(prepare, |menu, p| p.items(menu.separator(), window, cx))
}

pub fn disc_menu(
    menu: PopupMenu,
    disc: &Arc<Disc>,
    browser: WeakEntity<crate::browser::Browser>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let (d, b) = (disc.clone(), browser.clone());
    let menu = menu.item(PopupMenuItem::new("Open CD").on_click(move |_, w, cx| {
        let _ = b.update(cx, |b, cx| b.open_disc(&d, w, cx));
    }));
    let menu = program_actions(
        menu,
        Page::Disc(disc.id.clone()),
        disc.playlist_name(),
        browser.clone(),
        window,
        cx,
    );
    match &disc.release {
        Some(m) => release_items(
            menu.separator(),
            m.key.clone(),
            m.title.clone(),
            disc.root,
            browser,
            window,
            cx,
        ),
        None => menu,
    }
}

pub fn release_items(
    menu: PopupMenu,
    key: DiscId,
    title: String,
    root: Option<crate::store::RootId>,
    browser: WeakEntity<crate::browser::Browser>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let page = Page::Release(key.clone());
    let shown = browser
        .upgrade()
        .is_some_and(|b| b.read(cx).shows_release(&key));
    let (b, label) = (browser.clone(), title.clone());
    let menu = menu.when(!shown, |menu| {
        menu.item(
            PopupMenuItem::new("Open Release").on_click(move |_, w, cx| {
                let _ = b.update(cx, |b, cx| b.open_release(&key, label.clone(), root, w, cx));
            }),
        )
    });
    program_actions(menu, page, title, browser, window, cx)
}

/// Sends the playable tracks of `targets` to the player once they are known.
pub fn queue_targets(
    catalog: &Entity<Catalog>,
    player: &Entity<Player>,
    targets: Targets,
    command: impl FnOnce(crate::queue::Selection) -> Command + 'static,
    cx: &mut App,
) {
    let selection = catalog.read(cx).queue_selection(targets, cx);
    let catalog = catalog.clone();
    let player = player.clone();
    cx.spawn(async move |cx| match selection.await {
        Ok(selection) if !selection.tracks.is_empty() => {
            player.update(cx, |p, cx| p.command(command(selection), cx))
        }
        result => catalog.update(cx, |_, cx| {
            cx.emit(crate::catalog::CatalogEvent::Notice(
                result.err().map_or_else(
                    || "No available tracks in this selection.".into(),
                    |e| format!("{e:#}"),
                ),
            ))
        }),
    })
    .detach();
}

fn sort_folder(
    sorted: &mut TrackList,
    sort: Option<(Field, ColumnSort)>,
    marks: impl Fn(&Track) -> Mark,
    listening: impl Fn(&Track) -> crate::listening::Totals,
) {
    if let Some((f, order)) = sort {
        let rows = Arc::make_mut(sorted);
        match f {
            Field::Length => rows.sort_by(|a, b| {
                a.duration
                    .partial_cmp(&b.duration)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            Field::Disc => rows.sort_by_key(|t| t.disc_number),
            Field::Year => rows.sort_by_key(|t| t.year),
            Field::Number => rows.sort_by_key(|t| t.display_number()),
            Field::Rating => rows.sort_by_cached_key(|t| marks(t).rating),
            Field::Plays => rows.sort_by_cached_key(|t| listening(t).plays),
            Field::LastPlayed => rows.sort_by_cached_key(|t| listening(t).last_played),
            Field::ListeningTime => rows.sort_by_cached_key(|t| listening(t).credited_us),
            _ => rows.sort_by_cached_key(|t| f.value(t, Mark::default()).to_lowercase()),
        }
        if order == ColumnSort::Descending {
            rows.reverse();
        }
    }
}

impl MusicTable {
    pub fn new(
        player: Entity<Player>,
        catalog: Entity<Catalog>,
        layouts: Layouts,
        browser: WeakEntity<crate::browser::Browser>,
    ) -> Self {
        Self {
            player,
            catalog,
            browser,
            rows: Rows {
                sections: Sections::default(),
                data: Contents::Folder {
                    original: Arc::default(),
                    sorted: Arc::default(),
                },
            },
            page_discs: Arc::default(),
            hovered_heading: None,
            compilation: false,
            listing_wide: false,
            programs: Arc::default(),
            playing_folder_release: None,
            folder_page: None,
            scanning_folder: None,
            folder_sections: Sections::default(),
            layouts,
            context: ContextKind::Mixed,
            columns: ColumnInteraction::default(),
            cover: THUMBNAIL,
            row_height: row_height(),
            settled_cover: THUMBNAIL,
            media_revision: 0,
            cover_programs: HashMap::new(),
            sort: None,
            selection: Default::default(),
            primary: None,
            focus: None,
            empty: SharedString::default(),
            offer_subfolders: false,
            offer_library: false,
            unreadable: Arc::default(),
            keys_ticket: Ticket::default(),
            page_ticket: Ticket::default(),
            visible: 0..0,
            thumbnails: Default::default(),
            analysis: Default::default(),
            release_layout: Default::default(),
            view: 0,
        }
    }
    fn layout(&self) -> &Layout {
        self.layouts.get(self.context)
    }
    fn layout_mut(&mut self) -> &mut Layout {
        self.layouts.get_mut(self.context)
    }
    pub fn set_context(
        table: &mut TableState<Self>,
        context: ContextKind,
        cx: &mut Context<TableState<Self>>,
    ) {
        // A release page lists tracks in their musical order.
        if context == ContextKind::Release {
            table.delegate_mut().sort = None;
        }
        if table.delegate().context != context {
            let delegate = table.delegate_mut();
            delegate.layouts.initialize(context);
            delegate.context = context;
            delegate.release_layout = Default::default();
            table
                .horizontal_scroll_handle
                .set_offset(point(px(0.), px(0.)));
            table.refresh(cx);
        }
    }
    /// Sizes covers and rows from the Cover column and returns the row
    /// height. The row at the top of the view stays there when it changes.
    pub fn sync_rows(table: &mut TableState<Self>) -> f32 {
        let d = table.delegate();
        if d.context == ContextKind::Release {
            let row = d.listing_pitch();
            table.delegate_mut().row_height = row;
            return row;
        }
        let column = d
            .layout()
            .columns
            .iter()
            .position(|c| c.field == Field::Cover);
        let settled = column.map(|ix| d.layout().widths(d.columns.viewport)[ix]);
        let live = column
            .and_then(|ix| table.col_width(ix))
            .map(f32::from)
            .or(settled);
        let cover = live.map_or(THUMBNAIL, cover_edge);
        let row = cover_row_height(table, d.cover, cover);
        let d = table.delegate_mut();
        d.cover = cover;
        d.row_height = row;
        if !d.columns.is_resizing() {
            d.settled_cover = settled.map_or(THUMBNAIL, cover_edge);
        }
        row
    }
    fn clear_hidden_sort(&mut self, cx: &mut Context<TableState<Self>>) {
        if self
            .sort
            .is_some_and(|(field, _)| !self.layout().has(field))
        {
            self.sort = None;
            match self.rows.data {
                Contents::Folder { .. } => self.apply_sort(cx),
                Contents::Library(_) => self.query(cx),
            }
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.len() == 0
    }
    pub fn track(&self, ix: usize) -> Option<&Arc<Track>> {
        self.rows.track(ix)
    }
    pub fn is_loading(&self) -> bool {
        matches!(&self.rows.data, Contents::Library(p) if !p.loaded)
    }
    /// The playlist shown in its own order, which drag and drop may change.
    fn reorderable(&self) -> Option<PlaylistId> {
        if let Contents::Library(p) = &self.rows.data
            && let Scope::Playlist(id) = p.scope
            && p.search.is_empty()
            && self.sort.is_none()
        {
            return Some(id);
        }
        None
    }
    fn mark(&self, ix: usize, cx: &App) -> Mark {
        let catalog = self.catalog.read(cx);
        match &self.rows.data {
            Contents::Library(_) => self
                .rows
                .row(ix)
                .map_or_else(Mark::default, |r| catalog.mark(r.id)),
            Contents::Folder { .. } => self
                .rows
                .track(ix)
                .map_or_else(Mark::default, |t| catalog.mark_of(t)),
        }
    }

    pub fn set_rows(&mut self, rows: TrackList, sections: Sections, cx: &App) {
        if !matches!(self.rows.data, Contents::Folder { .. }) {
            self.keys_ticket.next();
            self.page_ticket.next();
            self.view += 1;
            self.clear_marks();
        }
        self.selection.ordered.take();
        self.folder_sections = sections;
        self.rows.data = Contents::Folder {
            original: rows,
            sorted: Arc::default(),
        };
        self.apply_sort(cx);
    }
    /// Shows a library view, or refreshes it when it is already shown.
    pub fn show_library(
        &mut self,
        scope: Scope,
        search: String,
        grouped: bool,
        requested_child: Option<Scope>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let same = matches!(&self.rows.data, Contents::Library(p) if p.scope == scope);
        if same {
            if let Contents::Library(p) = &mut self.rows.data {
                p.search = search;
                p.grouped = grouped;
                p.requested_child = requested_child;
            }
        } else {
            self.view += 1;
            self.clear_marks();
            self.page_discs = Arc::default();
            self.rows.sections = Sections::default();
            self.rows.data = Contents::Library(Box::new(Paged {
                catalog: None,
                scope,
                search,
                keys: Arc::default(),
                playlist_tracks: Vec::new(),
                requested_child,
                child_row: None,
                cache: HashMap::new(),
                loaded: false,
                refresh_metadata: true,
                playlist_edit: None,
                grouped,
            }));
        }
        self.query(cx);
    }
    /// Queries the library view again, keeping the rows on screen until the
    /// new listing arrives.
    pub fn query(&mut self, cx: &mut Context<TableState<Self>>) {
        self.query_listing(true, cx);
    }

    pub fn playlist_entries_changed(
        &mut self,
        id: PlaylistId,
        change: &crate::catalog::PlaylistEntriesChange,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Contents::Library(p) = &mut self.rows.data else {
            return;
        };
        if p.scope != Scope::Playlist(id) {
            return;
        }
        p.playlist_edit
            .get_or_insert_with(HashSet::new)
            .extend(change.adopted_files.iter().cloned());
        if !change.removed.is_empty() {
            let removed: HashSet<_> = change.removed.iter().copied().map(RowKey::Key).collect();
            Arc::make_mut(&mut self.selection.marked).retain(|key| !removed.contains(key));
            self.selection.ordered.take();
            self.selection.anchor.take_if(|key| removed.contains(key));
            if self
                .selection
                .cursor
                .take_if(|key| removed.contains(key))
                .is_some()
            {
                self.selection.cursor = self.selection.anchor.clone();
            }
        }
        self.query_listing(false, cx);
    }

    /// Keep the current playlist painted while fetching rows its new order will expose.
    fn prepare_playlist_rows(
        t: &TableState<Self>,
        keys: &[i64],
        generation: u64,
        cx: &App,
    ) -> Option<impl Future<Output = anyhow::Result<Vec<Row>>> + use<>> {
        let d = t.delegate();
        let Contents::Library(p) = &d.rows.data else {
            return None;
        };
        let adopted = p.playlist_edit.as_ref()?;
        // A short playlist can grow into unused viewport space.
        let visible = d.playlist_window(&top_anchor(t), keys, 48);
        let mut wanted: Vec<_> = keys[visible]
            .iter()
            .filter(|key| !p.cache.contains_key(key))
            .copied()
            .collect();
        if !adopted.is_empty() {
            wanted.extend(keys.iter().copied().filter(|key| {
                p.cache.get(key).is_some_and(|row| {
                    let track = &row.track;
                    adopted.contains(&store::path_key(&track.source))
                        || track
                            .disc
                            .as_ref()
                            .is_some_and(|d| adopted.contains(&store::path_key(&d.sheet)))
                })
            }));
        }
        (!wanted.is_empty()).then(|| d.load_rows(p.scope, wanted, &d.keys_ticket, generation, cx))
    }

    fn playlist_window(
        &self,
        viewport: &Viewport,
        keys: &[i64],
        minimum_span: usize,
    ) -> Range<usize> {
        let height = self.row_height;
        let y = viewport.offset_for(height, |key| match key {
            RowKey::Key(id) => keys.iter().position(|key| key == id),
            _ => None,
        });
        let span = self.visible.len().max(minimum_span);
        let start = ((y / height) as usize).min(keys.len().saturating_sub(span));
        start..(start + span).min(keys.len())
    }

    fn query_listing(&mut self, refresh_metadata: bool, cx: &mut Context<TableState<Self>>) {
        let Contents::Library(p) = &mut self.rows.data else {
            return;
        };
        let Some(store) = self.catalog.read(cx).handle() else {
            return;
        };
        p.refresh_metadata |= refresh_metadata;
        p.loaded = false;
        let refresh_metadata = p.refresh_metadata;
        let q = store::Query {
            scope: p.scope,
            search: p.search.clone(),
            order: self
                .sort
                .and_then(|(f, d)| Some((f.order()?, d == ColumnSort::Descending))),
        };
        let generation = self.keys_ticket.next();
        let view = self.view;
        let grouped = p.grouped && self.sort.is_none();
        let page = matches!(p.scope, Scope::Album(_) | Scope::Release(_));
        let grouping = if page {
            Grouping::Discs
        } else {
            Grouping::Releases
        };
        let child = p.requested_child;
        let listing = store.query(&self.keys_ticket, generation, move |s| {
            if let Some(trace) = crate::diagnostics::get() {
                trace
                    .track_listings
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let (mut listing, albums) = s.table_listing(&q, grouped, child)?;
            let groups: Vec<_> = albums
                .into_iter()
                .map(|a| {
                    let count = a.count;
                    let duration = a.complete.then_some(a.duration);
                    (Arc::new(Disc::from_album(a)), count, duration)
                })
                .collect();
            let discs: Arc<[Arc<Disc>]> = if let Some(albums) = listing.page_albums.take() {
                albums
                    .into_iter()
                    .map(|album| Arc::new(Disc::from_album(album)))
                    .collect()
            } else if page {
                groups.iter().map(|(d, _, _)| d.clone()).collect()
            } else {
                Arc::default()
            };
            Ok((
                listing,
                Sections::new(groups, grouping),
                discs,
                Some(s.catalog_instance()?),
            ))
        });
        let browser = self.browser.clone();
        cx.spawn(async move |this, cx| {
            let mut result = listing.await;
            let mut prepared = Vec::new();
            if !refresh_metadata && let Ok((listing, _, _, _)) = &result {
                let rows = this.update(cx, |t, cx| {
                    let d = t.delegate();
                    if d.view != view || !d.keys_ticket.is_current(generation) {
                        return None;
                    }
                    Self::prepare_playlist_rows(t, &listing.keys, generation, cx)
                });
                if let Ok(Some(rows)) = rows {
                    match rows.await {
                        Ok(rows) => prepared = rows,
                        Err(e) if store::is_canceled(&e) => return,
                        Err(e) => result = Err(e),
                    }
                }
            }
            let applied = this.update(cx, |t, cx| {
                if t.delegate().view != view || !t.delegate().keys_ticket.is_current(generation) {
                    return None;
                }
                let (listing, sections, discs, catalog) = match result {
                    Ok(listing) => listing,
                    Err(e) if store::is_canceled(&e) => return None,
                    Err(e) => {
                        t.delegate_mut().empty = format!("{e:#}").into();
                        if let Contents::Library(p) = &mut t.delegate_mut().rows.data
                            && p.playlist_edit.is_some()
                        {
                            p.loaded = true;
                            cx.notify();
                            return None;
                        }
                        Default::default()
                    }
                };
                let selected = t.selected_row().and_then(|i| t.delegate().rows.key(i));
                let anchor = top_anchor(t);
                let playlist_window = match &t.delegate().rows.data {
                    Contents::Library(p) if p.playlist_edit.is_some() => {
                        Some(t.delegate().playlist_window(&anchor, &listing.keys, 1))
                    }
                    _ => None,
                };
                let count = listing.keys.len();
                if refresh_metadata {
                    t.delegate_mut().media_revision = generation;
                }
                t.delegate_mut().rows.sections = sections;
                t.delegate_mut().page_discs = discs;
                if page {
                    let discs = t.delegate().page_discs.clone();
                    let credit = discs.first().and_then(|d| d.album_artist());
                    Self::set_page_tracks(
                        t,
                        credit,
                        listing.page_artists.iter().map(String::as_str),
                        cx,
                    );
                }
                t.delegate_mut().selection.ordered.take();
                if let Contents::Library(p) = &mut t.delegate_mut().rows.data {
                    if refresh_metadata || p.catalog != catalog {
                        p.cache.clear();
                    } else if p.playlist_edit.is_some() {
                        let keep: HashSet<_> = listing
                            .keys
                            .iter()
                            .filter(|key| p.cache.contains_key(key))
                            .copied()
                            .collect();
                        p.cache.retain(|key, _| keep.contains(key));
                        for row in prepared {
                            if p.cache.get(&row.key) != Some(&row) {
                                p.cache.insert(row.key, row);
                            }
                        }
                    }
                    p.keys = listing.keys.into();
                    p.playlist_tracks = listing.playlist_tracks;
                    p.child_row = listing.child_row;
                    p.requested_child = None;
                    p.loaded = true;
                    p.catalog = catalog;
                    p.refresh_metadata = false;
                    p.playlist_edit = None;
                    if let Some(window) = &playlist_window {
                        p.trim_cache(window.clone());
                    }
                }
                let ix = selected.and_then(|k| t.delegate().rows.position(&k));
                reselect(t, ix, cx);
                t.delegate_mut().page_ticket.next();
                restore_anchor(t, &anchor);
                let d = t.delegate_mut();
                let visible = playlist_window.unwrap_or_else(|| d.visible.clone());
                d.request_rows(visible, refresh_metadata, cx);
                cx.notify();
                Some((count, listing.duration))
            });
            if let Ok(Some((count, duration))) = applied {
                let _ = browser.update(cx, |b, cx| b.library_listed(count, duration, cx));
            }
        })
        .detach();
    }
    /// Fetches the rows around the visible range that are not in memory.
    /// `stale` refetches rows already shown, after the library changed.
    fn request_rows(
        &mut self,
        visible: Range<usize>,
        stale: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Contents::Library(p) = &self.rows.data else {
            return;
        };
        let start = (visible.start - self.rows.sections.preceding(visible.start))
            .saturating_sub(PREFETCH)
            .min(p.keys.len());
        let end = ((visible.end - self.rows.sections.preceding(visible.end)).max(start + 48)
            + PREFETCH)
            .min(p.keys.len());
        let wanted: Vec<i64> = p.keys[start..end]
            .iter()
            .filter(|k| stale || !p.cache.contains_key(k))
            .copied()
            .collect();
        if wanted.is_empty() {
            return;
        }
        let generation = self.page_ticket.next();
        let view = self.view;
        let rows = self.load_rows(p.scope, wanted, &self.page_ticket, generation, cx);
        cx.spawn(async move |this, cx| {
            let Ok(rows) = rows.await else { return };
            let _ = this.update(cx, |t, cx| {
                let d = t.delegate_mut();
                if d.view != view || !d.page_ticket.is_current(generation) {
                    return;
                }
                let visible = d.visible.start - d.rows.sections.preceding(d.visible.start)
                    ..d.visible.end - d.rows.sections.preceding(d.visible.end);
                if let Contents::Library(p) = &mut d.rows.data {
                    for r in rows {
                        p.cache.insert(r.key, r);
                    }
                    p.trim_cache(visible);
                }
                d.sync_thumbnails(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn load_rows(
        &self,
        scope: Scope,
        keys: Vec<i64>,
        ticket: &Ticket,
        generation: u64,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<Vec<Row>>> + use<> {
        if let Some(trace) = crate::diagnostics::get() {
            trace
                .track_pages
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            trace
                .track_page_rows
                .fetch_add(keys.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        self.catalog
            .read(cx)
            .view_rows(scope, keys, ticket, generation)
    }

    fn apply_sort(&mut self, cx: &App) {
        self.selection.ordered.take();
        let marks = |t: &Track| self.catalog.read(cx).mark_of(t);
        let Contents::Folder { original, sorted } = &mut self.rows.data else {
            return;
        };
        self.rows.sections = if self.sort.is_none() {
            self.folder_sections.clone()
        } else {
            Sections::default()
        };
        *sorted = original.clone();
        sort_folder(sorted, self.sort, marks, |t| {
            self.catalog.read(cx).listening_of(t)
        });
    }
    pub fn marks_changed(
        t: &mut TableState<Self>,
        changes: &crate::catalog::MarkChanges,
        filtered: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        let table = t.delegate();
        let rating_order =
            changes.ratings_changed() && matches!(table.sort, Some((Field::Rating, _)));
        match &table.rows.data {
            Contents::Library(p)
                if filtered || (p.scope == Scope::Liked && changes.likes_changed()) =>
            {
                t.delegate_mut().query_listing(false, cx);
            }
            Contents::Library(p)
                if rating_order && {
                    let tracks = if p.scope.keys_are_entries() {
                        &p.playlist_tracks[..]
                    } else {
                        &p.keys[..]
                    };
                    !p.loaded || tracks.iter().any(|id| changes.ids.contains(id))
                } =>
            {
                t.delegate_mut().query_listing(false, cx)
            }
            Contents::Folder { original, .. }
                if rating_order
                    && original
                        .iter()
                        .any(|track| changes.locators.contains(&store::Locator::of(track))) =>
            {
                let selected = t.selected_row().and_then(|i| table.rows.key(i));
                let anchor = top_anchor(t);
                t.delegate_mut().apply_sort(cx);
                reselect(t, selected.and_then(|key| t.delegate().position(&key)), cx);
                restore_anchor(t, &anchor);
                cx.notify();
            }
            _ => {
                let shows_change = if table.is_listing() {
                    changes.likes_changed()
                } else {
                    table
                        .layout()
                        .columns
                        .iter()
                        .any(|column| match column.field {
                            Field::Favorite => changes.likes_changed(),
                            Field::Rating => changes.ratings_changed(),
                            _ => false,
                        })
                };
                if shows_change
                    && table.visible.clone().any(|row| match &table.rows.data {
                        Contents::Library(_) => table
                            .rows
                            .row(row)
                            .is_some_and(|r| changes.ids.contains(&r.id)),
                        Contents::Folder { .. } => table
                            .rows
                            .track(row)
                            .is_some_and(|t| changes.locators.contains(&store::Locator::of(t))),
                    })
                {
                    cx.notify();
                }
            }
        }
    }

    pub fn listening_changed(
        t: &mut TableState<Self>,
        order: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        let table = t.delegate();
        let sorted = table.sort.is_some_and(|(field, _)| {
            field == Field::ListeningTime || (order && field.listening())
        });
        match &table.rows.data {
            Contents::Library(p) if sorted || (order && p.scope == Scope::RecentlyPlayed) => {
                t.delegate_mut().query(cx);
            }
            Contents::Folder { .. } if sorted => {
                let selected = t.selected_row().and_then(|i| table.rows.key(i));
                t.delegate_mut().apply_sort(cx);
                if let Some(row) = selected.and_then(|key| t.delegate().position(&key)) {
                    t.set_selected_row(row, cx);
                }
                cx.notify();
            }
            _ if table.layout().columns.iter().any(|c| c.field.listening()) => cx.notify(),
            _ => {}
        }
    }
    /// Header clicks cycle ascending, descending, and the view's own order.
    fn cycle_sort(&mut self, field: Field, cx: &mut Context<TableState<Self>>) {
        if !field.sortable() {
            return;
        }
        self.sort = next_sort(self.sort, field);
        match self.rows.data {
            Contents::Folder { .. } => self.apply_sort(cx),
            Contents::Library(_) => self.query(cx),
        }
    }
    /// Whether a release page lists the shown tracks: a list without
    /// column headings.
    pub fn is_listing(&self) -> bool {
        self.context == ContextKind::Release
    }
    /// A release page's row height: two lines only for a compilation whose
    /// list is too narrow to give its artists a column.
    fn listing_pitch(&self) -> f32 {
        listing_pitch(self.compilation, self.listing_wide)
    }
    /// Whether a list `width` logical pixels wide would change the rows'
    /// height.
    pub(crate) fn listing_pitch_changes(&self, width: f32) -> bool {
        listing_pitch(self.compilation, width >= LISTING_ARTIST_COLUMN) != self.listing_pitch()
    }
    /// Lays a release page's rows out for a list `width` logical pixels wide.
    pub(crate) fn set_listing_width(&mut self, width: f32) {
        self.listing_wide = width >= LISTING_ARTIST_COLUMN;
        self.row_height = self.listing_pitch();
    }
    /// Lists a release or CD page, naming each track's artist when the
    /// tracks credit several.
    pub fn set_page_tracks<'a>(
        table: &mut TableState<Self>,
        credit: Option<&str>,
        artists: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<TableState<Self>>,
    ) {
        table.delegate_mut().compilation = crate::collection::credits_vary(credit, artists);
        Self::set_context(table, ContextKind::Release, cx);
        cx.notify();
    }
    pub(crate) fn header(&self, ix: usize) -> Option<&Section> {
        self.rows.sections.heading(ix).map(|(section, _)| section)
    }
    /// A heading spans several rows and is selected as one, by its first.
    /// When `row` is a later row of a heading, selects the heading, or the
    /// track after it when the keyboard moved down from the heading, and
    /// returns true. `previous` is the key selected before.
    pub fn select_heading_as_one(
        table: &mut TableState<Self>,
        row: usize,
        previous: Option<&RowKey>,
        keyboard: bool,
        cx: &mut Context<TableState<Self>>,
    ) -> bool {
        let Some(target) = table
            .delegate()
            .rows
            .sections
            .selection_target(row, previous, keyboard)
        else {
            return false;
        };
        table.set_selected_row(target, cx);
        true
    }
    pub fn selected_key(&self, ix: usize) -> Option<RowKey> {
        self.rows.key(ix)
    }
    pub fn bind_focus(
        table: &mut TableState<Self>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let handle = table.focus_handle(cx);
        cx.on_focus(&handle, window, |_, _, cx| cx.notify())
            .detach();
        cx.on_blur(&handle, window, |_, _, cx| cx.notify()).detach();
        table.delegate_mut().focus = Some(handle);
    }

    pub fn set_primary(&mut self, primary: Option<RowKey>) {
        self.primary = primary;
    }

    pub fn cursor_row(&self, primary: Option<usize>) -> Option<usize> {
        self.selection
            .cursor
            .as_ref()
            .and_then(|key| self.position(key))
            .or(primary)
    }
    pub fn position(&self, k: &RowKey) -> Option<usize> {
        self.rows.position(k)
    }
    pub fn first_track(&self) -> usize {
        self.rows.sections.display_index(0)
    }
    pub(crate) fn child_position(&self, key: &RowKey, id: &DiscId) -> Option<usize> {
        match (&self.rows.data, id) {
            (Contents::Library(p), DiscId::Library(id)) => {
                let child = if matches!(key, RowKey::Release(_)) {
                    Scope::Release(*id)
                } else {
                    Scope::Album(*id)
                };
                let (_, row) = p.child_row.filter(|(scope, _)| *scope == child)?;
                self.rows.position(&RowKey::Key(row))
            }
            (Contents::Folder { sorted, .. }, _) => {
                let disc = if matches!(key, RowKey::Release(_)) {
                    self.programs
                        .iter()
                        .filter(|d| d.release.as_ref().is_some_and(|m| m.key.same(id)))
                        .find_map(|d| sorted.iter().position(|t| d.id.contains(t)))
                } else {
                    sorted.iter().position(|t| id.contains(t))
                }?;
                Some(self.rows.sections.display_index(disc))
            }
            _ => None,
        }
    }

    pub fn extend_selection(&mut self, primary: Option<usize>, direction: isize) -> Option<usize> {
        let current = self.cursor_row(primary);
        let next = self.rows.adjacent_track(current, direction)?;
        self.selection
            .modify(&self.rows, primary, next, true, false);
        Some(next)
    }

    pub fn move_selection(&self, selected: Option<usize>, down: bool, cx: &mut App) {
        let Some(playlist) = self.reorderable() else {
            return;
        };
        let Contents::Library(page) = &self.rows.data else {
            return;
        };
        let Targets::Keys(_, entries) = self.targets(None, selected) else {
            return;
        };
        let edge = if down {
            entries.last()
        } else {
            entries.first()
        };
        let Some(index) = edge.and_then(|id| page.keys.iter().position(|k| k == id)) else {
            return;
        };
        if (!down && index == 0) || (down && index + 1 >= page.keys.len()) {
            return;
        }
        let before = page
            .keys
            .get(if down { index + 2 } else { index - 1 })
            .copied();
        self.catalog
            .update(cx, |c, cx| c.move_entries(playlist, entries, before, cx));
    }
    pub fn marked_selection(&self) -> Option<Selection> {
        self.has_selection_cursor().then(|| Selection {
            marked: self.selection.marked.clone(),
            anchor: self.selection.anchor.clone(),
            cursor: self.selection.cursor.clone(),
            ordered: Default::default(),
        })
    }
    pub fn has_selection_cursor(&self) -> bool {
        self.selection.cursor.is_some() || !self.selection.marked.is_empty()
    }
    pub fn restore_marks(&mut self, mut selection: Selection, filtered: bool) {
        if !filtered && !selection.marked.is_empty() {
            let found: HashSet<_> = (0..self.rows.len())
                .filter_map(|i| self.rows.key(i))
                .filter(|key| selection.marked.contains(key))
                .collect();
            if found.len() != selection.marked.len() {
                selection.marked = Arc::new(found);
            }
        }
        if !filtered {
            selection.anchor = selection.anchor.filter(|key| self.position(key).is_some());
            selection.cursor = selection
                .cursor
                .filter(|key| self.position(key).is_some())
                .or_else(|| selection.anchor.clone())
                .or_else(|| {
                    (0..self.rows.len())
                        .filter_map(|row| self.rows.key(row))
                        .find(|key| selection.marked.contains(key))
                });
            selection.anchor = selection.anchor.or_else(|| selection.cursor.clone());
        }
        self.primary = None;
        self.selection = selection;
    }
    pub fn clear_marks(&mut self) {
        self.selection = Default::default();
    }
    /// What an action applies to: the selection, unless `clicked` is a row
    /// outside it, which then stands alone.
    pub fn targets(&self, clicked: Option<usize>, selected: Option<usize>) -> Targets {
        let indices = self.target_indices(clicked, selected);
        match &self.rows.data {
            Contents::Folder { sorted, .. } => Targets::Tracks(
                indices
                    .into_iter()
                    .filter_map(|i| sorted.get(i).cloned())
                    .collect(),
            ),
            Contents::Library(p) => Targets::Keys(
                p.scope,
                indices
                    .into_iter()
                    .filter_map(|i| p.keys.get(i).copied())
                    .collect(),
            ),
        }
    }

    fn target_indices(&self, clicked: Option<usize>, selected: Option<usize>) -> Vec<usize> {
        let marked = &self.selection.marked;
        let lone = match clicked {
            Some(ix) => self
                .rows
                .key(ix)
                .filter(|k| !marked.contains(k))
                .map(|_| ix),
            None if marked.is_empty() => selected,
            None => None,
        };
        let indices: Vec<usize> = match lone {
            Some(ix) => vec![ix],
            None if clicked.is_none() && marked.is_empty() => vec![],
            None => (0..self.rows.len())
                .filter(|&i| self.rows.key(i).is_some_and(|k| marked.contains(&k)))
                .collect(),
        };
        indices
            .into_iter()
            .filter_map(|i| self.rows.sections.data_index(i))
            .collect()
    }
    fn single_target(&self, row: usize) -> Targets {
        let Some(row) = self.rows.sections.data_index(row) else {
            return Targets::Tracks(Vec::new());
        };
        match &self.rows.data {
            Contents::Folder { sorted, .. } => {
                Targets::Tracks(sorted.get(row).cloned().into_iter().collect())
            }
            Contents::Library(p) => {
                Targets::Keys(p.scope, p.keys.get(row).copied().into_iter().collect())
            }
        }
    }
    /// Every row of the view, in display order.
    pub fn all_targets(&self) -> Targets {
        match &self.rows.data {
            Contents::Folder { sorted, .. } => Targets::Tracks(sorted.to_vec()),
            Contents::Library(p) => Targets::Keys(p.scope, p.keys.to_vec()),
        }
    }
    pub fn set_folder_programs(&mut self, programs: Arc<[Arc<Disc>]>, cx: &App) {
        if !Arc::ptr_eq(&self.programs, &programs) {
            self.cover_programs = programs
                .iter()
                .filter(|disc| disc.tracks.iter().any(|t| t.has_disc_context()))
                .map(|disc| (disc.id.clone(), disc.clone()))
                .collect();
            self.programs = programs;
            self.update_playing_folder_release(cx);
        }
    }

    /// Resolve membership once when the track or folder changes, including
    /// discs hidden by a filter. Rendering a heading never scans the folder.
    pub fn update_playing_folder_release(&mut self, cx: &App) {
        self.playing_folder_release =
            self.player
                .read(cx)
                .status
                .track
                .as_ref()
                .and_then(|track| {
                    self.programs
                        .iter()
                        .find(|d| d.id.contains(track))
                        .and_then(|d| d.release.as_ref())
                        .map(|m| m.key.clone())
                });
    }

    fn heading_playback(&self, section: &Section, cx: &App) -> Option<Playback> {
        let Some(member) = section.release() else {
            return self.disc_playback(&section.disc, cx);
        };
        let player = self.player.read(cx);
        let playback = player.playback()?;
        let track = player.status.track.as_ref()?;
        let owns = match &member.key {
            DiscId::Library(id) => self
                .catalog
                .read(cx)
                .playing_disc(track)
                .and_then(|d| d.release.as_ref())
                .is_some_and(|r| r.first == *id),
            id => self.playing_folder_release.as_ref() == Some(id),
        };
        owns.then_some(playback)
    }

    /// Only inspects the table's existing render range and resident rows.
    pub(crate) fn has_visible_playback_below(&self, owner: PlaybackOwner, cx: &App) -> bool {
        self.visible.clone().any(|row| {
            if let Some(track) = self.rows.track(row) {
                self.playback(row, track, cx).is_some()
            } else {
                self.header(row).is_some_and(|heading| {
                    heading.playback_owner() > owner && self.heading_playback(heading, cx).is_some()
                })
            }
        })
    }

    /// Whether `disc` holds the recording the transport owns, and what its
    /// badge shows.
    pub(crate) fn disc_playback(&self, disc: &Disc, cx: &App) -> Option<Playback> {
        let player = self.player.read(cx);
        let playback = player.playback()?;
        let track = player.status.track.as_ref()?;
        disc.owns_playback(track, self.catalog.read(cx))
            .then_some(playback)
    }

    /// What `row` shows when it holds the occurrence the transport owns.
    fn playback(&self, row: usize, t: &Track, cx: &App) -> Option<Playback> {
        let player = self.player.read(cx);
        let playback = player.playback()?;
        let owns = player.status.track.as_ref().is_some_and(|p| p.same_item(t))
            && player
                .playing_entry()
                .and_then(|entry| entry.playlist_occurrence)
                .and_then(|occurrence| self.rows.playlist_row_matches(row, occurrence))
                .unwrap_or(true);
        owns.then_some(playback)
    }

    /// The playback indicator in its slot.
    fn glyph(&self, cx: &App) -> Div {
        self.player.read(cx).playback_glyph()
    }
    /// A track of a release page as an album lists it: its number in a
    /// gutter, its title, on a compilation its artist in a column beside it
    /// or, in a narrow list, beneath it, the heart and its time.
    fn render_listing(
        &self,
        row: usize,
        t: &Arc<Track>,
        playing: bool,
        available: bool,
        window: &Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        use crate::theme::size;
        let m = *materials(cx);
        let lead_in = t.disc.as_ref().is_some_and(|disc| disc.number == 0);
        let number: AnyElement = if playing {
            self.glyph(cx).into_any_element()
        } else if !available {
            Icon::new(IconName::TriangleAlert)
                .size(px(size::ICON_SMALL))
                .text_color(m.warning)
                .into_any_element()
        } else {
            div()
                .text_size(px(size::text_small()))
                .text_color(m.text_faint)
                .font_features(crate::theme::number_features())
                .child(
                    t.display_number()
                        .map(|n| n.to_string())
                        .unwrap_or_default(),
                )
                .into_any_element()
        };
        let artist = self
            .compilation
            .then(|| t.artist.trim())
            .filter(|s| !s.is_empty())
            .map(|name| {
                let label = div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(size::text_small()))
                    .line_height(px(17.))
                    .text_color(m.text_muted)
                    .child(name.to_owned());
                let Some(id) = self.rows.row(row).and_then(|r| r.performer) else {
                    return label.into_any_element();
                };
                let browser = self.browser.clone();
                let target = crate::browser::Location::Artist {
                    id,
                    name: name.to_owned(),
                };
                let open = move |w: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = browser.update(cx, |b, cx| b.show(target.clone(), w, cx));
                };
                let keys = open.clone();
                label
                    .id(("release-track-artist", self.cell_id(row)))
                    .role(Role::Link)
                    .key_context("TrackArtist")
                    .aria_label(format!("Open artist {name}"))
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(|s| s.underline().text_color(m.accent))
                    .focus_visible(|s| s.underline())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, w, cx| open(w, cx))
                    .on_action(move |_: &OpenTrackArtist, w, cx| keys(w, cx))
                    .into_any_element()
            });
        let title = div()
            .id(("track-title", self.cell_id(row)))
            .min_w_0()
            .truncate()
            .text_size(px(size::text()))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(m.text)
            .when(lead_in, |d| {
                d.italic()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(m.text_muted)
            })
            .when(playing, |d| d.text_color(m.accent))
            .child(t.title.clone());
        // A wide list gives the artists a column: three parts title to two
        // parts artist, so both start on the same edge in every row.
        let names = if self.compilation && self.listing_wide {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(size::INSET))
                .when(!available, |d| d.opacity(0.45))
                .child(
                    div()
                        .flex_grow(3.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .child(title),
                )
                .child(
                    div()
                        .flex_grow(2.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .children(artist),
                )
                .into_any_element()
        } else {
            gpui_kit::component::v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .when(!available, |d| d.opacity(0.45))
                .child(title)
                .children(artist)
                .into_any_element()
        };
        let like = self.render_like(row, self.mark(row, cx), window, cx);
        let time = div()
            .w(px(LISTING_TIME))
            .flex_shrink_0()
            .flex()
            .justify_end()
            .font_features(crate::theme::number_features())
            .text_size(px(size::text_small()))
            .text_color(m.text_faint)
            .child(t.duration.map(clock).unwrap_or_default());
        // Two-line rows put the time on the title's line and Favorite on the
        // artist's, so a narrow list gives the names the whole width.
        let stacked = self.compilation && !self.listing_wide;
        h_flex()
            .size_full()
            .min_w_0()
            .px(px(CELL_X))
            .items_center()
            .gap(px(size::INSET))
            .child(
                h_flex()
                    .w(px(LISTING_NUMBER))
                    .flex_shrink_0()
                    .justify_end()
                    .child(number),
            )
            .child(names)
            .map(|row| {
                if stacked {
                    row.child(
                        gpui_kit::component::v_flex()
                            .w(px(LISTING_TIME))
                            .flex_shrink_0()
                            .items_end()
                            .gap(px(2.))
                            .child(time.h(px(20.)).items_center())
                            .child(
                                div()
                                    .h(px(18.))
                                    .w(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(like),
                            ),
                    )
                } else {
                    row.child(div().size(px(28.)).flex_shrink_0().child(like))
                        .child(time)
                }
            })
            .into_any_element()
    }
    /// A stable element id for the cells of row `ix`.
    fn cell_id(&self, ix: usize) -> u64 {
        stable_element_key(self.rows.key(ix))
    }
    pub(crate) fn cover_revision(&self, cx: &App) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        (self.media_revision, self.catalog.read(cx).artwork_revision).hash(&mut hash);
        hash.finish()
    }

    /// Flat rows use the regular placeholder. In a section, only a track
    /// image that adds to the header's artwork needs a tile of its own.
    fn render_cover(
        &self,
        row: usize,
        t: &Track,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Div> {
        use crate::artwork::{
            CoverThumbnail, ThumbnailSource,
            cover::{CoverQuery, Subject, View},
        };
        let listing = self.cover_revision(cx);
        let row_data = self.rows.row(row);
        let embedded_revision = row_data.map_or(listing, |row| row.cover_revision(listing));
        let query = match &self.rows.data {
            Contents::Library(_) => row_data.and_then(|row| row.album).map(|member| CoverQuery {
                subject: Subject::CatalogAlbum(member),
                view: View::Disc,
                revision: listing,
            }),
            Contents::Folder { .. } if t.has_disc_context() => self
                .cover_programs
                .get(&DiscId::of(t))
                .and_then(|disc| disc.cover_query(View::Disc, listing)),
            Contents::Folder { .. } => None,
        };
        let cover = if let Some(query) = query {
            query.image(
                Some((&t.source, embedded_revision)),
                self.settled_cover,
                window,
                cx,
            )
        } else {
            let source = ThumbnailSource::embedded(t.source.clone(), embedded_revision, Vec::new());
            CoverThumbnail::get(&source, self.settled_cover, window, cx)
                .flatten()
                .map(|image| (source, image))
        };
        if let Some(disc) = self.rows.sections.parent(row) {
            let (file, image) = cover?;
            if disc
                .section_cover(
                    crate::collection::heading_art(self.row_height),
                    listing,
                    window,
                    cx,
                )
                .is_some_and(|(shared, _)| shared.same_occurrence(&file))
            {
                return None;
            }
            return Some(cover_tile(self.cover, Some(image), cx));
        }
        Some(cover_tile(self.cover, cover.map(|(_, image)| image), cx))
    }
    fn render_like(
        &self,
        row: usize,
        mark: Mark,
        window: &Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let m = *materials(cx);
        let catalog = self.catalog.clone();
        let target = self.single_target(row);
        let liked = mark.liked;
        let show_at_rest = if self.is_listing() {
            window.last_input_was_keyboard()
                && self.focus.as_ref().is_some_and(|f| f.is_focused(window))
                && self.rows.key(row).as_ref().is_some_and(|k| {
                    self.selection.cursor.as_ref().or(self.primary.as_ref()) == Some(k)
                })
        } else {
            liked
        };
        let toggle = move |cx: &mut App| {
            catalog.update(cx, |c, cx| c.toggle_like(target.clone(), cx));
        };
        let toggle_from_key = toggle.clone();
        let label = if liked {
            "Remove from Favorites"
        } else {
            "Add to Favorites"
        };
        div()
            .id(("like", self.cell_id(row)))
            .key_context("TrackLike")
            .role(Role::Button)
            .focusable()
            .tab_stop(true)
            .aria_toggled(if liked {
                gpui_kit::accesskit::Toggled::True
            } else {
                gpui_kit::accesskit::Toggled::False
            })
            .aria_label(label)
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(label).build(w, cx))
            .flex_shrink_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(!show_at_rest, |d| {
                d.opacity(0.).group_hover("track-row", |s| s.opacity(1.))
            })
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.opacity(1.).border_color(m.focus_line()))
            .hover(|d| d.bg(m.hover))
            .child(
                if liked {
                    Icon::default().path(crate::assets::HEART_FILL)
                } else {
                    Icon::new(IconName::Heart)
                }
                .size(px(14.))
                .text_color(if liked { m.accent } else { m.text_faint }),
            )
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_action(move |_: &ActivateTrackLike, _, cx| {
                cx.stop_propagation();
                toggle_from_key(cx);
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                toggle(cx);
            })
            .into_any_element()
    }
    fn render_rating(
        &self,
        row: usize,
        mark: Mark,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let m = *materials(cx);
        let catalog = self.catalog.clone();
        let target = self.single_target(row);
        div()
            .id(("rating-cell", self.cell_id(row)))
            .text_color(m.text_faint)
            .when(mark.rating == 0, |d| {
                d.opacity(0.).group_hover("track-row", |s| s.opacity(1.))
            })
            // A click on a star rates this row only: it never selects,
            // plays or clears the selection.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                Rating::new(("rating", self.cell_id(row)))
                    .value(usize::from(mark.rating))
                    .xsmall()
                    .color(m.warning)
                    .on_click(move |stars, _, cx| {
                        let target = target.clone();
                        let stars = (*stars).min(5) as u8;
                        catalog.update(cx, |c, cx| c.rate(target, stars, cx));
                    }),
            )
            .into_any_element()
    }
}

/// Element ids must not change between frames, so the hasher is fixed.
const FIXED: std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher> =
    std::hash::BuildHasherDefault::new();

pub(crate) fn stable_element_key(key: impl std::hash::Hash) -> u64 {
    use std::hash::BuildHasher;
    FIXED.hash_one(key)
}

pub(crate) fn sort_heading(
    col_ix: usize,
    label: &'static str,
    right_aligned: bool,
    sorted: Option<ColumnSort>,
    cx: &App,
) -> Stateful<Div> {
    let m = *materials(cx);
    h_flex()
        .id(("sort", col_ix))
        .size_full()
        .gap_1()
        .when(right_aligned, |d| d.justify_end())
        .text_size(px(crate::theme::size::label()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if sorted.is_some() {
            m.text_muted
        } else {
            m.text_faint
        })
        .whitespace_nowrap()
        .child(label)
        .when_some(sorted, |d, dir| {
            d.child(
                Icon::new(if dir == ColumnSort::Ascending {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .size(px(12.)),
            )
        })
}

impl TableColumns for MusicTable {
    fn layout(&self) -> &Layout {
        self.layout()
    }
    fn layout_mut(&mut self) -> &mut Layout {
        self.layout_mut()
    }
    fn interaction(&self) -> &ColumnInteraction {
        &self.columns
    }
    fn interaction_mut(&mut self) -> &mut ColumnInteraction {
        &mut self.columns
    }
    fn default_layout(&self) -> Layout {
        Layout::new(self.context)
    }
    fn browser(&self) -> Option<WeakEntity<crate::browser::Browser>> {
        Some(self.browser.clone())
    }
    fn column_available(&self, field: Field) -> bool {
        self.context != ContextKind::Favorites || field != Field::Favorite
    }
    fn sort(&self) -> Option<(Field, ColumnSort)> {
        self.sort
    }
    fn clear_sort_if_hidden(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        table.delegate_mut().clear_hidden_sort(cx);
    }
    fn sort_rows(t: &mut TableState<Self>, field: Field, cx: &mut Context<TableState<Self>>) {
        let selected = t.selected_row().and_then(|i| t.delegate().rows.key(i));
        let viewport = top_anchor(t);
        t.delegate_mut().cycle_sort(field, cx);
        let ix = selected.and_then(|k| t.delegate().position(&k));
        reselect(t, ix, cx);
        restore_anchor(t, &viewport);
    }
}

impl TableDelegate for MusicTable {
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn columns_count(&self, _: &App) -> usize {
        self.layout().columns.len()
    }
    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        self.resize_header(cx)
    }
    fn column(&self, ix: usize, _: &App) -> Column {
        self.table_column(ix)
    }
    fn move_column(
        &mut self,
        ix: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.move_table_column(ix, to, window, cx);
    }
    fn visible_rows_changed(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if self.visible != range {
            self.visible = range;
            self.request_rows(self.visible.clone(), false, cx);
            self.sync_thumbnails(cx);
            let browser = self.browser.clone();
            cx.defer_in(window, move |_, _, cx| {
                let _ = browser.update(cx, |_, cx| {
                    cx.emit(crate::browser::ViewChanged);
                });
            });
        }
    }
    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_heading(ix, cx)
    }
    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        if let Some(section) = self.header(row) {
            if col != 0 {
                return None;
            }
            // The release rows name the release; a divider names its disc.
            let d = &section.disc;
            let name = match section.kind {
                Heading::Album(t) => {
                    let extent = Disc::extent(t.discs, t.count, t.duration, t.complete);
                    match d.album_artist() {
                        Some(artist) => format!("{}, {artist}, {extent}", d.release_title()),
                        None => format!("{}, {extent}", d.release_title()),
                    }
                }
                Heading::Divider {
                    count, duration, ..
                } => format!(
                    "{}, {}",
                    d.disc_label(),
                    Disc::extent(1, count, duration.unwrap_or_default(), duration.is_some())
                ),
            };
            return Some(match self.heading_playback(section, cx) {
                Some(playback) => format!("{name} · {}", playback.label()).into(),
                None => name.into(),
            });
        }
        let t = self.rows.track(row)?;
        if self.context == ContextKind::Release {
            let mut parts = Vec::new();
            if let Some(number) = t.display_number() {
                parts.push(number.to_string());
            }
            parts.push(t.title.clone());
            if self.compilation && !t.artist.trim().is_empty() {
                parts.push(t.artist.clone());
            }
            if let Some(duration) = t.duration {
                parts.push(clock(duration));
            }
            let label = parts.join(", ");
            return Some(match self.playback(row, t, cx) {
                Some(playback) => format!("{label} · {}", playback.label()).into(),
                None => label.into(),
            });
        }
        let field = self.layout().columns[col].field;
        if (field == Field::Number || (field == Field::Title && !self.layout().has(Field::Number)))
            && let Some(playback) = self.playback(row, t, cx)
        {
            return Some(if field == Field::Number {
                format!(
                    "{} · {}",
                    playback.label(),
                    field.value(t, self.mark(row, cx))
                )
                .into()
            } else {
                format!("{} · {}", t.title, playback.label()).into()
            });
        }
        if field == Field::Analysis {
            return Some(self.analysis_label(row, cx).into());
        }
        if field == Field::Waveform {
            let available = self.rows.row(row).is_none_or(|r| r.available)
                && !self.unreadable.contains(&t.source);
            return Some(
                self.thumbnails
                    .label(t, self.catalog_row(row), available, cx)
                    .into(),
            );
        }
        (!matches!(field, Field::Cover | Field::Favorite)).then(|| {
            field
                .display(t, self.mark(row, cx), self.catalog.read(cx))
                .into()
        })
    }
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_tail()
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let f = self.layout().columns[col].field;
        let m = *materials(cx);
        let cell = h_flex()
            .size_full()
            .min_w_0()
            .when(f.right_aligned(), |d| d.justify_end());
        let Some(t) = self.rows.track(row).cloned() else {
            if f == Field::Title
                && let Some(trace) = crate::diagnostics::get()
                && matches!(self.rows.key(row), Some(RowKey::Key(_)))
            {
                trace
                    .missing_title_cells
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return cell.into_any_element();
        };
        let unreadable = matches!(self.rows.data, Contents::Folder { .. })
            && !self.unreadable.is_empty()
            && self.unreadable.contains(&t.source);
        let available = self.rows.row(row).is_none_or(|r| r.available) && !unreadable;
        let playing = self.playback(row, &t, cx).is_some();
        if self.context == ContextKind::Release {
            return self.render_listing(row, &t, playing, available, window, cx);
        }
        let mark = self.mark(row, cx);
        let cell = cell.when(!available, |d| d.opacity(0.45));
        match f {
            Field::Number if playing => cell.child(self.glyph(cx)).into_any_element(),
            Field::Number if !available => cell
                .child(
                    div()
                        .id(("unavailable", self.cell_id(row)))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(13.))
                                .text_color(m.warning),
                        )
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(if unreadable {
                                "This file could not be read as audio"
                            } else {
                                "This track is unavailable"
                            })
                            .build(w, cx)
                        }),
                )
                .into_any_element(),
            Field::Analysis => self.analysis_cell(row, &t, window, cx),
            Field::Waveform => {
                self.thumbnails
                    .cell(&t, self.catalog_row(row), available, playing, cx)
            }
            Field::Rating => cell
                .child(self.render_rating(row, mark, cx))
                .into_any_element(),
            Field::Cover => cell
                .justify_center()
                .children(self.render_cover(row, &t, window, cx))
                .into_any_element(),
            Field::Favorite => cell
                .justify_center()
                .child(self.render_like(row, mark, window, cx))
                .into_any_element(),
            Field::Title => {
                let inline = playing && !self.layout().has(Field::Number);
                cell.text_color(if playing { m.accent } else { m.text })
                    .when(inline, |cell| {
                        cell.gap(px(TITLE_CUE_GAP))
                            .child(self.player.read(cx).playback_icon())
                    })
                    .child(
                        div()
                            .id(("track-title", self.cell_id(row)))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(t.title.clone())
                            .tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(t.title.clone())
                                    .build(w, cx)
                            }),
                    )
                    .into_any_element()
            }
            // A track credited like its release says nothing the heading
            // above it has not; compilations keep every performer.
            Field::Artist
                if self.rows.sections.parent(row).is_some_and(|disc| {
                    disc.album_artist()
                        .is_some_and(|credit| credit.eq_ignore_ascii_case(t.artist.trim()))
                }) =>
            {
                cell.into_any_element()
            }
            _ => cell
                .text_color(match f {
                    Field::Number | Field::Format => m.text_faint,
                    _ => m.text_muted,
                })
                .when(f.right_aligned(), |d| {
                    d.font_features(crate::theme::number_features())
                })
                .when(f == Field::Format, |d| {
                    d.text_size(px(crate::theme::size::text_small()))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(f.display(&t, mark, self.catalog.read(cx))),
                )
                .into_any_element(),
        }
    }
    fn render_tr(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let m = *materials(cx);
        let focused = self
            .focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window));
        let key = self.rows.key(row);
        let primary = self
            .primary
            .as_ref()
            .zip(key.as_ref())
            .is_some_and(|(a, b)| a == b);
        if let Some((section, slot)) = self.rows.sections.heading(row) {
            let disc = section.disc.clone();
            let first = section.header;
            let span = section.span;
            let height = if self.is_listing() {
                LISTING_DIVIDER
            } else {
                self.row_height
            };
            let album_heading = matches!(section.kind, Heading::Album(_));
            let art = album_heading.then(|| {
                let edge = crate::collection::heading_art(height);
                disc.section_cover(edge, self.cover_revision(cx), window, cx)
                    .map(|(_, image)| image)
            });
            let playback = self.heading_playback(section, cx);
            let ancestor = AncestorPlayback::new(
                playback,
                playback.is_some()
                    && !self.has_visible_playback_below(section.playback_owner(), cx),
            );
            let hovered = self.hovered_heading == Some(first);
            // Kit paints hover and selection on individual physical rows.
            // Composite on the canvas so the whole logical heading owns its tint.
            let background = if primary {
                m.canvas.blend(if focused {
                    m.selected
                } else {
                    m.selected.opacity(0.48)
                })
            } else if hovered {
                m.canvas.blend(m.hover)
            } else {
                m.canvas
            };
            let title_x = if self.context == ContextKind::Release {
                LISTING_TITLE_X
            } else {
                let layout = self.layout();
                let widths = layout.widths(self.columns.viewport);
                layout
                    .fields()
                    .position(|field| field == Field::Title)
                    .map_or(0., |title| widths[..title].iter().sum::<f32>() + CELL_X)
            };
            let block = disc
                .heading(section, height, title_x, art.flatten(), ancestor, cx)
                .h(px(height * span as f32))
                .when(album_heading && first > 0, |d| {
                    d.border_t_1().border_color(m.line)
                });
            // Every row of the heading draws the whole heading and shows the
            // slice that falls within it, so the rows read as one block.
            return div()
                .id(("cd-section", row))
                .relative()
                .overflow_hidden()
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(-(slot as f32) * height))
                        .h(px(height * span as f32))
                        .bg(background)
                        .child(block),
                )
                .on_hover(cx.listener(move |t, hovered: &bool, _, cx| {
                    let d = t.delegate_mut();
                    if *hovered {
                        d.hovered_heading = Some(first);
                    } else if d.hovered_heading == Some(first) {
                        d.hovered_heading = None;
                    }
                    cx.notify();
                }))
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(
                        if album_heading && disc.release.is_some() {
                            disc.release_title().to_owned()
                        } else {
                            format!("{}  ·  {}", disc.title, disc.folder.display())
                        },
                    )
                    .build(w, cx)
                });
        }
        let marked = key.is_some_and(|key| self.selection.marked.contains(&key));
        if row >= self.rows.len() {
            return div().id(("empty-track-row", row));
        }
        let dragged = if marked {
            self.selection
                .ordered
                .get_or_init(|| Arc::new(self.targets(None, None)))
                .clone()
        } else {
            Arc::new(self.single_target(row))
        };
        let label: SharedString = match (dragged.len(), self.rows.track(row)) {
            (1, Some(t)) => t.title.clone().into(),
            (n, _) => format!("{n} tracks").into(),
        };
        let reorder = self.reorderable().zip(self.rows.row(row).map(|r| r.key));
        div()
            .id(("track-row", row))
            .group("track-row")
            .when(marked, |d| d.bg(if focused { m.selected } else { m.canvas.blend(m.selected.opacity(0.48)) }))
            .when(primary && !focused, |d| d.child(div().absolute().size_full().bg(m.canvas.opacity(0.55))))
            .on_drag(
                DraggedTracks::new(dragged, label),
                |d, _, _, cx| d.start(cx),
            )
            .when_some(reorder, |d, (playlist,before)| {
                d.drag_over::<DraggedTracks>(move |s, d, _, _| {
                    if matches!(d.targets.as_ref(), Targets::Keys(Scope::Playlist(p), _) if p == &playlist)
                    {
                        s.border_t_2().border_color(m.accent)
                    } else {
                        s
                    }
                })
                .on_drop(cx.listener(move |t, d: &DraggedTracks, _, cx| {
                    if let Targets::Keys(Scope::Playlist(p), entries) = d.targets.as_ref()
                        && *p == playlist
                    {
                        let entries = entries.clone();
                        t.delegate()
                            .catalog
                            .clone()
                            .update(cx, |c, cx| c.move_entries(playlist, entries, Some(before), cx));
                    } else {
                        d.copy_to(playlist, &t.delegate().catalog, cx);
                    }
                }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, event: &MouseDownEvent, window, cx| {
                    table.focus_handle(cx).focus(window,cx);
                    let additive = event.modifiers.secondary(cx);
                    if additive || event.modifiers.shift {
                        let primary = table.selected_row();
                        let delegate = table.delegate_mut();
                        delegate.selection.modify(
                            &delegate.rows,
                            primary,
                            row,
                            event.modifiers.shift,
                            additive,
                        );
                        delegate.set_primary(None);
                        table.clear_selection(cx);
                    }
                    cx.notify();
                }),
            )
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let m = materials(cx);
        let browser = self.browser.clone();
        // The icon names what is empty: a filter that matched nothing, or
        // the kind of place being shown.
        let icon = match &self.rows.data {
            _ if self.empty.as_ref() == NO_MATCHES => Icon::new(IconName::ListFilter),
            Contents::Library(p) if p.scope == Scope::Liked => {
                Icon::default().path(crate::assets::HEART_FILL)
            }
            Contents::Library(_) => Icon::new(IconName::Music2),
            _ => Icon::new(IconName::FolderOpen),
        };
        // Rows still on their way show the work, not an empty place.
        let pending = self.is_loading()
            || self
                .browser
                .upgrade()
                .is_some_and(|b| b.read(cx).indexing(cx));
        gpui_kit::component::v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(24.))
            .when(pending, |d| {
                d.child(
                    crate::activity::Activity::running("table-loading", "Loading tracks").large(),
                )
            })
            .when(!self.empty.is_empty() && !pending, |d| {
                d.child(icon.size(px(24.)).text_color(m.text_faint)).child(
                    div()
                        .id("empty-table-message")
                        .w_full()
                        .max_w(px(320.))
                        .text_center()
                        .text_size(px(crate::theme::size::text()))
                        .text_color(m.text_muted)
                        .role(Role::Label)
                        .aria_value(self.empty.clone())
                        .child(self.empty.clone()),
                )
            })
            .when(self.offer_subfolders, |d| {
                d.child(
                    Button::new("include-subfolders")
                        .outline()
                        .small()
                        .label("Include Subfolders")
                        .on_click(move |_, w, cx| {
                            let _ = browser.update(cx, |b, cx| b.set_subfolders(true, w, cx));
                        }),
                )
            })
            .when(self.offer_library && !pending, |d| {
                d.child(
                    Button::new("add-music-folder")
                        .outline()
                        .small()
                        .label("Add Music Folder…")
                        .on_click(|_, w, cx| {
                            w.dispatch_action(Box::new(crate::shell::AddMusicFolder), cx)
                        }),
                )
            })
    }
    fn context_menu(
        &mut self,
        ix: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        if let Some(section) = self.header(ix) {
            if let Some(member) = section.release() {
                return release_items(
                    menu,
                    member.key.clone(),
                    member.title.clone(),
                    section.disc.root,
                    self.browser.clone(),
                    window,
                    cx,
                );
            }
            return disc_menu(menu, &section.disc, self.browser.clone(), window, cx);
        }
        let Some(track) = self.rows.track(ix).cloned() else {
            return menu;
        };
        let targets = self.targets(Some(ix), None);
        let prepare = self.analysis_selection(ix, &track.title);
        let preview_interests = self.preview_interests(ix, &track, cx);
        let preview_track = track.clone();
        let count = targets.len();
        let (player, catalog) = (self.player.clone(), self.catalog.clone());
        let send = {
            let (player, catalog) = (player.clone(), catalog.clone());
            move |targets: Targets,
                  command: fn(crate::queue::Selection) -> Command,
                  cx: &mut App| {
                queue_targets(&catalog, &player, targets, command, cx)
            }
        };
        let plural = |one: &str, many: String| if count > 1 { many } else { one.into() };
        let liked = if matches!(&targets, Targets::Keys(Scope::Liked, _)) {
            true
        } else if count == 1 {
            self.mark(ix, cx).liked
        } else {
            catalog.read(cx).all_liked(&targets)
        };
        let rating = (count == 1).then(|| self.mark(ix, cx).rating);
        let in_playlist = match &targets {
            Targets::Keys(Scope::Playlist(p), keys) => Some((*p, keys.clone())),
            _ => None,
        };
        let rate_menu = {
            let (catalog, targets) = (catalog.clone(), targets.clone());
            PopupMenu::build(window, cx, move |mut menu, _, _| {
                let actions: [Box<dyn Action>; 5] = [
                    Box::new(RateOne),
                    Box::new(RateTwo),
                    Box::new(RateThree),
                    Box::new(RateFour),
                    Box::new(RateFive),
                ];
                for (stars, action) in (1..=5u8).zip(actions).rev() {
                    let (catalog, targets) = (catalog.clone(), targets.clone());
                    menu = menu.item(
                        PopupMenuItem::new(if stars == 1 {
                            "1 Star".to_string()
                        } else {
                            format!("{stars} Stars")
                        })
                        .checked(rating == Some(stars))
                        .action(action)
                        .on_click(move |_, _, cx| {
                            catalog.update(cx, |c, cx| c.rate(targets.clone(), stars, cx))
                        }),
                    );
                }
                let (catalog, targets) = (catalog.clone(), targets.clone());
                menu.separator().item(
                    PopupMenuItem::new("Clear Rating")
                        .disabled(rating == Some(0))
                        .action(Box::new(ClearRating))
                        .on_click(move |_, _, cx| {
                            catalog.update(cx, |c, cx| c.rate(targets.clone(), 0, cx))
                        }),
                )
            })
        };
        let playlist_menu = PopupMenu::build(window, cx, |menu, _, cx| {
            crate::panels::library::playlist_destinations(
                menu,
                &catalog,
                targets.clone().into(),
                "New Playlist".into(),
                cx,
            )
        });
        let browser = self.browser.clone();
        let (t1, t2, t3) = (targets.clone(), targets.clone(), targets.clone());
        let (s1, s2) = (send.clone(), send);
        let this = cx.entity().downgrade();
        let clicked = self.rows.key(ix);
        let view = self.view;
        let (track_table, track_key) = (this.clone(), clicked.clone());
        menu.item(PopupMenuItem::new("Play").on_click(move |_, _, cx| {
            let _ = this.update(cx, |t, cx| {
                let d = t.delegate();
                if d.view == view
                    && let Some(i) = clicked.as_ref().and_then(|k| d.rows.position(k))
                {
                    d.play(i, cx);
                }
            });
        }))
        .item(
            PopupMenuItem::new("Play Only This Track").on_click(move |_, _, cx| {
                let _ = track_table.update(cx, |t, cx| {
                    let d = t.delegate();
                    if d.view == view
                        && let Some(i) = track_key.as_ref().and_then(|k| d.rows.position(k))
                    {
                        d.play_track(i, cx);
                    }
                });
            }),
        )
        .item(
            PopupMenuItem::new(plural("Play Next", format!("Play {count} Tracks Next")))
                .on_click(move |_, _, cx| s1(t1.clone(), Command::PlayNext, cx)),
        )
        .item(
            PopupMenuItem::new(plural(
                "Add to Queue",
                format!("Add {count} Tracks to Queue"),
            ))
            .on_click(move |_, _, cx| s2(t2.clone(), Command::Enqueue, cx)),
        )
        .separator()
        .item({
            let catalog = catalog.clone();
            let toggle = count > 1 && in_playlist.is_some();
            PopupMenuItem::new(if toggle {
                "Toggle Favorites"
            } else if liked {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            })
            .action(Box::new(ToggleLike))
            .on_click(move |_, _, cx| {
                catalog.update(cx, |c, cx| {
                    if toggle {
                        c.toggle_like(t3.clone(), cx)
                    } else {
                        c.set_liked(t3.clone(), !liked, cx)
                    }
                })
            })
        })
        .item(PopupMenuItem::submenu("Rate", rate_menu))
        .item(PopupMenuItem::submenu("Add to Playlist", playlist_menu))
        .when_some(in_playlist, |menu, (playlist, entries)| {
            let catalog = catalog.clone();
            menu.item(
                PopupMenuItem::new(plural(
                    "Remove from Playlist",
                    format!("Remove {count} from Playlist"),
                ))
                .action(Box::new(crate::shell::RemoveFromPlaylist))
                .on_click(move |_, _, cx| {
                    catalog.update(cx, |c, cx| c.remove_entries(playlist, entries.clone(), cx))
                }),
            )
        })
        .separator()
        .when(!preview_interests.is_empty(), |menu| {
            menu.item(
                PopupMenuItem::new("Stop Preparing Waveform Preview").on_click(move |_, _, cx| {
                    thumbnails::stop_previews(&preview_track, &preview_interests, cx)
                }),
            )
        })
        .when_some(prepare, |menu, p| p.items(menu, window, cx))
        .item(
            PopupMenuItem::new("Show in Files").on_click(move |_, window, cx| {
                let _ = browser.update(cx, |b, cx| {
                    b.locate(
                        track.clone(),
                        crate::library::DiscContext::Inferred,
                        crate::browser::Destination::Files,
                        window,
                        cx,
                    );
                });
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Contents, Grouping, RowKey, Rows, Sections, Selection, Track, Viewport, key};
    #[test]
    fn release_rows_keep_to_one_line_unless_a_compilation_is_narrow() {
        use super::{LISTING_ARTIST_COLUMN, LISTING_ROW, LISTING_ROW_TWO_LINES, listing_pitch};
        assert_eq!(listing_pitch(false, false), LISTING_ROW);
        assert_eq!(listing_pitch(false, true), LISTING_ROW);
        assert_eq!(listing_pitch(true, false), LISTING_ROW_TWO_LINES);
        assert_eq!(listing_pitch(true, true), LISTING_ROW);
        // Past the number, the heart and the time, the narrowest list with
        // an artist column leaves its title at least the Title column's
        // minimum: three parts of the names, two going to the artist.
        let inset = crate::theme::size::INSET;
        let names = LISTING_ARTIST_COLUMN
            - super::LISTING_TITLE_X
            - 3. * inset
            - 28.
            - super::LISTING_TIME
            - super::CELL_X;
        assert!((names - inset) * 3. / 5. >= 146., "{names}");
    }

    #[test]
    fn section_indices_map_only_tracks_into_actions() {
        use crate::collection::Discs;
        let mut files = Vec::new();
        for (folder, number) in [("CD1", 2), ("CD2", 1), ("CD1", 1)] {
            let mut t = Track::file(std::path::Path::new(folder).join(format!("{number}.wav")));
            t.album = "Same title".into();
            t.number = Some(number);
            files.push(Arc::new(t));
        }
        let discs = Discs::group(&files, std::path::Path::new(""));
        assert_eq!(discs.len(), 2);
        assert_eq!(discs[0].tracks[0], files[2]);
        let sections = Sections::new(
            discs
                .iter()
                .map(|d| (d.clone(), d.count, d.is_complete().then(|| d.duration()))),
            Grouping::Discs,
        );
        // Each CD divider occupies one selectable row.
        assert_eq!(
            (0..5).map(|i| sections.data_index(i)).collect::<Vec<_>>(),
            [None, Some(0), Some(1), None, Some(2)]
        );
        assert_eq!(
            (0..3)
                .map(|i| sections.display_index(i))
                .collect::<Vec<_>>(),
            [1, 2, 4]
        );
        let rows = Rows {
            sections,
            data: Contents::Folder {
                original: Arc::default(),
                sorted: discs
                    .iter()
                    .flat_map(|d| d.tracks.iter().cloned())
                    .collect(),
            },
        };
        assert_eq!(rows.adjacent_track(None, 1), Some(1));
        assert_eq!(rows.adjacent_track(Some(1), -1), Some(1));
        assert_eq!(rows.adjacent_track(Some(2), 1), Some(4));
        assert_eq!(rows.adjacent_track(Some(4), -1), Some(2));
        for (row, disc) in [(1, &discs[0]), (2, &discs[0]), (4, &discs[1])] {
            assert_eq!(rows.sections.parent(row).unwrap().id, disc.id);
        }
        for (row, disc) in [(0, &discs[0]), (3, &discs[1])] {
            assert!(rows.sections.parent(row).is_none());
            assert_eq!(rows.key(row), Some(RowKey::Disc(disc.id.clone())));
            assert_eq!(rows.position(&RowKey::Disc(disc.id.clone())), Some(row));
            assert!(rows.track(row).is_none());
        }
    }
    #[test]
    fn a_grouped_release_spans_its_identity_and_divides_its_discs() {
        use crate::collection::Discs;
        let mut files = Vec::new();
        let discs = [
            (r"Live\CD1", "Live (CD1)", 2),
            (r"Live\CD2", "Live (CD2)", 1),
            ("Single", "Single", 1),
        ];
        for (folder, album, count) in discs {
            for number in 1..=count {
                let path = std::path::Path::new(r"M:\").join(folder);
                let mut t = Track::file(path.join(format!("{number}.wav")));
                t.album = album.into();
                t.number = Some(number);
                files.push(Arc::new(t));
            }
        }
        let discs = Discs::group(&files, std::path::Path::new(r"M:\"));
        assert!(discs[0].release.is_some() && discs[2].release.is_none());
        let sections = Sections::new(
            discs
                .iter()
                .map(|d| (d.clone(), d.count, d.is_complete().then(|| d.duration()))),
            Grouping::Releases,
        );
        // Release identity (2 rows) and CD 1, two tracks, CD 2, a track, then
        // the single's identity (2 rows) and its track.
        let data: Vec<_> = (0..10).map(|row| sections.data_index(row)).collect();
        assert_eq!(
            data,
            [
                None,
                None,
                None,
                Some(0),
                Some(1),
                None,
                Some(2),
                None,
                None,
                Some(3)
            ]
        );
        assert_eq!(
            (0..4)
                .map(|i| sections.display_index(i))
                .collect::<Vec<_>>(),
            [3, 4, 6, 9]
        );
        let (first, _) = sections.heading(0).unwrap();
        let super::Heading::Album(totals) = first.kind else {
            panic!("expected a release heading")
        };
        assert_eq!((first.span, totals.discs, totals.count), (2, 2, 3));
        for row in [2, 5] {
            let (divider, slot) = sections.heading(row).unwrap();
            assert!(matches!(
                divider.kind,
                super::Heading::Divider { grouped: true, .. }
            ));
            assert_eq!((divider.span, slot), (1, 0));
        }
        let (single, slot) = sections.heading(8).unwrap();
        assert!(matches!(single.kind, super::Heading::Album(_)) && slot == 1);
        let rows = Rows {
            sections,
            data: Contents::Folder {
                original: Arc::default(),
                sorted: discs
                    .iter()
                    .flat_map(|d| d.tracks.iter().cloned())
                    .collect(),
            },
        };
        assert_eq!(rows.len(), 10);
        assert_eq!(rows.adjacent_track(None, 1), Some(3));
        assert_eq!(rows.adjacent_track(Some(4), 1), Some(6));
        assert_eq!(rows.adjacent_track(Some(6), 1), Some(9));
        assert_eq!(rows.adjacent_track(Some(9), -1), Some(6));
        assert_eq!(rows.position(&rows.key(7).unwrap()), Some(7));
        assert_eq!(rows.key(8), rows.key(7));
        let release = RowKey::Release(discs[0].release.as_ref().unwrap().key.clone());
        let cd1 = RowKey::Disc(discs[0].id.clone());
        let cd2 = RowKey::Disc(discs[1].id.clone());
        for (row, expected, first) in [
            (0, &release, 0),
            (1, &release, 0),
            (2, &cd1, 2),
            (5, &cd2, 5),
        ] {
            assert_eq!(rows.key(row).as_ref(), Some(expected));
            assert_eq!(rows.position(expected), Some(first));
        }
        // Down steps from the release to CD 1. Up from CD 1 and a pointer
        // hit on the lower half both select the top of the release.
        assert_eq!(
            rows.sections.selection_target(1, Some(&release), true),
            Some(2)
        );
        assert_eq!(rows.sections.selection_target(1, Some(&cd1), true), Some(0));
        assert_eq!(
            rows.sections.selection_target(1, Some(&release), false),
            Some(0)
        );
        assert_eq!(
            rows.sections.selection_target(2, Some(&release), true),
            None
        );
        let mut selection = Selection::default();
        selection.modify(&rows, Some(0), 3, false, true);
        selection.modify(&rows, Some(3), 6, true, false);
        assert_eq!(selection.len(), 3);
        assert!(!selection.marked.contains(&release));
        assert!(!selection.marked.contains(&cd2));
        // Legacy bookmarks serialized the disc identity even for the first
        // member. Restore that disc's own divider with the current row map.
        let saved: RowKey =
            serde_json::from_value(serde_json::json!({"Disc": discs[0].id})).unwrap();
        assert_eq!(rows.position(&saved), Some(2));
        let filtered = Sections::new([(discs[1].clone(), 1, None)], Grouping::Releases);
        assert_eq!(filtered.heading(0).unwrap().0.key(), release);
        assert_eq!(filtered.heading(2).unwrap().0.key(), cd2);
        let super::Heading::Album(total) = filtered.heading(0).unwrap().0.kind else {
            panic!("release heading")
        };
        assert_eq!((total.count, total.complete), (1, false));
        let filtered = Sections::new([(discs[1].clone(), 1, Some(12.5))], Grouping::Releases);
        assert!(matches!(
            filtered.heading(2).unwrap().0.kind,
            super::Heading::Divider {
                count: 1,
                duration: Some(12.5),
                ..
            }
        ));
    }
    #[test]
    fn filtering_preserves_chapter_keys_and_indents_only_visible_children() {
        use crate::collection::{Discs, matches};
        use crate::store::Term;
        use std::{fs, path::Path};
        let dir = tempfile::tempdir().unwrap();
        let sheet = dir.path().join("Set.cue");
        fs::write(
            &sheet,
            "FILE image.wav WAVE\nTRACK 01 AUDIO\nTITLE One\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE Two\nINDEX 01 00:01:00",
        )
        .unwrap();
        let chapters: Vec<_> = crate::cue::read(&sheet)
            .unwrap()
            .into_iter()
            .map(Arc::new)
            .collect();
        let discs = Discs::group(&chapters, dir.path());
        let disc = &discs[0];
        assert!(disc.folder_cover.is_some());
        let standalone = Arc::new(Track::file(Path::new("Unattached.wav").into()));
        let project = |tracks: Vec<Arc<Track>>| {
            // A disc of no release is headed by two rows of identity.
            let sections = Sections::new([(disc.clone(), tracks.len(), None)], Grouping::Releases);
            Rows {
                sections,
                data: Contents::Folder {
                    original: Arc::default(),
                    sorted: tracks.into_iter().chain([standalone.clone()]).collect(),
                },
            }
        };
        let all = project(chapters.clone());
        assert_eq!(all.track_key(&chapters[1], None), Some(key(&chapters[1])));
        let mut shifted = (*chapters[1]).clone();
        shifted.disc.as_mut().unwrap().start += 1;
        assert_eq!(all.track_key(&shifted, None), None);
        assert_eq!(all.key(1), all.key(0));
        assert_eq!(all.sections.parent(3).unwrap().id, disc.id);
        assert!(all.sections.parent(4).is_none());
        let mut selection = Selection::default();
        selection.modify(&all, None, 3, false, true);
        let selected = all.key(3).unwrap();
        let terms = Term::parse("title:two");
        let visible = project(
            chapters
                .into_iter()
                .filter(|t| matches(t, &terms, Default::default))
                .collect(),
        );
        assert_eq!(visible.key(0), all.key(0));
        assert_eq!(visible.position(&selected), Some(2));
        assert!(selection.marked.contains(&visible.key(2).unwrap()));
        assert_eq!(visible.track(2).unwrap().display_number(), Some(2));
        assert_eq!(visible.sections.parent(2).unwrap().id, disc.id);
        assert_eq!(visible.adjacent_track(Some(2), 1), Some(3));
        assert_eq!(visible.adjacent_track(Some(2), -1), Some(2));
        assert_eq!(visible.key(3), Some(key(&standalone)));
        assert!(visible.sections.parent(3).is_none());
        let no_matches = project(vec![]);
        assert_eq!(no_matches.len(), 1);
        assert_eq!(no_matches.key(0), Some(key(&standalone)));
        assert!(no_matches.sections.parent(0).is_none());
    }
    #[test]
    fn indexed_tagged_album_projects_the_same_track_keys_with_or_without_a_header() {
        use crate::store::{Order, Query, Scope, Store, index_root};
        use lofty::{
            config::WriteOptions,
            prelude::*,
            tag::{Tag, TagType},
        };
        let dir = tempfile::tempdir().unwrap();
        for (name, title, number) in [("a.wav", "Second", 2), ("b.wav", "First", 1)] {
            let path = dir.path().join(name);
            crate::audio::tests::fixture(&path, 44100, 441);
            let mut tag = Tag::new(TagType::Id3v2);
            tag.set_album("Scratch Beats".into());
            tag.set_title(title.into());
            tag.set_track(number);
            tag.save_to_path(path, WriteOptions::default()).unwrap();
        }
        let mut store = Store::memory();
        let root = store.add_root(dir.path()).unwrap();
        index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        let project = |search: &str, order| {
            let scope = Scope::Library(Some(root));
            let query = Query {
                scope,
                search: search.into(),
                order,
            };
            let (listing, albums) = store.table_listing(&query, order.is_none(), None).unwrap();
            let sections = Sections::new(
                albums.into_iter().map(|a| {
                    let count = a.count;
                    {
                        let duration = a.complete.then_some(a.duration);
                        (Arc::new(super::Disc::from_album(a)), count, duration)
                    }
                }),
                Grouping::Releases,
            );
            let cache = store
                .rows(scope, &listing.keys)
                .unwrap()
                .into_iter()
                .map(|row| (row.key, row))
                .collect();
            Rows {
                sections,
                data: Contents::Library(Box::new(super::Paged {
                    catalog: None,
                    scope,
                    search: query.search,
                    keys: listing.keys.into(),
                    playlist_tracks: listing.playlist_tracks,
                    requested_child: None,
                    child_row: listing.child_row,
                    cache,
                    loaded: true,
                    refresh_metadata: false,
                    playlist_edit: None,
                    grouped: order.is_none(),
                })),
            }
        };
        let grouped = project("", None);
        assert_eq!(grouped.track(2).unwrap().title, "First");
        assert_eq!(grouped.track(3).unwrap().title, "Second");
        assert_eq!(grouped.sections.parent(3).unwrap().title, "Scratch Beats");
        let filtered = project("title:second", None);
        assert_eq!(filtered.len(), 3);
        assert_eq!(filtered.key(0), grouped.key(0));
        assert_eq!(filtered.key(2), grouped.key(3));
        assert!(filtered.sections.parent(2).unwrap().folder_cover.is_none());
        let sorted = project("", Some((Order::Title, false)));
        assert_eq!(sorted.key(1), grouped.key(3));
        assert!(sorted.sections.parent(1).is_none());
    }
    #[test]
    fn playing_recording_in_an_unhydrated_playlist_uses_its_first_displayed_occurrence() {
        let rows = Rows {
            sections: Sections::default(),
            data: Contents::Library(Box::new(super::Paged {
                scope: crate::store::Scope::Playlist(3),
                search: String::new(),
                keys: [11, 12, 13].into(),
                catalog: None,
                playlist_tracks: vec![12, 41, 41],
                requested_child: None,
                child_row: None,
                cache: Default::default(),
                loaded: true,
                refresh_metadata: false,
                playlist_edit: None,
                grouped: false,
            })),
        };
        let track = Track::file("recording.wav".into());
        assert_eq!(rows.track_key(&track, Some(41)), Some(RowKey::Key(12)));
        assert_eq!(rows.track_key(&track, Some(12)), Some(RowKey::Key(11)));
        assert_eq!(rows.track_key(&track, Some(13)), None);
        let occurrence = crate::queue::PlaylistOccurrence {
            playlist: 3,
            entry: 13,
        };
        assert_eq!(rows.playlist_row_matches(1, occurrence), Some(false));
        assert_eq!(rows.playlist_row_matches(2, occurrence), Some(true));
        let from_another_playlist = crate::queue::PlaylistOccurrence {
            playlist: 4,
            ..occurrence
        };
        assert_eq!(
            rows.playlist_row_matches(2, from_another_playlist),
            Some(false)
        );
    }

    #[test]
    fn additive_selection_survives_reorder_and_shift_uses_logical_anchor() {
        let mut rows: Vec<_> = ["a", "b", "c", "d"]
            .iter()
            .map(|p| Arc::new(Track::file((*p).into())))
            .collect();
        let folder = |rows: &Vec<Arc<Track>>| Rows {
            sections: Sections::default(),
            data: Contents::Folder {
                original: Arc::default(),
                sorted: rows.clone().into(),
            },
        };
        let mut selection = Selection::default();
        selection.modify(&folder(&rows), Some(0), 2, false, true);
        assert_eq!(selection.marked.len(), 2);
        let saved = serde_json::to_vec(&selection).unwrap();
        let mut selection: Selection = serde_json::from_slice(&saved).unwrap();
        rows.reverse();
        selection.modify(&folder(&rows), None, 3, true, false);
        assert_eq!(selection.marked.len(), 3);
        assert!(!selection.marked.contains(&key(&rows[0])));
        selection.modify(&folder(&rows), None, 1, false, true);
        assert_eq!(selection.marked.len(), 2);
    }

    #[test]
    fn viewport_relocates_its_logical_row_and_keeps_the_pixel_remainder() {
        let viewport = Viewport {
            anchor: Some(RowKey::Key(617)),
            heading_slot: 0,
            within_row: 12.5,
            scroll: 100.5,
            horizontal: 30.,
        };
        let viewport: Viewport =
            serde_json::from_value(serde_json::to_value(viewport).unwrap()).unwrap();
        assert_eq!(
            viewport.offset_for(28., |key| {
                assert_eq!(*key, RowKey::Key(617));
                Some(21)
            }),
            600.5
        );
        assert_eq!(viewport.offset_for(28., |_| None), 100.5);
        assert_eq!(viewport.horizontal, 30.);
    }
}
