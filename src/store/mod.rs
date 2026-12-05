//! Dekzer's persistent music library.
//!
//! The database holds three kinds of data with different lifetimes:
//!
//! - **Identities.** Physical files (audio sources and CUE sheets) and the
//!   logical tracks anchored on them. A whole file is one track; a CUE sheet
//!   anchors one track per authored chapter and per recorded lead-in. A track
//!   is identified by its anchor, part and source-frame slice, independently of title or
//!   sort order, and keeps its identity when its file is missing.
//! - **Index metadata.** Titles, albums, durations, search keys and
//!   availability, refreshed by every scan.
//! - **User-owned data.** Likes, ratings and playlists. They reference tracks
//!   with `ON DELETE RESTRICT`, so no scan or cleanup can remove a track the
//!   listener still refers to.
//!
//! Rebuildable analysis (parsed sheets, tags, waveform peaks) stays in
//! [`crate::cache`]. Deleting that cache never touches this database.
use crate::library::Track;
use anyhow::{Context, Result, bail, ensure};
use media_core::{AudioRevision, ContainerRevision, VerifiedSource};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) mod analysis_requests;
pub mod artists;
pub mod artwork;
pub(crate) use artwork::{PictureSource, PictureSources};
pub(crate) mod artwork_edits;
mod artwork_owners;
mod identity;
mod index;
pub mod listening;
pub(crate) mod markers;
pub(crate) mod musical_owners;
mod playlists;
pub mod query;
mod schema;
pub mod search;
#[cfg(test)]
mod tests;
mod worker;

pub use artists::{ArtistId, ArtistRow};
pub use artwork::ReleaseCoverCandidate;
pub use identity::NativeFile;
#[cfg(test)]
pub use index::index_root;
pub use index::{Progress, ScanMode, Summary, scan_root};
pub use query::{AlbumRow, AlbumStructure, Order, Query, Scope, Term};
pub use worker::{Canceled, Handle, Ticket, is_canceled};

pub type TrackId = i64;
pub type RootId = i64;
pub type PlaylistId = i64;
pub type EntryId = i64;
pub type AlbumId = i64;

/// Files are compared the way the file system compares them: lexically
/// normalized and, on Windows, without regard to case.
pub fn path_key(path: &Path) -> String {
    let mut normal = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            c => normal.push(c.as_os_str()),
        }
    }
    let text = normal.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Finds a track met while browsing a folder, by the files it plays from.
/// `chapter` is the CUE track number, or 0 for a whole file or a lead-in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Locator {
    anchor: String,
    source: String,
    chapter: u8,
    start: Option<i64>,
    end: Option<i64>,
}
impl Locator {
    pub fn of(t: &Track) -> Self {
        match &t.disc {
            Some(d) => Self {
                anchor: path_key(&d.sheet),
                source: path_key(&t.source),
                chapter: d.number,
                start: Some(d.start as i64),
                end: d.end.map(|tick| tick as i64),
            },
            None => {
                let key = path_key(&t.source);
                Self {
                    anchor: key.clone(),
                    source: key,
                    chapter: 0,
                    start: None,
                    end: None,
                }
            }
        }
    }
}

/// A catalog ID is authoritative once assigned. A locator can discover an
/// ID only for a track that does not already have one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TrackLookup {
    Id(TrackId),
    Locator(Locator),
}

impl From<&Track> for TrackLookup {
    fn from(track: &Track) -> Self {
        track
            .library_id
            .map_or_else(|| Self::Locator(Locator::of(track)), Self::Id)
    }
}

/// The listener's marks on a track. Rating 0 means unrated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub liked: bool,
    pub rating: u8,
}

/// A row of a library view: a track, or a playlist entry of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The track id, or the playlist entry id in a playlist.
    pub key: i64,
    pub id: TrackId,
    pub performer: Option<ArtistId>,
    pub track: Arc<Track>,
    pub album: Option<AlbumId>,
    /// False when the last scan could not find the track or its source.
    pub available: bool,
    pub root: Option<RootId>,
    pub source_root: Option<RootId>,
    source_id: i64,
    anchor_id: i64,
    part: i64,
    sheet_revision: Option<[u8; 32]>,
    container: Option<[u8; 32]>,
    audio_scheme: Option<String>,
    audio: Option<[u8; 32]>,
}

impl Row {
    pub(crate) fn catalog_preview(&self) -> Option<analysis_core::CatalogPreview> {
        Some(analysis_core::CatalogPreview::new(
            self.audio_scheme.as_deref()?,
            self.audio?,
            self.track.analysis_span(),
        ))
    }

    /// Resolve embedded artwork again when the recorded audio file changes.
    pub(crate) fn cover_revision(&self, listing: u64) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        listing.hash(&mut hash);
        self.container.hash(&mut hash);
        hash.finish()
    }
}

pub(crate) use analysis_requests::bindings::{
    BindingIssue as PreviewBindingIssue, Bindings as PreviewBindings,
};

/// Per-page observations for sources outside the registered scanner.
#[derive(Default)]
pub struct DetachedFiles {
    audio: std::collections::HashMap<PathBuf, Option<(ContainerRevision, AudioRevision)>>,
    sheets: std::collections::HashMap<PathBuf, std::collections::HashSet<Locator>>,
}
impl DetachedFiles {
    const PAGE: usize = 500;

    pub fn available(&mut self, row: &Row) -> bool {
        if row.source_root.is_none() {
            if row.container.is_none() && (row.audio_scheme.is_none() || row.audio.is_none()) {
                return false;
            }
            // Bulk actions can span several SQL pages. Keep only a page of
            // observations, and release the input pin before checking the next row.
            if self.audio.len() >= Self::PAGE && !self.audio.contains_key(&row.track.source) {
                self.audio.clear();
            }
            let observation = self
                .audio
                .entry(row.track.source.clone())
                .or_insert_with(|| {
                    let source = VerifiedSource::open(&row.track.source).ok()?;
                    Some((source.revision(), source.audio_revision()))
                });
            let Some((container, audio)) = observation else {
                return false;
            };
            if row.container.as_ref() != Some(container.as_bytes())
                && (row.audio_scheme.as_deref() != Some(audio.scheme())
                    || row.audio.as_ref() != Some(audio.as_bytes()))
            {
                return false;
            }
        }
        if row.root.is_none()
            && let Some(d) = &row.track.disc
        {
            if self.sheets.len() >= Self::PAGE && !self.sheets.contains_key(&d.sheet) {
                self.sheets.clear();
            }
            return self
                .sheets
                .entry(d.sheet.clone())
                .or_insert_with(|| {
                    crate::cue::read(&d.sheet)
                        .unwrap_or_default()
                        .iter()
                        .map(Locator::of)
                        .collect()
                })
                .contains(&Locator::of(&row.track));
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub id: RootId,
    pub path: PathBuf,
    pub name: String,
    pub tracks: usize,
    /// Total playing time of the present tracks whose length is known.
    pub duration: f64,
    pub scanned: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    pub entries: usize,
    /// Total playing time, when every entry's length is known.
    pub duration: Option<f64>,
}

/// The highest playlist and collection ids the library has issued. Ids are
/// never reused, so a subject above these was created after they were read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubjectBounds {
    pub playlists: i64,
    pub collections: i64,
}

/// The catalog rows and the issued IDs used to identify deleted subjects.
pub struct SubjectListing {
    pub roots: Vec<Root>,
    pub playlists: Vec<Playlist>,
    pub bounds: SubjectBounds,
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn catalog_instance(&self) -> Result<[u8; 16]> {
        schema::catalog_instance(&self.db)
    }

    pub fn location() -> Option<PathBuf> {
        crate::profile::location().map(|p| p.with_file_name("library.sqlite3"))
    }
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        schema::initialize(&mut db)?;
        configure(&db)?;
        Ok(Self { db })
    }
    /// A long-running result scan must not monopolize the catalog mailbox.
    /// Open only after the main writer has initialized the file.
    pub(crate) fn reader(&self, ticket: Ticket, generation: u64) -> Result<Self> {
        let path = self
            .db
            .path()
            .ok_or_else(|| anyhow::anyhow!("Library has no backing file"))?;
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.progress_handler(2048, Some(move || !ticket.is_current(generation)))?;
        Ok(Self { db })
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        configure(&db).unwrap();
        schema::initialize(&mut db).unwrap();
        Self { db }
    }

    pub fn list_subjects(&self) -> Result<SubjectListing> {
        let snapshot = self.db.unchecked_transaction()?;
        let listing = SubjectListing {
            roots: self.roots()?,
            playlists: self.playlists()?,
            bounds: self.subject_bounds()?,
        };
        snapshot.commit()?;
        Ok(listing)
    }

    // Registered collections

    pub fn roots(&self) -> Result<Vec<Root>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT r.id, r.path, r.name, r.scanned_at IS NOT NULL, count(t.id),
                coalesce(sum(t.duration), 0)
             FROM roots r LEFT JOIN tracks t ON t.root_id = r.id AND t.present = 1
             GROUP BY r.id ORDER BY r.name COLLATE NOCASE, r.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Root {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                name: r.get(2)?,
                scanned: r.get(3)?,
                tracks: r.get::<_, i64>(4)? as usize,
                duration: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Sets the library display name without touching the registered path.
    pub fn rename_root(&mut self, id: RootId, name: &str) -> Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "A collection needs a name");
        anyhow::ensure!(
            self.db
                .execute("UPDATE roots SET name=?1 WHERE id=?2", params![name, id])?
                == 1,
            "Collection is unavailable"
        );
        Ok(())
    }

    /// Registers a folder. Collections may not overlap.
    pub fn add_root(&mut self, path: &Path) -> Result<RootId> {
        let text = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("{} has an unsupported name", path.display()))?;
        let key = path_key(path);
        let inside = |outer: &str, inner: &str| {
            inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']))
                || outer.ends_with(['\\', '/']) && inner.starts_with(outer)
        };
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let registrations = {
            let mut stmt = tx.prepare("SELECT path_key, name FROM roots")?;
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (other, name) in registrations {
            if inside(&other, &key) {
                bail!(
                    "{} is already in the library as part of {}",
                    path.display(),
                    name
                );
            }
            if inside(&key, &other) {
                bail!("{} contains the collection {}", path.display(), name);
            }
        }
        tx.execute(
            "INSERT INTO roots(path, path_key, name, added_at) VALUES(?1, ?2, ?3, ?4)",
            params![text, key, crate::library::display_name(path), now()],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
    /// Forgets a collection. Files on disk are untouched. Tracks the listener
    /// liked, rated or added to a playlist stay, detached, and return to the
    /// collection if its folder is added again.
    pub fn remove_root(&mut self, id: RootId) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate)?;
        self.remember_listening_releases(&tx, id)?;
        tx.execute("DELETE FROM release_discs WHERE album_id IN (SELECT id FROM albums WHERE root_id = ?1)", [id])?;
        tx.execute("UPDATE tracks SET root_id = NULL WHERE root_id = ?1", [id])?;
        tx.execute("UPDATE files SET root_id = NULL WHERE root_id = ?1", [id])?;
        tx.execute("UPDATE albums SET root_id = NULL WHERE root_id = ?1", [id])?;
        tx.execute("DELETE FROM roots WHERE id = ?1", [id])?;
        collect_garbage(&tx)?;
        tx.commit()?;
        Ok(())
    }

    // Likes and ratings

    pub fn marks(&self) -> Result<Vec<TrackMark>> {
        if let Some(trace) = crate::diagnostics::get() {
            trace
                .full_mark_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut stmt = self.db.prepare_cached(&format!("{MARK_SQL} WHERE t.id IN (SELECT track_id FROM likes UNION SELECT track_id FROM ratings)"))?;
        Ok(stmt
            .query_map([], read_mark)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Includes cleared marks so the interface can remove just those rows.
    pub fn marks_for(&self, ids: &[TrackId]) -> Result<Vec<TrackMark>> {
        let mut stmt = self
            .db
            .prepare_cached(&format!("{MARK_SQL} WHERE t.id = ?1"))?;
        Ok(ids
            .iter()
            .map(|id| stmt.query_row([id], read_mark))
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn set_liked(&mut self, ids: &[TrackId], liked: bool) -> Result<()> {
        self.change_likes(ids, Some(liked))
    }
    pub fn toggle_liked(&mut self, ids: &[TrackId]) -> Result<()> {
        self.change_likes(ids, None)
    }
    fn change_likes(&mut self, ids: &[TrackId], requested: Option<bool>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let liked = match requested {
            Some(liked) => liked,
            None => {
                let mut stmt =
                    tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM likes WHERE track_id = ?1)")?;
                let mut all = true;
                for id in ids {
                    if !stmt.query_row([id], |r| r.get::<_, bool>(0))? {
                        all = false;
                        break;
                    }
                }
                !all
            }
        };
        {
            let mut like = tx.prepare_cached(
                "INSERT INTO likes(track_id, liked_at) VALUES(?1, ?2) ON CONFLICT DO NOTHING",
            )?;
            let mut unlike = tx.prepare_cached("DELETE FROM likes WHERE track_id = ?1")?;
            let at = now();
            for id in ids {
                if liked {
                    like.execute(params![id, at])?;
                } else {
                    unlike.execute([id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
    /// Sets 1 to 5 stars, or clears the rating with 0.
    pub fn set_rating(&mut self, ids: &[TrackId], stars: u8) -> Result<()> {
        ensure!(stars <= 5, "A rating has at most five stars");
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut rate = tx.prepare_cached(
                "INSERT INTO ratings(track_id, stars, rated_at) VALUES(?1, ?2, ?3)
                 ON CONFLICT(track_id) DO UPDATE SET stars = excluded.stars, rated_at = excluded.rated_at",
            )?;
            let mut clear = tx.prepare_cached("DELETE FROM ratings WHERE track_id = ?1")?;
            let at = now();
            for &id in ids {
                if stars == 0 {
                    clear.execute([id])?;
                } else {
                    rate.execute(params![id, stars, at])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The identities of tracks met while browsing. A track outside every
    /// registered collection gets an identity of its own, so liking it or
    /// adding it to a playlist never requires importing its folder.
    pub fn resolve(&mut self, tracks: &[Arc<Track>]) -> Result<Vec<TrackId>> {
        self.resolve_tracking_files(tracks, |_| {})
    }

    pub(crate) fn resolve_tracking_files(
        &mut self,
        tracks: &[Arc<Track>],
        mut touched: impl FnMut(&str),
    ) -> Result<Vec<TrackId>> {
        let mut checked = std::collections::HashSet::new();
        let mut ids = Vec::with_capacity(tracks.len());
        for t in tracks {
            let locator = Locator::of(t);
            if checked.insert(locator.anchor.clone()) {
                index::adopt(&mut self.db, t, &mut touched, &|| true)?;
            }
            ids.push(self.find(&locator)?.with_context(|| {
                format!(
                    "{} changed or is unavailable. Refresh the folder and try again.",
                    t.title
                )
            })?);
        }
        Ok(ids)
    }
    pub fn find(&self, l: &Locator) -> Result<Option<TrackId>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT t.id FROM tracks t JOIN files a ON a.id = t.anchor JOIN files s ON s.id = t.source
                 WHERE a.path_key = ?1 AND s.path_key = ?2
                   AND t.present AND a.present AND s.present AND t.first_tick IS ?4 AND t.last_tick IS ?5
                   AND max(t.part, 0) = ?3
                 ORDER BY t.part DESC LIMIT 1",
            )?
            .query_row(params![l.anchor, l.source, l.chapter, l.start, l.end], |r| r.get(0))
            .optional()?)
    }
}

pub type TrackMark = (TrackId, Option<Locator>, Mark);
const MARK_SQL: &str =
    "SELECT t.id, a.path, s.path, t.part, l.track_id IS NOT NULL, coalesce(r.stars, 0),
        t.present AND a.present AND s.present, t.first_tick, t.last_tick
    FROM tracks t JOIN files a ON a.id = t.anchor JOIN files s ON s.id = t.source
    LEFT JOIN likes l ON l.track_id = t.id LEFT JOIN ratings r ON r.track_id = t.id";

fn read_mark(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackMark> {
    let part: i64 = r.get(3)?;
    Ok((
        r.get(0)?,
        if r.get(6)? {
            Some(Locator {
                anchor: path_key(Path::new(&r.get::<_, String>(1)?)),
                source: path_key(Path::new(&r.get::<_, String>(2)?)),
                chapter: part.max(0) as u8,
                start: r.get(7)?,
                end: r.get(8)?,
            })
        } else {
            None
        },
        Mark {
            liked: r.get(4)?,
            rating: r.get(5)?,
        },
    ))
}

fn configure(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}

/// Removes detached rows nothing refers to. Tracks with likes, ratings or
/// playlist entries always stay.
fn collect_garbage(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM tracks WHERE root_id IS NULL AND id NOT IN (
             SELECT track_id FROM likes UNION SELECT track_id FROM ratings
             UNION SELECT track_id FROM playlist_entries
             UNION SELECT track_id FROM musical_markers
             UNION SELECT track_id FROM listening_totals
             UNION SELECT track_id FROM listening_release_evidence);
         DELETE FROM files WHERE root_id IS NULL AND id NOT IN (
             SELECT anchor FROM tracks UNION SELECT source FROM tracks);
         DELETE FROM albums WHERE id NOT IN (
             SELECT album_id FROM tracks WHERE album_id IS NOT NULL);",
    )?;
    Ok(())
}
