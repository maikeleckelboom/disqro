//! The window owns the dock, the panel picker and the persistent player.
//! The shell addresses the browser most recently activated in the dock.
//!
//! Every view in the dock is a [`Panel`]: an instance of a registered
//! [`PanelType`](crate::panels::PanelType). The workspace creates, places,
//! closes, reopens, saves and restores instances without knowing their types,
//! and coordinates the one thing that spans them, the active Music Browser.
//! The player is not a dock panel: it is part of the window, so no
//! arrangement of panels can close it or interrupt playback.
mod chrome;
mod docks;
#[cfg(all(test, windows))]
mod media_tests;
mod output;
mod recovery;
mod search;
mod settings;
pub(crate) mod skin;

use crate::{
    artwork::identity::{Identities, IdentityEvent},
    audio::{Command, OutputPolicy, Transport},
    browser::{Browser, Reveal},
    catalog::{Catalog, CatalogEvent, Targets},
    panels::{
        self, Destination, Home, InstanceId, Instances, Panel, PanelRecord, PanelRequest,
        PanelType, Router, RouterEvent, Services, Template,
        browser::{BrowserPane, BrowserState},
        files::{Files, FilesChanged},
    },
    player::{Player, PlayerEvent},
    profile::{self, ClosedPanel, Profile, SavedQueue, WindowPrefs, WorkspaceState},
    store::Scope,
    system::{System, SystemEvent},
    table::Layouts,
    theme::materials,
};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        button::*,
        dock::*,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        scroll::{Scrollbar, ScrollbarMode},
        *,
    },
    prelude::*,
    *,
};
use skin::{Skin, SkinState, panel_of};
use std::{collections::HashMap, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

gpui_kit::actions!(
    dekzer,
    [
        OpenFolder,
        FindTrack,
        SearchLibrary,
        ToggleLeftDock,
        ToggleRightDock,
        PlayPause,
        TogglePlaybackScope,
        PlaySelected,
        OpenDirectory,
        GoBack,
        GoForward,
        GoUp,
        PreviousDestination,
        NextDestination,
        PreviousRelease,
        NextRelease,
        FocusLocation,
        Refresh,
        NextTrack,
        PreviousTrack,
        ShowQueue,
        HideToTray,
        Quit,
        ToggleLike,
        ActivateTrackLike,
        OpenTrackArtist,
        RateOne,
        RateTwo,
        RateThree,
        RateFour,
        RateFive,
        ClearRating,
        ExtendUp,
        ExtendDown,
        MovePlaylistUp,
        MovePlaylistDown,
        RemoveFromPlaylist,
        NewPlaylist,
        AddMusicFolder,
        NewBrowserTab,
        CloseTab,
        SplitRight,
        SplitDown,
        OpenSettings
    ]
);

pub fn bind_keys(cx: &mut App) {
    crate::player::markers::bind_keys(cx);
    output::bind_keys(cx);
    settings::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, Some("Dekzer")),
        KeyBinding::new("alt-w", TogglePlaybackScope, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-o", OpenFolder, Some("Dekzer")),
        KeyBinding::new("ctrl-alt-left", ToggleLeftDock, Some("Dekzer")),
        KeyBinding::new("ctrl-alt-right", ToggleRightDock, Some("Dekzer")),
        KeyBinding::new("alt-q", ShowQueue, Some("Dekzer")),
        KeyBinding::new("ctrl-k", SearchLibrary, Some("Dekzer")),
        KeyBinding::new("ctrl-f", FindTrack, Some("Dekzer")),
        KeyBinding::new("ctrl-l", FocusLocation, Some("Dekzer")),
        KeyBinding::new("alt-d", FocusLocation, Some("Dekzer")),
        KeyBinding::new("f4", FocusLocation, Some("Dekzer")),
        KeyBinding::new("ctrl-t", NewBrowserTab, Some("Dekzer")),
        KeyBinding::new("ctrl-w", CloseTab, Some("Dekzer")),
        // Splitting is a drag toward a panel's edge; these keep it reachable
        // from the keyboard for the panel that has focus.
        KeyBinding::new("ctrl-\\", SplitRight, Some("Dekzer")),
        KeyBinding::new("ctrl-shift-\\", SplitDown, Some("Dekzer")),
        KeyBinding::new(
            "space",
            PlayPause,
            Some("Dekzer && !Input && !NavigationRow && !TransportControl && !PanelIconButton && !CuePointControl && !SettingsDestination"),
        ),
        KeyBinding::new("enter", PlaySelected, Some("DataTable && !PanelIconButton")),
        KeyBinding::new("enter", OpenTrackArtist, Some("TrackArtist")),
        KeyBinding::new("space", OpenTrackArtist, Some("TrackArtist")),
        KeyBinding::new("enter", ActivateTrackLike, Some("TrackLike")),
        KeyBinding::new("space", ActivateTrackLike, Some("TrackLike")),
        KeyBinding::new("enter", OpenDirectory, Some("Tree")),
        // The last binding of an action is the one menus show.
        KeyBinding::new("backspace", GoBack, Some("Dekzer && !Input && !SettingsDestination")),
        KeyBinding::new("alt-left", GoBack, Some("Dekzer")),
        KeyBinding::new("alt-right", GoForward, Some("Dekzer")),
        KeyBinding::new("alt-up", GoUp, Some("Dekzer && !Queue")),
        KeyBinding::new(
            "alt-pageup",
            PreviousDestination,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-pagedown",
            NextDestination,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-shift-pageup",
            PreviousRelease,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-shift-pagedown",
            NextRelease,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new("f5", Refresh, Some("Dekzer")),
        KeyBinding::new("ctrl-right", NextTrack, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-left", PreviousTrack, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-q", Quit, Some("Dekzer")),
        KeyBinding::new("alt-l", ToggleLike, Some("Dekzer && !Input")),
        KeyBinding::new("alt-1", RateOne, Some("Dekzer && !Input")),
        KeyBinding::new("alt-2", RateTwo, Some("Dekzer && !Input")),
        KeyBinding::new("alt-3", RateThree, Some("Dekzer && !Input")),
        KeyBinding::new("alt-4", RateFour, Some("Dekzer && !Input")),
        KeyBinding::new("alt-5", RateFive, Some("Dekzer && !Input")),
        KeyBinding::new("alt-0", ClearRating, Some("Dekzer && !Input")),
        KeyBinding::new(
            "delete",
            RemoveFromPlaylist,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new("shift-up", ExtendUp, Some("MusicTracks > DataTable")),
        KeyBinding::new("shift-down", ExtendDown, Some("MusicTracks > DataTable")),
        KeyBinding::new(
            "ctrl-shift-up",
            MovePlaylistUp,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new(
            "ctrl-shift-down",
            MovePlaylistDown,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new("ctrl-n", NewPlaylist, Some("Dekzer")),
    ]);
}

/// Layouts written with another version are replaced by the default layout;
/// the rest of the profile is kept. Version 4 keeps the sidebars in docks of
/// their own; a version 3 layout is converted.
const LAYOUT_VERSION: usize = 4;
/// The player's height while it shows the overview waveform, which the
/// listener can change. With the seek slider it is as tall as its controls.
const PLAYER_HEIGHT: f32 = 140.;
const PLAYER_MIN: f32 = 128.;
const PLAYER_MAX: f32 = 240.;
const LEADING_WIDTH: f32 = 232.;
const TRAILING_WIDTH: f32 = 300.;

/// A live pane and the subscription that carries its requests here.
struct Tracked {
    pane: Entity<Panel>,
    _events: Subscription,
}

/// Where a new pane goes.
enum Place {
    Pane(NodeId, Option<usize>),
    Beside(NodeId, gpui_kit::base::Placement, Option<Pixels>),
    /// The first group of a region, or a new one when it holds none, with
    /// the width a new sidebar starts at.
    Region(DockPlacement, Option<Pixels>),
}

/// A saved layout this build lays out, or `None` for one written with another
/// version, which the default layout replaces.
/// `hidden` is which sidebars a version 3 profile kept hidden.
fn current_layout(layout: Option<DockAreaState>, hidden: (bool, bool)) -> Option<DockAreaState> {
    let layout = layout?;
    match layout.version {
        Some(LAYOUT_VERSION) => Some(layout),
        Some(3) => Some(docks::docks_from_columns(layout, hidden.0, hidden.1)),
        _ => None,
    }
}

/// The player's top edge being dragged.
#[derive(Clone)]
struct PlayerResize;
impl Render for PlayerResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct Shell {
    transport: Rc<Transport>,
    output_policy: OutputPolicy,
    services: Services,
    dock: Entity<DockArea>,
    dock_scroll: ScrollHandle,
    skin: Rc<SkinState>,
    panes: HashMap<PanelId, Tracked>,
    undo: Option<recovery::Checkpoint>,
    drag_checkpoint: Option<(PanelId, NodeId, usize, recovery::Checkpoint)>,
    /// Recent closed instances, with their former group companions.
    closed: Vec<ClosedPanel>,
    search: Entity<search::LibrarySearch>,
    /// The Library search field is open over the top row.
    search_open: bool,
    search_visible: bool,
    /// Which docks held panels at the last layout change, so a dock closes
    /// when its last panel leaves but stays open when shown empty.
    docks_populated: [bool; 2],
    dock_covered: bool,
    /// Settings, while it is the destination in the workspace's place.
    settings: Option<Entity<settings::SettingsView>>,
    /// Where focus was when Settings opened, to return it there.
    settings_return: Option<FocusHandle>,
    player_height: f32,
    profile: Option<Arc<profile::ProfileFile>>,
    save_revision: u64,
    quitting: bool,
    listening: Option<crate::listening::Writer>,
    save_dirty: bool,
    window: AnyWindowHandle,
    prefs: WindowPrefs,
    system: Option<System>,
    hwnd: isize,
    window_visible: bool,
    hidden_to_tray: bool,
    save_pending: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn native_handle(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// The Music Browser a pane shows, if it is one.
fn browser_of(pane: &Entity<Panel>, cx: &App) -> Option<Entity<Browser>> {
    pane.read(cx)
        .content
        .as_any()
        .downcast_ref::<BrowserPane>()
        .map(|p| p.browser.clone())
}

impl Shell {
    pub fn new(arg: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (file, mut saved, profile_notice) = match profile::location() {
            Some(path) => {
                let (file, saved, notice) = profile::ProfileFile::open(path);
                (Some(Arc::new(file)), saved, notice)
            }
            None => (
                None,
                Profile::default(),
                Some("Workspace storage is unavailable.".into()),
            ),
        };
        crate::theme::apply_requested(saved.appearance, cx);
        crate::theme::sync_window(window, cx);
        cx.observe_window_appearance(window, |_, _, cx| {
            crate::theme::apply_requested(crate::theme::requested(cx), cx);
        })
        .detach();
        let volume = saved.volume.clamp(0., 1.);
        let catalog = cx.new(Catalog::new);
        let listening = crate::store::Store::location().map(|path| {
            let (writer, updates) = crate::listening::Writer::spawn(path);
            catalog.update(cx, |c, cx| c.watch_listening(updates, cx));
            writer
        });
        let wave_motion = crate::panels::waveform::Motion::default();
        let transport = Rc::new(Transport::with_output(
            volume,
            listening.clone(),
            cx.try_global::<crate::musical_analysis::AnalysisHost>()
                .cloned(),
            saved.output.clone(),
        ));
        let player = cx.new(|cx| {
            Player::new(
                volume,
                saved.full_cd,
                saved.timeline,
                transport.clone(),
                wave_motion.clone(),
                &catalog,
                cx,
            )
        });
        let layouts = saved
            .table_layouts
            .take()
            .map(Layouts::validate)
            .unwrap_or_default();
        let router = cx.new(|_| {
            Router::new(Template {
                layouts,
                prefs: saved.collection.clone(),
            })
        });
        let files =
            cx.new(|cx| Files::new(saved.places.take(), std::mem::take(&mut saved.expanded), cx));
        let identities = Identities::install(
            crate::store::Store::location().as_deref(),
            file.as_ref()
                .and_then(|f| f.path().file_name())
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            std::mem::take(&mut saved.identities),
            catalog.clone(),
            cx,
        );
        let services = Services {
            player: player.clone(),
            wave_motion,
            catalog: catalog.clone(),
            files: files.clone(),
            router: router.clone(),
        };
        // Every type can be rebuilt from a saved layout by its key.
        for ty in panels::TYPES.iter().copied() {
            let services = services.clone();
            register_panel(cx, ty.key, move |context, window, cx| {
                let record = PanelRecord::read(context.info());
                let id = record.id.unwrap_or_else(|| InstanceId::fresh(|_| false));
                let pane = cx.new(|cx| Panel::new(ty, id, &record, &services, window, cx));
                Arc::new(pane)
            });
        }
        let skin = SkinState::new(cx.weak_entity());
        let dock = {
            let skin = skin.clone();
            cx.new(|cx| {
                let inner = DockSkin::new(cx);
                DockArea::new("listening", Some(LAYOUT_VERSION), window, cx)
                    .with_renderer(Rc::new(Skin::new(inner, skin)))
            })
        };
        let (events_tx, events_rx) = async_channel::unbounded();
        let system = if crate::audio::silent_qualification() {
            // The private measurement window must not register for the owner's media keys.
            None
        } else {
            System::new(events_tx, transport.sender())
        };
        let subscriptions = vec![
            cx.subscribe_in(&dock, window, |s: &mut Self, _, e, w, cx| {
                if let DockEvent::LayoutChanged = e {
                    s.layout_changed(w, cx)
                }
            }),
            cx.subscribe(&files, |s: &mut Self, _, _: &FilesChanged, cx| {
                s.schedule_save(cx)
            }),
            cx.subscribe_in(&identities, window, |_: &mut Self, _, e, w, cx| match e {
                IdentityEvent::Notice(text) => w.push_notification(text.clone(), cx),
            }),
            cx.observe(&router, |s: &mut Self, _, cx| {
                s.schedule_save(cx);
                cx.notify();
            }),
            cx.subscribe_in(&router, window, |s: &mut Self, _, e, w, cx| match e {
                RouterEvent::Open(destination) => {
                    s.open_browser(Some(destination.clone()), None, None, w, cx);
                }
                RouterEvent::Beside(destination) => {
                    let place = s
                        .active_browser_pane(cx)
                        .and_then(|p| s.node_of(&p, cx))
                        .map(|node| {
                            if s.skin.can_open_beside(node) {
                                Place::Beside(node, gpui_kit::base::Placement::Right, None)
                            } else {
                                Place::Pane(node, None)
                            }
                        });
                    s.open_browser(Some(destination.clone()), None, place, w, cx);
                }
                RouterEvent::Reveal(target) => {
                    if s.browser(cx).is_some_and(|b| b.entity_id() == *target) {
                        s.reveal_active_browser(w, cx);
                    }
                }
                RouterEvent::ShowArtwork(pin) => s.show_artwork(pin.clone(), w, cx),
                RouterEvent::Analysis(request) => {
                    let pane = s.open_panel(&panels::preparation::TYPE, None, w, cx);
                    panels::preparation::show(&pane, *request, cx);
                }
            }),
            // Favorites can change anywhere; the player shows the playing
            // recording's.
            cx.observe(&catalog, |s: &mut Self, _, cx| s.sync_favorite(cx)),
            cx.subscribe_in(&catalog, window, |s: &mut Self, catalog, e, window, cx| {
                if matches!(e, CatalogEvent::Marks(changes) if changes.likes_changed()) {
                    s.sync_favorite(cx);
                }
                if matches!(e, CatalogEvent::Structure(_)) {
                    let track = s.services.player.read(cx).status.track.clone();
                    catalog.update(cx, |c, cx| c.index_playing(track, true, cx));
                }
                if matches!(
                    e,
                    CatalogEvent::ArtworkChanged | CatalogEvent::PlayingDisc { refresh: true }
                ) {
                    s.services.player.update(cx, |p, cx| p.refresh_cover(cx));
                }
                if let CatalogEvent::Notice(text) = e {
                    window.push_notification(text.clone(), cx);
                }
            }),
            cx.subscribe_in(&player, window, |s: &mut Self, _, e, w, cx| match e {
                PlayerEvent::Locate(track, context, dest) => {
                    if let Some(browser) = s.browser(cx) {
                        s.reveal_active_browser(w, cx);
                        browser.update(cx, |b, cx| b.locate(track.clone(), *context, *dest, w, cx));
                    } else {
                        w.push_notification("Open a Music Browser to show this track.", cx);
                    }
                }
                PlayerEvent::ShowArtwork { full_window } => {
                    s.show_playing_artwork(*full_window, w, cx)
                }
                PlayerEvent::ContinueCd(entry) => match s.browser(cx) {
                    Some(b) => b.update(cx, |b, cx| b.continue_cd(entry.clone(), cx)),
                    None => crate::browser::continue_cd(
                        &s.services.catalog,
                        &s.services.player,
                        entry.clone(),
                        cx,
                    ),
                },
                PlayerEvent::ToggleFavorite(track) => {
                    let targets = match track.library_id {
                        Some(id) => Targets::Keys(crate::store::Scope::Library(None), vec![id]),
                        None => Targets::Tracks(vec![track.clone()]),
                    };
                    s.services
                        .catalog
                        .update(cx, |c, cx| c.toggle_like(targets, cx));
                }
                PlayerEvent::QueueChanged
                | PlayerEvent::TrackChanged
                | PlayerEvent::StateChanged => {
                    if matches!(e, PlayerEvent::TrackChanged) {
                        let track = s.services.player.read(cx).status.track.clone();
                        s.services
                            .catalog
                            .update(cx, |c, cx| c.index_playing(track, false, cx));
                        s.sync_favorite(cx);
                    }
                    s.update_system(cx);
                    s.schedule_save(cx);
                }
                PlayerEvent::EditCuePoint(edit) => {
                    let (at, row) = edit.as_ref();
                    let pane = s.open_panel(&crate::player::markers::TYPE, None, w, cx);
                    crate::player::markers::edit_in_panel(&pane, at.clone(), row.clone(), w, cx);
                }
                PlayerEvent::ShowCuePoints => {
                    s.open_panel(&crate::player::markers::TYPE, None, w, cx);
                }
                PlayerEvent::Notice(text) => {
                    w.push_notification(text.clone(), cx);
                }
                // The player's height follows its timeline.
                PlayerEvent::TimelineChanged => {
                    cx.notify();
                    s.schedule_save(cx);
                }
                PlayerEvent::PlaySelection
                | PlayerEvent::OutputChanged
                | PlayerEvent::WaveChanged
                | PlayerEvent::MarkersChanged
                | PlayerEvent::CueActivity
                | PlayerEvent::WaveEvidence => {}
            }),
            cx.observe_window_visibility(window, |s: &mut Self, visibility, _, cx| {
                let visible = visibility == WindowVisibility::Visible;
                s.window_visible = visible;
                s.sync_panel_display(cx);
                s.services
                    .player
                    .update(cx, |p, cx| p.set_visible(visible, cx));
                if visible {
                    s.hidden_to_tray = false;
                }
            }),
        ];
        let workspace = std::mem::take(&mut saved.workspace);
        let hidden = (workspace.left_hidden, workspace.right_hidden);
        let owner = cx.weak_entity();
        let search = cx.new(|cx| search::LibrarySearch::new(owner, catalog.clone(), window, cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let mut app = Self {
            transport,
            output_policy: saved.output,
            services,
            dock,
            dock_scroll: ScrollHandle::default(),
            skin,
            panes: HashMap::new(),
            undo: None,
            drag_checkpoint: None,
            search,
            search_open: false,
            search_visible: false,
            docks_populated: [false; 2],
            dock_covered: false,
            settings: None,
            settings_return: None,
            closed: workspace.closed,
            player_height: workspace
                .player_height
                .unwrap_or(PLAYER_HEIGHT)
                .clamp(PLAYER_MIN, PLAYER_MAX),
            profile: file,
            save_revision: 0,
            quitting: false,
            listening,
            save_dirty: false,
            window: window.window_handle(),
            prefs: saved.window,
            system,
            hwnd: native_handle(window),
            window_visible: window.visibility() == WindowVisibility::Visible,
            hidden_to_tray: false,
            save_pending: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        let loaded = current_layout(saved.layout.take(), hidden).is_some_and(|layout| {
            app.dock
                .update(cx, |d, cx| d.load(layout, window, cx))
                .is_ok()
        });
        if loaded {
            app.sync_panes(window, cx);
            let active = workspace
                .active
                .and_then(|id| app.pane_with(id, cx))
                .and_then(|p| browser_of(&p, cx));
            if let Some(browser) = active {
                app.services
                    .router
                    .update(cx, |r, cx| r.set_active(Some(&browser), cx));
            }
        } else {
            app.reset(None, window, cx);
        }
        app.sync_active_browser(cx);
        if let Some(saved) = saved.queue.take()
            && !saved.queue.entries.is_empty()
        {
            app.services.player.update(cx, |p, cx| {
                p.command(Command::Restore(Box::new(saved.queue), saved.position), cx)
            });
        }
        if let Some(target) = arg {
            app.open_argument(target, window, cx);
        }
        if let Some(browser) = app.browser(cx) {
            browser.read(cx).list_focus(cx).focus(window, cx);
        }
        if let Some(notice) = profile_notice {
            // The component notification layer is installed after the workspace constructor.
            window.on_next_frame(move |window, cx| window.push_notification(notice, cx));
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                if this
                    .update_in(cx, |s, w, cx| s.system_event(event, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |s, cx| {
                if s.prefs.close_to_tray && s.tray_available() {
                    s.hide_to_tray(window, cx);
                    false
                } else {
                    s.quit(window, cx);
                    false
                }
            })
            .unwrap_or(true)
        });
        app
    }

    /// A file or folder passed on the command line opens in the active
    /// browser, playing the file.
    fn open_argument(&mut self, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let browser = self.ensure_browser(window, cx);
        let navigation = browser.update(cx, Browser::begin_navigation);
        let player = self.services.player.clone();
        let generation = player.read(cx).play_request.next();
        cx.spawn_in(window, async move |_, cx| {
            let (target, is_dir) = cx
                .background_spawn(async move {
                    let is_dir = target.is_dir();
                    (target, is_dir)
                })
                .await;
            let _ = browser.update_in(cx, |b, window, cx| {
                if !b.navigation_is_current(navigation) {
                    return;
                }
                if is_dir {
                    b.open(target, window, cx);
                } else if let Some(parent) = target.parent().map(std::path::Path::to_owned) {
                    b.open_revealing(parent, Some(Reveal::Play(target, generation)), window, cx);
                }
            });
        })
        .detach();
    }

    // ----- Panes ---------------------------------------------------------

    fn center(&self, cx: &App) -> PaneTree {
        self.dock
            .read(cx)
            .layout(DockPlacement::Center)
            .cloned()
            .unwrap_or_else(|| PaneTree::new(RootKind::Split))
    }
    /// Every panel in the layout: the leading sidebar, the main area, then
    /// the trailing sidebar.
    fn panel_ids(&self, cx: &App) -> Vec<PanelId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .flat_map(|t| t.panels().collect::<Vec<_>>())
            .collect()
    }
    /// The panes in the dock, in layout order.
    fn ordered(&self, cx: &App) -> Vec<Entity<Panel>> {
        self.panel_ids(cx)
            .into_iter()
            .filter_map(|id| self.panes.get(&id).map(|t| t.pane.clone()))
            .collect()
    }
    /// The tab group holding `panel`, in whichever region.
    fn find_panel_node(&self, panel: PanelId, cx: &App) -> Option<NodeId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .find_map(|t| t.find_panel_node(panel))
    }
    /// A group's panels and the index of the one it shows.
    fn pane_tabs(&self, node: NodeId, cx: &App) -> Option<(Vec<PanelId>, usize)> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .find_map(|t| match t.find_node(node)?.kind() {
                PaneRef::Tabs { panels, active_ix } => Some((panels.to_vec(), active_ix)),
                PaneRef::Split { .. } => None,
            })
    }
    fn pane_with(&self, id: InstanceId, cx: &App) -> Option<Entity<Panel>> {
        self.panes
            .values()
            .find(|t| t.pane.read(cx).id == id)
            .map(|t| t.pane.clone())
    }
    /// Keep a release in an Artwork panel: one already showing it, else one
    /// following playback, else a new one. A panel keeping or examining
    /// another release is left as it is.
    fn show_artwork(
        &mut self,
        pin: panels::artwork::Pin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use panels::artwork::Association;
        let candidates = self.artwork_panels(cx);
        let showing = candidates
            .iter()
            .find(|(panel, _)| panel.read(cx).shows(&pin.subject, cx));
        let following = candidates
            .iter()
            .find(|(panel, _)| panel.read(cx).association() == Association::Following);
        let shown = showing.or(following).cloned();
        if let Some(panel) = self.reveal_artwork(shown, window, cx) {
            panel.update(cx, |p, cx| p.pin(pin, cx));
        }
    }
    /// Show the playing release's artwork in an Artwork panel following
    /// playback, else a new one, optionally in the full-window view. A panel
    /// keeping or examining a release is left as it is.
    fn show_playing_artwork(
        &mut self,
        full_window: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use panels::artwork::Association;
        let following = self
            .artwork_panels(cx)
            .into_iter()
            .find(|(panel, _)| panel.read(cx).association() == Association::Following);
        if let Some(panel) = self.reveal_artwork(following, window, cx) {
            let viewer = panel.read(cx).viewer.clone();
            if full_window {
                viewer.update(cx, |v, cx| v.enter_immersive(window, cx));
            } else {
                viewer.read(cx).focus_handle().focus(window, cx);
            }
        }
    }
    /// The Artwork panels, in workspace order, with their panes.
    fn artwork_panels(
        &self,
        cx: &App,
    ) -> Vec<(Entity<panels::artwork::ArtworkPanel>, Entity<Panel>)> {
        self.ordered(cx)
            .into_iter()
            .filter_map(|pane| Some((Self::artwork_panel_of(&pane, cx)?, pane)))
            .collect()
    }
    fn artwork_panel_of(
        pane: &Entity<Panel>,
        cx: &App,
    ) -> Option<Entity<panels::artwork::ArtworkPanel>> {
        pane.read(cx)
            .content
            .as_any()
            .downcast_ref::<Entity<panels::artwork::ArtworkPanel>>()
            .cloned()
    }
    /// Bring a chosen Artwork panel forward, or open a new one.
    fn reveal_artwork(
        &mut self,
        chosen: Option<(Entity<panels::artwork::ArtworkPanel>, Entity<Panel>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<panels::artwork::ArtworkPanel>> {
        let pane = match chosen {
            Some((_, pane)) => {
                self.reveal(&pane, window, cx);
                pane
            }
            None => self.open_panel(&panels::artwork::TYPE, None, window, cx),
        };
        Self::artwork_panel_of(&pane, cx)
    }
    fn pane_of_type(&self, ty: &PanelType, cx: &App) -> Option<Entity<Panel>> {
        self.ordered(cx).into_iter().find(|p| p.read(cx).ty == ty)
    }
    fn is_open(&self, ty: &PanelType, cx: &App) -> bool {
        self.panes.values().any(|t| t.pane.read(cx).ty == ty)
    }
    fn panel_id(pane: &Entity<Panel>) -> PanelId {
        PanelId::from(pane.entity_id())
    }
    /// The tab group holding a pane.
    fn node_of(&self, pane: &Entity<Panel>, cx: &App) -> Option<NodeId> {
        self.find_panel_node(Self::panel_id(pane), cx)
    }
    /// The panes sharing a group, in tab order.
    fn pane_members(&self, node: NodeId, cx: &App) -> Vec<Entity<Panel>> {
        self.pane_tabs(node, cx)
            .map(|(panels, _)| {
                panels
                    .iter()
                    .filter_map(|id| self.panes.get(id).map(|t| t.pane.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// Whether a pane is the tab its group shows.
    fn is_displayed(&self, pane: &Entity<Panel>, cx: &App) -> bool {
        let id = Self::panel_id(pane);
        self.node_of(pane, cx)
            .and_then(|node| self.pane_tabs(node, cx))
            .is_some_and(|(panels, active_ix)| panels.get(active_ix) == Some(&id))
    }

    /// Follows the dock after any edit: tracks new panes, forgets closed
    /// ones, and keeps navigation directed at an open browser.
    fn layout_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_panel_drag(cx);
        self.close_empty_docks(window, cx);
        self.skin.retain_groups(&self.panel_nodes(cx));
        self.sync_panes(window, cx);
        self.sync_active_browser(cx);
        self.schedule_save(cx);
        cx.notify();
    }
    /// Every layout node in every region.
    fn panel_nodes(&self, cx: &App) -> Vec<NodeId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .flat_map(|t| t.node_ids())
            .collect()
    }
    fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.panel_ids(cx);
        for id in &ids {
            if self.panes.contains_key(id) {
                continue;
            }
            let Some(pane) = self.dock.read(cx).panel(*id).and_then(panel_of) else {
                continue;
            };
            let events = cx.subscribe_in(&pane, window, |s: &mut Self, pane, e, w, cx| {
                s.pane_event(pane.clone(), e, w, cx)
            });
            self.panes.insert(
                *id,
                Tracked {
                    pane,
                    _events: events,
                },
            );
        }
        self.panes.retain(|id, tracked| {
            let present = ids.contains(id);
            if !present {
                tracked
                    .pane
                    .update(cx, |pane, cx| pane.set_presented(false, cx));
            }
            present
        });
        self.sync_panel_display(cx);
        // An identity appears once, even in a layout edited by hand.
        let mut seen = Vec::new();
        for pane in self.ordered(cx) {
            let id = pane.read(cx).id;
            if seen.contains(&id) {
                let fresh = InstanceId::fresh(|id| seen.contains(&id));
                pane.update(cx, |p, _| p.id = fresh);
                seen.push(fresh);
            } else {
                seen.push(id);
            }
        }
    }
    fn pane_event(
        &mut self,
        pane: Entity<Panel>,
        e: &PanelRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            PanelRequest::Changed => {
                if let Some(browser) = browser_of(&pane, cx) {
                    self.remember_browser(&browser, cx);
                }
                self.schedule_save(cx);
                cx.notify();
            }
            PanelRequest::Close => {
                self.close_pane(&pane, window, cx);
            }
            PanelRequest::Duplicate => self.duplicate(&pane, window, cx),
            PanelRequest::Activated => {
                let panes: Vec<_> = self.panes.values().map(|t| t.pane.clone()).collect();
                for other in panes {
                    let active = other == pane;
                    other.update(cx, |p, cx| p.set_active(active, cx));
                }
            }
        }
    }
    /// Seed future browsers from the most recently used browser.
    fn remember_browser(&mut self, browser: &Entity<Browser>, cx: &mut Context<Self>) {
        let b = browser.read(cx);
        let layouts = b.table.read(cx).delegate().layouts.clone();
        let prefs = b.prefs.clone();
        self.services.router.update(cx, |r, _| {
            r.template.layouts = layouts;
            r.template.prefs = prefs;
        });
    }

    fn new_pane(
        &mut self,
        ty: &'static PanelType,
        mut record: PanelRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let taken: Vec<InstanceId> = self.panes.values().map(|t| t.pane.read(cx).id).collect();
        let id = record
            .id
            .filter(|id| !taken.contains(id))
            .unwrap_or_else(|| InstanceId::fresh(|id| taken.contains(&id)));
        record.id = Some(id);
        let services = self.services.clone();
        cx.new(|cx| Panel::new(ty, id, &record, &services, window, cx))
    }
    /// Where a type goes when nothing else decides: its home region. Main
    /// content joins the active browser's group wherever that is.
    fn home_of(&self, ty: &PanelType, cx: &App) -> Option<Place> {
        let region = docks::region_of_home(ty.home);
        if region == DockPlacement::Center
            && let Some(node) = self
                .active_browser_pane(cx)
                .and_then(|p| self.node_of(&p, cx))
        {
            return Some(Place::Pane(node, None));
        }
        let width = match ty.home {
            Home::Leading => Some(px(LEADING_WIDTH)),
            Home::Trailing => Some(px(TRAILING_WIDTH)),
            Home::Main => None,
        };
        Some(Place::Region(region, width))
    }
    /// Puts a new pane in the dock and shows it, with the sidebar it joins.
    fn place(
        &mut self,
        pane: &Entity<Panel>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let id = Self::panel_id(pane);
        let place = place.unwrap_or(Place::Region(DockPlacement::Center, None));
        let region = match &place {
            Place::Pane(node, _) | Place::Beside(node, ..) => self
                .region_of_node(*node, cx)
                .unwrap_or(DockPlacement::Center),
            Place::Region(region, _) => *region,
        };
        // GPUI adds a panel to its region's first tab group. When the new
        // panel moves elsewhere, restore the tab that group originally showed.
        let first_group = self
            .tree(region, cx)
            .and_then(|tree| tree.panels().next().and_then(|p| tree.find_panel_node(p)));
        let previous = first_group
            .and_then(|node| self.pane_tabs(node, cx))
            .and_then(|(panels, ix)| panels.get(ix).copied());
        let size = match place {
            Place::Region(_, size) => size,
            _ => None,
        };
        self.dock.update(cx, |d, cx| {
            d.add_panel(pane.clone(), region, size, window, cx);
            if first_group.is_some() {
                match place {
                    Place::Pane(node, ix) => d.move_panel(
                        id,
                        InsertTarget::Tabs {
                            node,
                            ix,
                            activate: true,
                        },
                        window,
                        cx,
                    ),
                    Place::Beside(node, placement, size) => d.move_panel(
                        id,
                        InsertTarget::Split {
                            node,
                            placement,
                            size,
                        },
                        window,
                        cx,
                    ),
                    Place::Region(..) => {}
                }
            }
            if let Some(previous) = previous
                && d.layout(region)
                    .and_then(|layout| layout.find_panel_node(id))
                    != first_group
            {
                d.select_panel(previous, window, cx);
            }
            d.select_panel(id, window, cx);
        });
        self.show_region_of(pane, window, cx);
        self.layout_changed(window, cx);
        pane.read(cx).focus_handle(cx).focus(window, cx);
    }
    /// Opens a panel of `ty`: shows the open one of a single-instance type,
    /// otherwise adds one at the requested place, its last place, or its home.
    fn open_panel(
        &mut self,
        ty: &'static PanelType,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        if ty.instances == Instances::Single
            && let Some(pane) = self.pane_of_type(ty, cx)
        {
            self.reveal(&pane, window, cx);
            return pane;
        }
        self.remember_layout(None, cx);
        let closed = (ty.instances == Instances::Single)
            .then(|| {
                let ix = self.closed.iter().position(|c| c.key == ty.key)?;
                Some(self.closed.remove(ix))
            })
            .flatten();
        self.open_record(ty, place, closed, window, cx)
    }
    fn open_record(
        &mut self,
        ty: &'static PanelType,
        place: Option<Place>,
        closed: Option<ClosedPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let record = closed
            .as_ref()
            .map(|c| c.record.clone())
            .unwrap_or_default();
        let pane = self.new_pane(ty, record, window, cx);
        let place = place
            .or_else(|| self.closed_place(closed.as_ref()?, cx))
            .or_else(|| self.home_of(ty, cx));
        self.place(&pane, place, window, cx);
        if let Some(browser) = browser_of(&pane, cx) {
            self.services
                .router
                .update(cx, |r, cx| r.set_active(Some(&browser), cx));
        }
        pane
    }
    fn closed_place(&self, closed: &ClosedPanel, cx: &App) -> Option<Place> {
        if let Some(next) = closed.before.and_then(|id| self.pane_with(id, cx)) {
            let id = Self::panel_id(&next);
            if let Some(node) = self.find_panel_node(id, cx)
                && let Some((panels, _)) = self.pane_tabs(node, cx)
                && let Some(ix) = panels.iter().position(|peer| *peer == id)
            {
                return Some(Place::Pane(node, Some(ix)));
            }
        }
        closed.beside.iter().find_map(|id| {
            let peer = self.pane_with(*id, cx)?;
            self.node_of(&peer, cx).map(|node| Place::Pane(node, None))
        })
    }
    /// Opens a Music Browser, in `node` or the active content group, showing
    /// `destination` or the view `state` describes.
    fn open_browser(
        &mut self,
        destination: Option<Destination>,
        state: Option<BrowserState>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Browser> {
        self.remember_layout(None, cx);
        let record = state.map(PanelRecord::with_state).unwrap_or_default();
        let pane = self.new_pane(&panels::browser::TYPE, record, window, cx);
        let place = place.or_else(|| self.home_of(&panels::browser::TYPE, cx));
        self.place(&pane, place, window, cx);
        let browser = browser_of(&pane, cx).expect("a Music Browser pane shows a browser");
        self.services
            .router
            .update(cx, |r, cx| r.set_active(Some(&browser), cx));
        if let Some(destination) = destination {
            browser.update(cx, |b, cx| destination.apply(b, window, cx));
        }
        browser
    }
    /// The active browser, opening one when none is open.
    fn ensure_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Browser> {
        match self.browser(cx) {
            Some(browser) => browser,
            None => self.open_browser(None, None, None, window, cx),
        }
    }
    fn duplicate(&mut self, pane: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        let node = self.node_of(pane, cx);
        match browser_of(pane, cx) {
            Some(browser) => {
                let state = BrowserPane::new_tab_state(browser.read(cx), cx);
                self.open_browser(
                    None,
                    Some(state),
                    node.map(|node| Place::Pane(node, None)),
                    window,
                    cx,
                );
            }
            None => {
                self.remember_layout(None, cx);
                let p = pane.read(cx);
                let (ty, mut record) = (p.ty, p.record(cx));
                record.id = None;
                let copy = self.new_pane(ty, record, window, cx);
                self.place(&copy, node.map(|node| Place::Pane(node, None)), window, cx);
            }
        }
    }
    fn reveal(&mut self, pane: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(window, cx);
        let id = Self::panel_id(pane);
        self.dock.update(cx, |d, cx| d.select_panel(id, window, cx));
        self.show_region_of(pane, window, cx);
        pane.read(cx).focus_handle(cx).focus(window, cx);
    }
    fn active_browser_pane(&self, cx: &App) -> Option<Entity<Panel>> {
        let browser = self.browser(cx)?;
        self.ordered(cx)
            .into_iter()
            .find(|p| browser_of(p, cx).as_ref() == Some(&browser))
    }
    fn reveal_active_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(window, cx);
        let pane = self.active_browser_pane(cx);
        if let Some(pane) = pane {
            if !self.is_displayed(&pane, cx) {
                let id = Self::panel_id(&pane);
                self.dock.update(cx, |d, cx| d.select_panel(id, window, cx));
            }
            self.show_region_of(&pane, window, cx);
        }
    }
    /// Closing is one recoverable layout edit.
    fn close_pane(&mut self, pane: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_layout(Some(pane.read(cx).id), cx);
        self.remove_pane(pane, window, cx);
    }
    fn remove_pane(&mut self, pane: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        let p = pane.read(cx);
        let group = self
            .node_of(pane, cx)
            .map(|node| self.pane_members(node, cx))
            .unwrap_or_default();
        let before = group
            .windows(2)
            .find(|pair| pair[0] == *pane)
            .map(|pair| pair[1].read(cx).id);
        let closed = ClosedPanel {
            key: p.ty.key.to_string(),
            record: p.record(cx),
            before,
            beside: group
                .iter()
                .filter(|other| *other != pane)
                .map(|other| other.read(cx).id)
                .collect(),
        };
        // Keep the most recently closed instance of each type in the picker.
        self.closed.retain(|c| c.key != closed.key);
        self.closed.push(closed);
        self.dock
            .update(cx, |d, cx| d.remove_panel(pane.clone(), window, cx));
    }
    fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closed) = self.closed.last() else {
            return;
        };
        let Some(ty) = panels::TYPES
            .iter()
            .copied()
            .find(|ty| ty.key == closed.key)
        else {
            return;
        };
        if closed.record.id.is_some()
            && self
                .undo
                .as_ref()
                .is_some_and(|u| u.closed_id == closed.record.id)
        {
            self.undo_layout(window, cx);
            return;
        }
        self.remember_layout(None, cx);
        let closed = self.closed.pop();
        self.open_record(ty, None, closed, window, cx);
    }
    /// Closes the panel behind a tab; `false` when it is not a pane, such as
    /// a placeholder for a type this build does not know.
    pub fn close_panel(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.panes.get(&id).map(|t| t.pane.clone()) else {
            return false;
        };
        self.close_pane(&pane, window, cx);
        true
    }
    /// Move `pane` into a new group beside its own. A panel alone in its
    /// group stays where it is.
    fn split(
        &mut self,
        pane: &Entity<Panel>,
        placement: gpui_kit::base::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node_of(pane, cx) else {
            return;
        };
        if self.pane_members(node, cx).len() < 2 {
            return;
        }
        self.remember_layout(None, cx);
        let id = Self::panel_id(pane);
        // A move, not `split_at`: the tab leaves its group for the new one.
        let target = InsertTarget::Split {
            node,
            placement,
            size: None,
        };
        self.dock
            .update(cx, |d, cx| d.move_panel(id, target, window, cx));
    }
    /// The pane holding keyboard focus.
    fn focused_pane(&self, window: &Window, cx: &App) -> Option<Entity<Panel>> {
        self.ordered(cx).into_iter().find(|p| {
            let p = p.read(cx);
            p.focus_handle(cx).contains_focused(window, cx)
                || p.tab_focus.contains_focused(window, cx)
                || p.controls_focus.contains_focused(window, cx)
        })
    }

    /// The default arrangement: Library and Files, one Music Browser,
    /// Queue and History. Open instances keep their state; other panels close.
    fn reset(
        &mut self,
        initial: Option<BrowserState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use panels::{browser, files, library, queue};
        if initial.is_none() {
            self.remember_layout(None, cx);
        }
        let mut initial = initial;
        let mut get = |s: &mut Self, ty: &'static PanelType, cx: &mut Context<Self>| {
            let open = if ty == &browser::TYPE {
                let active = s.browser(cx);
                s.ordered(cx)
                    .into_iter()
                    .find(|p| active.is_some() && browser_of(p, cx) == active)
                    .or_else(|| s.pane_of_type(ty, cx))
            } else {
                s.pane_of_type(ty, cx)
            };
            open.unwrap_or_else(|| {
                let record = s
                    .closed
                    .iter()
                    .find(|c| c.key == ty.key)
                    .map(|c| c.record.clone())
                    .or_else(|| {
                        if ty == &browser::TYPE {
                            initial.take().map(PanelRecord::with_state)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                s.new_pane(ty, record, window, cx)
            })
        };
        let library = get(self, &library::TYPE, cx);
        let files = get(self, &files::TYPE, cx);
        let browser = get(self, &browser::TYPE, cx);
        let queue = get(self, &queue::QUEUE, cx);
        let history = get(self, &queue::HISTORY, cx);
        self.closed.retain(|c| {
            ![&library, &files, &browser, &queue, &history]
                .iter()
                .any(|p| {
                    c.record.id == Some(p.read(cx).id)
                        || (p.read(cx).ty.instances == Instances::Single
                            && c.key == p.read(cx).ty.key)
                })
        });
        self.dock.update(cx, |d, cx| {
            d.set_center(
                DockLayout::h_split().child(DockLayout::tabs().panel(browser.clone()), None),
                window,
                cx,
            );
            // A sidebar panel may sit in the other sidebar, so neither is
            // filled while the other still holds it.
            for side in [DockPlacement::Left, DockPlacement::Right] {
                d.remove_dock(side, window, cx);
            }
            for (side, layout, width) in [
                (
                    DockPlacement::Left,
                    DockLayout::tabs().panel(library).panel(files),
                    LEADING_WIDTH,
                ),
                (
                    DockPlacement::Right,
                    DockLayout::tabs().panel(queue).panel(history),
                    TRAILING_WIDTH,
                ),
            ] {
                d.set_dock(side, layout, window, cx);
                d.set_dock_size(side, px(width), window, cx);
                if !d.is_dock_open(side) {
                    d.toggle_dock(side, window, cx);
                }
            }
        });
        self.sync_panes(window, cx);
        if let Some(b) = browser_of(&browser, cx) {
            self.services
                .router
                .update(cx, |r, cx| r.set_active(Some(&b), cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }

    // ----- The active Music Browser ----------------------------------------

    fn browser(&self, cx: &App) -> Option<Entity<Browser>> {
        self.services.router.read(cx).active()
    }
    /// Keeps the active browser among the open ones.
    fn sync_active_browser(&mut self, cx: &mut Context<Self>) {
        let open: Vec<Entity<Browser>> = self
            .ordered(cx)
            .iter()
            .filter_map(|p| browser_of(p, cx))
            .collect();
        let active = self.browser(cx);
        if active.as_ref().is_some_and(|b| open.contains(b)) {
            return;
        }
        let next = open.first().cloned();
        self.services
            .router
            .update(cx, |r, cx| r.set_active(next.as_ref(), cx));
    }
    fn snapshot(&self, cx: &App) -> Profile {
        let p = self.services.player.read(cx);
        let queue = p.queue();
        let router = self.services.router.read(cx);
        let files = self.services.files.read(cx);
        let active = router.active().and_then(|browser| {
            self.ordered(cx)
                .into_iter()
                .find(|p| browser_of(p, cx).as_ref() == Some(&browser))
                .map(|p| p.read(cx).id)
        });
        Profile {
            volume: p.saved_volume(),
            output: self.output_policy.clone(),
            full_cd: p.full_cd,
            timeline: p.timeline(),
            layout: Some(self.dock.read(cx).dump(cx)),
            workspace: WorkspaceState {
                active,
                closed: self.closed.clone(),
                player_height: Some(self.player_height),
                ..Default::default()
            },
            table_layouts: Some(router.template.layouts.clone()),
            places: Some(files.places.state()),
            queue: (!queue.entries.is_empty()).then(|| SavedQueue {
                queue: (**queue).clone(),
                position: p.status.position,
            }),
            window: self.prefs,
            appearance: crate::theme::requested(cx),
            collection: router.template.prefs.clone(),
            expanded: files.expanded(cx),
            identities: crate::artwork::identity::authority(cx)
                .map(|i| i.read(cx).legacy().clone())
                .unwrap_or_default(),
        }
    }
    /// What a library action applies to: the table's selection, or the
    /// playing track when nothing is selected.
    fn targets(&self, cx: &App) -> Targets {
        let playing = || match &self.services.player.read(cx).status.track {
            Some(track) => Targets::Tracks(vec![track.clone()]),
            None => Targets::Tracks(vec![]),
        };
        let Some(browser) = self.browser(cx) else {
            return playing();
        };
        let t = browser.read(cx).table.read(cx);
        let targets = t.delegate().targets(None, t.selected_row());
        if !targets.is_empty()
            || t.selected_row()
                .is_some_and(|i| t.delegate().header(i).is_some())
        {
            return targets;
        }
        match &self.services.player.read(cx).status.track {
            Some(track) => Targets::Tracks(vec![track.clone()]),
            None => targets,
        }
    }
    fn extend_selection(&self, direction: isize, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        browser.read(cx).table.clone().update(cx, |t, cx| {
            let primary = t.selected_row();
            if let Some(row) = t.delegate_mut().extend_selection(primary, direction) {
                t.clear_selection(cx);
                t.scroll_to_row(row, cx);
            }
        });
    }
    fn move_selection(&self, down: bool, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        browser.read(cx).table.clone().update(cx, |t, cx| {
            t.delegate().move_selection(t.selected_row(), down, cx)
        });
    }
    fn rate(&mut self, stars: u8, cx: &mut Context<Self>) {
        let targets = self.targets(cx);
        self.services
            .catalog
            .update(cx, |c, cx| c.rate(targets, stars, cx));
    }
    fn add_music_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add to Library".into()),
        });
        let catalog = self.services.catalog.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = result.await
                && let Some(path) = paths.into_iter().next()
            {
                catalog.update(cx, |c, cx| c.add_root(path, cx));
            }
        })
        .detach();
    }
    /// Keep at most one debounced write in flight. A change during the write
    /// asks for another snapshot after it completes.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.profile.is_none() || self.quitting {
            return;
        }
        self.save_dirty = true;
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let Ok(Some((file, revision, snapshot))) = this.update(cx, |s, cx| {
                    if s.quitting {
                        s.save_pending = false;
                        return None;
                    }
                    s.save_dirty = false;
                    s.save_revision += 1;
                    s.profile
                        .clone()
                        .map(|file| (file, s.save_revision, s.snapshot(cx)))
                }) else {
                    return;
                };
                let result = cx
                    .background_spawn(async move { file.commit(revision, &snapshot) })
                    .await;
                let again = this.update(cx, |s, cx| {
                    if let Err(e) = result {
                        let _ = s.window.update(cx, |_, w, cx| {
                            w.push_notification(format!("Workspace save failed: {e}"), cx)
                        });
                    }
                    s.save_pending = s.save_dirty && !s.quitting;
                    s.save_pending
                });
                if !again.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
    fn update_system(&mut self, cx: &mut Context<Self>) {
        let Some(system) = &mut self.system else {
            return;
        };
        let p = self.services.player.read(cx);
        system.update(p.now_playing().as_ref(), &p.status);
    }
    fn system_event(&mut self, e: SystemEvent, window: &mut Window, cx: &mut Context<Self>) {
        let send = |s: &Self, c: Command, cx: &mut Context<Self>| {
            s.services.player.update(cx, |p, cx| p.command(c, cx))
        };
        match e {
            #[cfg(windows)]
            SystemEvent::AnimationPreferenceChanged => {
                crate::theme::apply_requested(crate::theme::requested(cx), cx)
            }
            SystemEvent::TrayUnavailable => {
                if self.hidden_to_tray {
                    self.show_window(window, cx);
                }
                cx.notify();
            }
            SystemEvent::ShowWindow => self.show_window(window, cx),
            SystemEvent::PlayPause => self.play_pause(cx),
            SystemEvent::Previous => send(self, Command::Step(-1), cx),
            SystemEvent::Next => send(self, Command::Step(1), cx),
            SystemEvent::ShowQueue => {
                self.show_window(window, cx);
                self.open_panel(&panels::queue::QUEUE, None, window, cx);
            }
            SystemEvent::Quit => self.quit(window, cx),
        }
    }
    fn show_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::system::show_window(self.hwnd);
        window.activate_window();
        self.hidden_to_tray = false;
        cx.notify();
    }
    fn tray_available(&self) -> bool {
        self.system.as_ref().is_some_and(System::tray_available)
    }
    fn hide_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.system.as_ref().is_some_and(System::confirm_tray) {
            window.minimize_window();
            return;
        }
        self.hidden_to_tray = true;
        crate::system::hide_window(self.hwnd);
        self.services
            .player
            .update(cx, |p, cx| p.set_visible(false, cx));
        self.schedule_save(cx);
    }
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let file = self.profile.clone();
        self.quitting = true;
        self.save_revision += 1;
        let revision = self.save_revision;
        let mut snapshot = self.snapshot(cx);
        let commands = self.transport.sender();
        let shutdown = commands.clone();
        let listening = self.listening.clone();
        // All personal edits issued before Quit must reach SQLite before process exit.
        let marker_edits = self
            .services
            .player
            .update(cx, |p, _| p.finish_marker_edits());
        let flushed = self.services.catalog.read(cx).handle().map(|s| s.drain());
        // Cover choices too, including an image being stored.
        let identities = crate::artwork::identity::authority(cx).and_then(|i| i.read(cx).drain());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // The transport snapshot advances the preparation generation
                    // that captured cue point edits still need to verify.
                    marker_edits.await?;
                    if let Some(flushed) = flushed {
                        flushed.await?;
                    }
                    if let Some(identities) = identities {
                        identities.await?;
                    }
                    snapshot.queue = commands.snapshot()?;
                    if let Some(file) = file {
                        file.commit(revision, &snapshot)?;
                    }
                    if let Some(writer) = listening {
                        // Keep the live voice if an earlier database write has
                        // failed and the listener chooses to keep Dekzer open.
                        writer.barrier()?;
                        commands.finish_listening()?;
                        writer.barrier()?;
                    }
                    anyhow::Ok(())
                })
                .await;
            if let Err(error) = result {
                let Ok(answer) = this.update_in(cx, |s, w, cx| {
                    if s.hidden_to_tray {
                        s.show_window(w, cx);
                    }
                    w.prompt(
                        PromptLevel::Warning,
                        "Dekzer could not save all changes.",
                        Some(&error.to_string()),
                        &["Keep open", "Quit without saving"],
                        cx,
                    )
                }) else {
                    return;
                };
                if answer.await != Ok(1) {
                    let _ = this.update(cx, |s, cx| {
                        s.quitting = false;
                        s.services.player.update(cx, |p, _| p.resume_marker_edits());
                        if s.save_dirty {
                            s.schedule_save(cx);
                        }
                    });
                    return;
                }
            }
            cx.background_spawn(async move { shutdown.shutdown() })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.system = None;
                cx.quit();
            });
        })
        .detach();
    }
    fn play_selected(&self, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        let t = browser.read(cx).table.read(cx);
        if let Some(ix) = t
            .selected_row()
            .or_else(|| (!t.delegate().is_empty()).then(|| t.delegate().first_track()))
        {
            browser
                .read(cx)
                .table
                .clone()
                .update(cx, |t, cx| t.delegate().play(ix, cx));
        }
    }
    fn sync_favorite(&self, cx: &mut Context<Self>) {
        let player = self.services.player.clone();
        let favorite = player
            .read(cx)
            .status
            .track
            .as_ref()
            .is_some_and(|t| self.services.catalog.read(cx).mark_of(t).liked);
        player.update(cx, |p, cx| p.set_favorite(favorite, cx));
    }
    fn play_pause(&self, cx: &mut App) {
        let p = self.services.player.read(cx);
        if p.status.track.is_none() && p.queue().upcoming().is_empty() {
            self.play_selected(cx);
        } else {
            self.services
                .player
                .update(cx, |p, cx| p.command(Command::Toggle, cx));
        }
    }
    /// The application menu in the leading corner: what belongs to the whole
    /// window rather than to one panel. Panels are shown from one submenu;
    /// layout recovery and the window's own lifetime follow.
    fn application_menu(&self, cx: &Context<Self>) -> AnyElement {
        let shell = cx.weak_entity();
        let tray = self.tray_available();
        let can_undo = self.undo.is_some();
        let can_reopen = !self.closed.is_empty();
        Button::new("application-menu")
            .ghost()
            .size(px(crate::theme::metrics().icon_button))
            .icon(
                Icon::new(IconName::Menu)
                    .size(px(crate::theme::size::ICON))
                    .text_color(materials(cx).text_muted),
            )
            .accessibility_label("Dekzer menu")
            .tooltip("Dekzer menu")
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, w, cx| {
                let panels = shell.clone();
                let output = shell.clone();
                let (reopen, undo, reset) = (shell.clone(), shell.clone(), shell.clone());
                let (hide, quit) = (shell.clone(), shell.clone());
                menu.min_w(px(248.))
                    .menu("Open Folder…", Box::new(OpenFolder))
                    .menu("Go to Folder or File…", Box::new(FocusLocation))
                    .menu("Add Music Folder to Library…", Box::new(AddMusicFolder))
                    .menu("New Playlist", Box::new(NewPlaylist))
                    .separator()
                    .menu("New Music Browser Tab", Box::new(NewBrowserTab))
                    .submenu("Panels", w, cx, move |menu, _, cx| {
                        panel_menu(&panels, menu, None, cx)
                    })
                    .item(
                        PopupMenuItem::new("Reopen Closed Panel")
                            .disabled(!can_reopen)
                            .on_click(move |_, w, cx| {
                                let _ = reopen.update(cx, |s, cx| s.reopen_closed(w, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Undo Layout Change")
                            .disabled(!can_undo)
                            .on_click(move |_, w, cx| {
                                let _ = undo.update(cx, |s, cx| s.undo_layout(w, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Restore Default Layout").on_click(move |_, w, cx| {
                            let _ = reset.update(cx, |s, cx| s.reset(None, w, cx));
                        }),
                    )
                    .separator()
                    .menu("Settings…", Box::new(OpenSettings))
                    .item(
                        PopupMenuItem::new("Audio Output…").on_click(move |_, w, cx| {
                            let _ = output.update(cx, |s, cx| {
                                s.open_settings(Some(crate::settings::Section::Audio), w, cx)
                            });
                        }),
                    )
                    .separator()
                    .item(PopupMenuItem::new("Hide to Tray").disabled(!tray).on_click(
                        move |_, w, cx| {
                            let _ = hide.update(cx, |s, cx| s.hide_to_tray(w, cx));
                        },
                    ))
                    .item(PopupMenuItem::new("Quit Dekzer").on_click(move |_, w, cx| {
                        let _ = quit.update(cx, |s, cx| s.quit(w, cx));
                    }))
            })
            .into_any_element()
    }
}

/// The panel picker: every other type this build provides. A single-instance
/// panel is checked while it is open, and choosing it shows it where it is;
/// any other choice adds an instance, in `region` when one is given and
/// otherwise where its type opens.
fn panel_menu(
    workspace: &WeakEntity<Shell>,
    mut menu: PopupMenu,
    region: Option<DockPlacement>,
    cx: &App,
) -> PopupMenu {
    // A Music Browser has its own command, New Music Browser Tab.
    for ty in panels::TYPES
        .iter()
        .copied()
        .filter(|t| t.key != panels::browser::TYPE.key)
    {
        let label = match ty.instances {
            Instances::Multiple => format!("New {}", ty.title),
            Instances::Single => ty.title.to_string(),
        };
        let open = ty.instances == Instances::Single
            && workspace
                .upgrade()
                .is_some_and(|w| w.read(cx).is_open(ty, cx));
        let workspace = workspace.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .when(ty == &panels::queue::QUEUE, |item| {
                    item.action(Box::new(ShowQueue))
                })
                .checked(open)
                .on_click(move |_, w, cx| {
                    let place = region.map(|region| Place::Region(region, None));
                    let _ = workspace.update(cx, |s, cx| s.open_panel(ty, place, w, cx));
                }),
        );
    }
    menu
}

/// A tab's menu: what applies to this panel instance. Arranging panels is
/// direct: drag a tab onto another group, or toward an edge to split.
fn tab_menu(
    pane: &Entity<Panel>,
    menu: PopupMenu,
    _: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let address = browser_of(pane, cx).and_then(|b| {
        let b = b.read(cx);
        crate::location::physical_address(&b.location, b.page.as_ref())
            .map(|p| p.display().to_string())
    });
    Panel::menu(pane, menu, cx)
        .when_some(address, |menu, path| {
            menu.item(
                PopupMenuItem::new("Copy Address").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                }),
            )
        })
        .separator()
        .item(Panel::close_item(pane, cx))
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::sync_window(window, cx);
        let full_results = self.search_visible && self.search.read(cx).full_results();
        let covered = full_results || self.settings.is_some();
        if self.dock_covered != covered {
            self.dock_covered = covered;
            self.sync_panel_display(cx);
        }
        let m = *materials(cx);
        let resizable =
            self.services.player.read(cx).timeline() == crate::player::Timeline::Waveform;
        let player_height = if resizable {
            self.player_height
        } else {
            crate::theme::metrics().transport
        };
        let minimum = self.dock.read(cx).min_size(cx);
        let dock = AnyView::from(self.dock.clone());
        // Cached drawing omits descendants from subsequent accessibility trees.
        let dock = if window.is_a11y_active() {
            dock.into_any_element()
        } else {
            dock.cached(StyleRefinement::default().size_full())
                .into_any_element()
        };
        v_flex()
            .key_context("Dekzer")
            .on_drop(cx.listener(
                |s, paths: &gpui::ExternalPaths, window, cx| match paths.paths() {
                    [path] => s.open_argument(path.clone(), window, cx),
                    _ => window.push_notification("Drop one file or folder to open it.", cx),
                },
            ))
            .track_focus(&self.focus)
            .size_full()
            .bg(if m.canvas.a < 1. {
                transparent_black()
            } else {
                m.canvas
            })
            .text_color(m.text)
            .text_size(px(crate::theme::size::text()))
            .on_action(cx.listener(|s, _: &OpenFolder, w, cx| {
                let browser = s.ensure_browser(w, cx);
                browser.update(cx, |b, cx| b.choose(w, cx))
            }))
            .on_action(cx.listener(|s, _: &GoBack, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.back(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &GoForward, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.forward(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &GoUp, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.up(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &PreviousDestination, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.step_sequence(None, false, w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &NextDestination, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.step_sequence(None, true, w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &PreviousRelease, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| {
                        b.step_sequence(Some(crate::browser::SequenceKind::Release), false, w, cx)
                    });
                }
            }))
            .on_action(cx.listener(|s, _: &NextRelease, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| {
                        b.step_sequence(Some(crate::browser::SequenceKind::Release), true, w, cx)
                    });
                }
            }))
            .on_action(cx.listener(|s, _: &Refresh, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.reload(w, cx))
                }
            }))
            .on_action(
                cx.listener(|s, _: &ToggleLeftDock, w, cx| {
                    s.toggle_dock(DockPlacement::Left, w, cx)
                }),
            )
            .on_action(cx.listener(|s, _: &ToggleRightDock, w, cx| {
                s.toggle_dock(DockPlacement::Right, w, cx)
            }))
            .on_action(cx.listener(|s, _: &FocusLocation, w, cx| {
                s.hide_suggestions(cx);
                s.ensure_browser(w, cx);
                s.reveal_active_browser(w, cx);
                let address = s
                    .browser(cx)
                    .and_then(|b| b.read(cx).address.as_ref()?.upgrade());
                if let Some(bar) = address {
                    bar.update(cx, |bar, cx| bar.edit(w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &SearchLibrary, w, cx| s.open_search(w, cx)))
            .on_action(cx.listener(|s, _: &FindTrack, w, cx| {
                s.open_filter(w, cx);
            }))
            .on_action(cx.listener(|s, _: &NewBrowserTab, w, cx| {
                let state = s
                    .browser(cx)
                    .map(|b| BrowserPane::new_tab_state(b.read(cx), cx));
                s.open_browser(None, state, None, w, cx);
            }))
            .on_action(cx.listener(|s, _: &SplitRight, w, cx| {
                if let Some(pane) = s.focused_pane(w, cx) {
                    s.split(&pane, gpui_kit::base::Placement::Right, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &SplitDown, w, cx| {
                if let Some(pane) = s.focused_pane(w, cx) {
                    s.split(&pane, gpui_kit::base::Placement::Bottom, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &CloseTab, w, cx| {
                if let Some(pane) = s.focused_pane(w, cx) {
                    s.close_pane(&pane, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &TogglePlaybackScope, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.set_perspective(!p.full_cd, cx))
            }))
            .on_action(cx.listener(|s, _: &PlayPause, _, cx| s.play_pause(cx)))
            .on_action(cx.listener(|s, _: &NextTrack, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.command(Command::Step(1), cx))
            }))
            .on_action(cx.listener(|s, _: &PreviousTrack, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.command(Command::Step(-1), cx))
            }))
            .on_action(cx.listener(|s, _: &ShowQueue, w, cx| {
                s.open_panel(&panels::queue::QUEUE, None, w, cx);
            }))
            .on_action(cx.listener(|s, _: &ToggleLike, _, cx| {
                let targets = s.targets(cx);
                s.services
                    .catalog
                    .update(cx, |c, cx| c.toggle_like(targets, cx));
            }))
            .on_action(cx.listener(|s, _: &RateOne, _, cx| s.rate(1, cx)))
            .on_action(cx.listener(|s, _: &RateTwo, _, cx| s.rate(2, cx)))
            .on_action(cx.listener(|s, _: &RateThree, _, cx| s.rate(3, cx)))
            .on_action(cx.listener(|s, _: &RateFour, _, cx| s.rate(4, cx)))
            .on_action(cx.listener(|s, _: &RateFive, _, cx| s.rate(5, cx)))
            .on_action(cx.listener(|s, _: &ClearRating, _, cx| s.rate(0, cx)))
            .on_action(cx.listener(|s, _: &ExtendUp, _, cx| s.extend_selection(-1, cx)))
            .on_action(cx.listener(|s, _: &ExtendDown, _, cx| s.extend_selection(1, cx)))
            .on_action(cx.listener(|s, _: &MovePlaylistUp, _, cx| s.move_selection(false, cx)))
            .on_action(cx.listener(|s, _: &MovePlaylistDown, _, cx| s.move_selection(true, cx)))
            .on_action(cx.listener(|s, _: &RemoveFromPlaylist, _, cx| {
                let Some(b) = s.browser(cx) else { return };
                let t = b.read(cx).table.read(cx);
                if let Targets::Keys(Scope::Playlist(p), entries) =
                    t.delegate().targets(None, t.selected_row())
                    && !entries.is_empty()
                {
                    s.services
                        .catalog
                        .update(cx, |c, cx| c.remove_entries(p, entries, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &NewPlaylist, _, cx| {
                s.services
                    .catalog
                    .update(cx, |c, cx| c.new_playlist(Targets::Tracks(vec![]), cx));
            }))
            .on_action(cx.listener(|s, _: &AddMusicFolder, w, cx| s.add_music_folder(w, cx)))
            .on_action(cx.listener(|s, _: &HideToTray, w, cx| s.hide_to_tray(w, cx)))
            .on_action(cx.listener(|s, _: &OpenSettings, w, cx| s.open_settings(None, w, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| s.quit(w, cx)))
            .on_action(cx.listener(|s, _: &PlaySelected, w, cx| {
                let Some(browser) = s.browser(cx) else { return };
                if browser.read(cx).listing_shelf() {
                    browser.update(cx, |b, cx| {
                        let ix = b.discs.read(cx).selected_row().unwrap_or(0);
                        b.show_disc(ix, w, cx);
                    });
                } else {
                    browser.update(cx, |b, cx| {
                        let t = b.table.read(cx);
                        b.activate(
                            t.delegate()
                                .cursor_row(t.selected_row())
                                .unwrap_or_else(|| t.delegate().first_track()),
                            w,
                            cx,
                        );
                    });
                }
            }))
            .on_drag_move(cx.listener(|s, e: &DragMoveEvent<PlayerResize>, w, cx| {
                let bottom = w.viewport_size().height;
                let height = f32::from(bottom - e.event.position.y).clamp(PLAYER_MIN, PLAYER_MAX);
                if (height - s.player_height).abs() >= 1. {
                    s.player_height = height;
                    s.schedule_save(cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("workspace-region")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .map(|area| {
                        if let Some(settings) = self.settings.clone() {
                            area.child(settings)
                        } else if full_results {
                            // Full results replace the workspace. Their top row is
                            // the caption, as the panes' headers are.
                            area.child(
                                v_flex()
                                    .size_full()
                                    .bg(m.canvas)
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(crate::theme::metrics().header))
                                            .flex_shrink_0()
                                            .bg(m.chrome)
                                            .window_control_area(WindowControlArea::Drag),
                                    )
                                    .child(div().flex_1().min_h_0().child(self.search.clone())),
                            )
                        } else {
                            area.child(
                                div()
                                    .id("workspace-viewport")
                                    .role(Role::Group)
                                    .aria_label("Workspace panels")
                                    .size_full()
                                    .overflow_scroll()
                                    .track_scroll(&self.dock_scroll)
                                    .child(
                                        div()
                                            .size_full()
                                            .min_w(minimum.width)
                                            .min_h(minimum.height)
                                            .child(dock),
                                    ),
                            )
                            .child(
                                div().absolute().inset_0().child(
                                    Scrollbar::new(&self.dock_scroll)
                                        .mode(ScrollbarMode::Always)
                                        .viewport_from_layout(),
                                ),
                            )
                        }
                    })
                    .child(self.leading_corner(cx))
                    .child(self.trailing_corner(window, cx))
                    .when(self.search_open && self.settings.is_none(), |area| {
                        area.child(self.search_field(window, cx))
                    }),
            )
            .child(
                div()
                    .id("player")
                    .h(px(player_height))
                    .flex_shrink_0()
                    .relative()
                    .border_t_1()
                    .border_color(m.line)
                    .child(self.services.player.clone())
                    .when(resizable, |player| {
                        // The top edge of the overview waveform's player
                        // resizes it.
                        player.child(
                            div()
                                .id("player-edge")
                                .absolute()
                                .top(px(-3.))
                                .left_0()
                                .right_0()
                                .h(px(6.))
                                .cursor_row_resize()
                                .on_drag(PlayerResize, |_, _, _, cx| cx.new(|_| PlayerResize)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{LAYOUT_VERSION, current_layout};
    use gpui_kit::component::dock::DockAreaState;

    #[test]
    fn only_a_layout_of_this_version_is_restored() {
        let layout = |version| DockAreaState {
            version,
            ..Default::default()
        };
        let shown = (false, false);
        assert!(current_layout(Some(layout(Some(LAYOUT_VERSION))), shown).is_some());
        // Version 3 kept its sidebars as center columns; they become docks.
        let converted = current_layout(Some(layout(Some(3))), shown);
        assert_eq!(converted.and_then(|l| l.version), Some(LAYOUT_VERSION));
        // Layouts of the fixed Sidebar, Recordings, Queue and Now Playing
        // panels were version 2; they give way to the default layout.
        assert!(current_layout(Some(layout(Some(2))), shown).is_none());
        assert!(current_layout(Some(layout(None)), shown).is_none());
        assert!(current_layout(None, shown).is_none());
    }
}
