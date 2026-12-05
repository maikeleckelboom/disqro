use crate::{
    panels::{InstanceId, PanelRecord},
    places::PlacesState,
    queue::Queue,
    table::Layouts,
};
use gpui_kit::component::dock::DockAreaState;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// How the close button behaves. The preference defaults to off,
/// so closing Dekzer quits it unless the listener asks otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    pub close_to_tray: bool,
}

pub use crate::theme::AppearancePrefs;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct SavedQueue {
    pub queue: Queue,
    pub position: f64,
}

/// Workspace preferences and panel placement beyond the dock geometry.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    /// Which sidebars a version 3 layout kept hidden. The layout itself
    /// records whether each sidebar is shown since version 4.
    #[serde(skip_serializing)]
    pub left_hidden: bool,
    #[serde(skip_serializing)]
    pub right_hidden: bool,
    /// The destination for navigation from Library and Files.
    pub active: Option<InstanceId>,
    /// The most recently closed instance of each type, in closing order.
    pub closed: Vec<ClosedPanel>,
    /// The height of the player along the bottom of the window.
    pub player_height: Option<f32>,
}

/// A closed panel: its saved state, and the panels it was grouped with, so
/// reopening it puts it back beside them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClosedPanel {
    pub key: String,
    pub record: PanelRecord,
    #[serde(default)]
    pub beside: Vec<InstanceId>,
    /// Insert before this former neighbor if it is still open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<InstanceId>,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub volume: f32,
    pub output: crate::audio::OutputPolicy,
    pub full_cd: bool,
    /// Whether the player shows a seek slider or the overview waveform.
    pub timeline: crate::player::Timeline,
    /// The dock layout, with every panel instance's own state. A layout with
    /// another version is replaced by the default layout.
    pub layout: Option<DockAreaState>,
    pub workspace: WorkspaceState,
    /// The column layouts a new Music Browser starts with.
    pub table_layouts: Option<Layouts>,
    pub places: Option<PlacesState>,
    pub queue: Option<SavedQueue>,
    pub window: WindowPrefs,
    pub appearance: AppearancePrefs,
    /// The view settings a new Music Browser starts with, and the folders
    /// shown with their subfolders.
    pub collection: crate::collection::ViewPrefs,
    /// Folders open in Files.
    pub expanded: Vec<String>,
    /// Cover choices an earlier build saved here. The identity store beside
    /// the library adopts them; until it confirms that, they are saved here
    /// unchanged, so failing to open the store loses nothing.
    #[serde(skip_serializing_if = "crate::artwork::identity::Choices::is_empty")]
    pub identities: crate::artwork::identity::Choices,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            volume: 0.65,
            output: Default::default(),
            full_cd: false,
            timeline: Default::default(),
            layout: None,
            workspace: WorkspaceState::default(),
            table_layouts: None,
            places: None,
            queue: None,
            window: WindowPrefs::default(),
            appearance: AppearancePrefs::default(),
            collection: Default::default(),
            expanded: Vec::new(),
            identities: Default::default(),
        }
    }
}
impl Profile {
    fn restore_panel_keys(&mut self) {
        use gpui_kit::component::dock::{DockState, PanelState};

        fn rename(key: &mut String) {
            if key == "dekzer.locations" {
                *key = crate::panels::files::TYPE.key.to_owned();
            }
        }
        fn visit(panel: &mut PanelState) {
            rename(&mut panel.panel_name);
            for child in &mut panel.children {
                visit(child);
            }
        }

        for closed in &mut self.workspace.closed {
            rename(&mut closed.key);
        }
        if let Some(layout) = &mut self.layout {
            visit(&mut layout.center);
            for dock in [
                &mut layout.left_dock,
                &mut layout.right_dock,
                &mut layout.bottom_dock,
            ]
            .into_iter()
            .flatten()
            {
                let mut panel = dock.panel().clone();
                visit(&mut panel);
                *dock = DockState::new(panel, dock.placement(), dock.size(), dock.open());
            }
        }
    }
}

pub fn location() -> Option<PathBuf> {
    std::env::var_os("DEKZER_PROFILE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            // Tests can opt into a fixture profile. They must never use the
            // installed application's state or rebuildable cache by default.
            if cfg!(test) {
                return None;
            }
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Dekzer"))
        })
        .map(|p| p.join("workspace-v1.json"))
}
/// Preserve an unreadable snapshot before starting a fresh workspace.
pub fn restore(p: &Path) -> anyhow::Result<(Profile, Option<String>)> {
    match fs::read(p) {
        Ok(bytes) => match (|| -> anyhow::Result<Profile> {
            let mut profile: Profile = serde_json::from_slice(&bytes)?;
            profile.restore_panel_keys();
            if let Some(saved) = &profile.queue {
                saved.queue.validate()?;
            }
            Ok(profile)
        })() {
            Ok(profile) => Ok((profile, None)),
            Err(error) => {
                let mut backup = tempfile::Builder::new()
                    .prefix("workspace-recovered-")
                    .suffix(".json")
                    .tempfile_in(p.parent().unwrap_or(Path::new(".")))?;
                backup.write_all(&bytes)?;
                backup.as_file().sync_all()?;
                let (_, path) = backup.keep()?;
                Ok((
                    Profile::default(),
                    Some(format!(
                        "Opened a fresh workspace. The previous profile was preserved at {} ({error}).",
                        path.display()
                    )),
                ))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Profile::default(), None)),
        Err(e) => Err(e.into()),
    }
}
fn save(p: &Path, s: &Profile) -> anyhow::Result<()> {
    let parent = p.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&serde_json::to_vec_pretty(s)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(p)?;
    Ok(())
}

/// Snapshot revisions are issued on the UI thread, before disk work is scheduled.
pub struct ProfileFile {
    path: PathBuf,
    committed: std::sync::Mutex<u64>,
    _lock: Option<fs::File>,
}
impl ProfileFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            _lock: None,
            committed: Default::default(),
        }
    }
    /// Only one process may replace the primary workspace. A second window
    /// or failed restore gets a named recovery profile of its own.
    pub fn open(path: PathBuf) -> (Self, Profile, Option<String>) {
        let open = || -> anyhow::Result<_> {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            let lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path.with_extension("lock"))?;
            lock.try_lock()?;
            let (profile, notice) = restore(&path)?;
            Ok((lock, profile, notice))
        };
        match open() {
            Ok((lock, profile, notice)) => {
                let mut file = Self::new(path);
                file._lock = Some(lock);
                (file, profile, notice)
            }
            Err(error) => {
                let other = path
                    .with_file_name(format!("workspace-session-{:016x}.json", fastrand::u64(..)));
                let notice = format!(
                    "Could not open the primary workspace ({error}). This session saves to {}.",
                    other.display()
                );
                (Self::new(other), Profile::default(), Some(notice))
            }
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn commit(&self, revision: u64, snapshot: &Profile) -> anyhow::Result<()> {
        let mut committed = self.committed.lock().unwrap();
        if revision > *committed {
            save(&self.path, snapshot)?;
            *committed = revision;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restores_files_panel_keys_without_changing_user_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace-v1.json");
        let leaf = serde_json::json!({"panel_name":"dekzer.locations", "children":[],
            "info":{"panel":{"id":17, "name":"dekzer.locations"}}});
        let dock = serde_json::json!({"panel":leaf, "placement":"left", "size":212, "open":false});
        let saved = serde_json::json!({"layout":{"center":{"panel_name":"TabPanel",
            "children":[leaf],"info":{"tabs":{"active_index":0}}},"left_dock":dock},
            "workspace":{"closed":[{"key":"dekzer.locations","record":{"id":28},"beside":[17]}]}});
        fs::write(&path, saved.to_string()).unwrap();
        let (profile, notice) = restore(&path).unwrap();
        assert!(notice.is_none());
        let serialized = serde_json::to_value(profile).unwrap();
        for pointer in ["/layout/center/children/0", "/layout/left_dock/panel"] {
            let item = serialized.pointer(pointer).unwrap();
            assert_eq!(item["panel_name"], "dekzer.files");
            assert_eq!(item["info"], leaf["info"]);
        }
        let closed = &serialized["workspace"]["closed"][0];
        assert_eq!(closed["key"], "dekzer.files");
        assert_eq!(closed["record"]["id"], 28);
        assert_eq!(closed["beside"][0], 17);
    }

    #[test]
    fn the_workspace_state_round_trips() {
        let closed = ClosedPanel {
            key: "dekzer.library".into(),
            record: PanelRecord {
                id: Some(InstanceId(9)),
                ..Default::default()
            },
            beside: vec![InstanceId(4)],
            before: Some(InstanceId(4)),
        };
        let p = Profile {
            output: crate::audio::OutputPolicy::Device {
                id: "fixture:endpoint-a".into(),
                name: "USB interface".into(),
            },
            workspace: WorkspaceState {
                active: Some(InstanceId(2)),
                closed: vec![closed.clone()],
                player_height: Some(120.),
                ..Default::default()
            },
            expanded: vec!["c:/music".into()],
            ..Default::default()
        };
        let back: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back.workspace.active, Some(InstanceId(2)));
        assert_eq!(back.workspace.closed, vec![closed]);
        assert_eq!(back.workspace.player_height, Some(120.));
        assert_eq!(back.expanded, p.expanded);
        assert_eq!(back.output, p.output);
    }
    #[test]
    fn retired_player_presentation_keys_are_ignored() {
        // Earlier builds saved a detailed level readout and a compact
        // waveform layout. Both are gone; the rest of the workspace loads.
        let p: Profile = serde_json::from_value(serde_json::json!({
            "volume": 0.4, "detailed_levels": true, "wave_layout": "compact",
            "show_levels": true, "full_cd": true
        }))
        .unwrap();
        assert_eq!(p.volume, 0.4);
        assert_eq!(p.output, crate::audio::OutputPolicy::SystemDefault);
        assert!(p.full_cd);
        let saved = serde_json::to_value(&p).unwrap();
        for key in ["detailed_levels", "wave_layout", "show_levels"] {
            assert!(saved.get(key).is_none(), "{key}");
        }
    }
    #[test]
    fn the_player_timeline_defaults_to_the_slider_and_round_trips() {
        // Profiles from before the choice existed open with the slider.
        let earlier: Profile = serde_json::from_value(serde_json::json!({"volume": 0.4})).unwrap();
        assert_eq!(earlier.timeline, crate::player::Timeline::Slider);
        let p = Profile {
            timeline: crate::player::Timeline::Waveform,
            ..Default::default()
        };
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["timeline"], "waveform");
        let restored: Profile = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.timeline, crate::player::Timeline::Waveform);
    }
    #[test]
    fn earlier_cover_choices_are_saved_unchanged_until_adopted() {
        let saved = serde_json::json!({
            "identities": {"collections": {"1": {"kind": "symbol", "symbol": "folder", "tint": "red"}}}
        });
        let p: Profile = serde_json::from_value(saved.clone()).unwrap();
        // While the identity store has not confirmed adopting them, a save
        // writes them back as they were.
        let written = serde_json::to_value(&p).unwrap();
        assert_eq!(written["identities"], saved["identities"]);
        // Once adopted, the workspace snapshot carries none and omits them.
        let adopted = serde_json::to_value(Profile::default()).unwrap();
        assert!(adopted.get("identities").is_none());
    }
    #[test]
    fn late_snapshot_cannot_overwrite_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let file = ProfileFile::new(path.clone());
        let latest = Profile {
            volume: 0.25,
            ..Default::default()
        };
        file.commit(2, &latest).unwrap();
        file.commit(1, &Profile::default()).unwrap();
        assert_eq!(restore(&path).unwrap().0.volume, 0.25);
    }
    #[test]
    fn corrupt_bytes_survive_recovery_and_subsequent_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        fs::write(&path, b"truncated").unwrap();
        let (fresh, warning) = restore(&path).unwrap();
        assert!(warning.is_some());
        let backup = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p != &path)
            .unwrap();
        ProfileFile::new(path.clone()).commit(1, &fresh).unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"truncated");
        assert!(restore(&path).unwrap().1.is_none());
    }
    #[test]
    fn concurrent_sessions_cannot_replace_each_others_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let (first, _, _) = ProfileFile::open(path.clone());
        let (second, _, notice) = ProfileFile::open(path.clone());
        assert!(notice.is_some());
        second
            .commit(
                1,
                &Profile {
                    volume: 0.1,
                    ..Default::default()
                },
            )
            .unwrap();
        first
            .commit(
                1,
                &Profile {
                    volume: 0.2,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(restore(&path).unwrap().0.volume, 0.2);
        assert_eq!(restore(&second.path).unwrap().0.volume, 0.1);
        drop(first);
        assert!(ProfileFile::open(path).2.is_none());
    }
    #[test]
    fn failed_replace_can_retry_same_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        fs::create_dir(&path).unwrap();
        let file = ProfileFile::new(path.clone());
        assert!(file.commit(1, &Profile::default()).is_err());
        fs::remove_dir(path).unwrap();
        file.commit(1, &Profile::default()).unwrap();
    }
}
