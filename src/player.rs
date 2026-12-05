use crate::{
    analysis::{Analysis, Shape, Update},
    artwork,
    audio::{Command, Status, Transport},
    library::{DiscContext, clock},
    location::ActivateLocationControl,
    playback_indicator::{Playback, PlaybackIndicator},
    queue::{PlaylistOccurrence, Queue, Repeat},
    theme::materials,
    timeline::{Program, SECOND},
};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

mod camera;
pub(crate) mod cursor;
pub(crate) mod markers;
mod slider;
mod wave;
use crate::level_meter::LevelMeter;
pub(crate) use wave::WaveStrip;
pub(crate) use wave::WaveTrack;

/// The player's inset from the window edges, shared by the artwork and the
/// master section so both line up with the timeline's ends.
const EDGE: f32 = 16.;
/// The artwork's inset from the top and bottom of the controls row.
const ART_INSET: f32 = 12.;
/// The elapsed and total time either side of the timeline.
const CLOCK: f32 = 44.;
/// The volume slider's length.
const VOLUME: f32 = 96.;

/// How the player shows where playback is. Both seek the same position,
/// length and scope, by the same gesture, and switching interrupts nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timeline {
    /// A seek slider beneath the transport, which needs no waveform analysis.
    #[default]
    Slider,
    /// The recording's overview waveform the full width of the window.
    Waveform,
}

impl Timeline {
    pub const ALL: [Self; 2] = [Self::Slider, Self::Waveform];

    pub fn label(self) -> &'static str {
        match self {
            Self::Slider => "Seek Slider",
            Self::Waveform => "Overview Waveform",
        }
    }
}

/// The playback preferences the player owns.
pub fn preferences(player: &Entity<Player>, registry: &mut crate::settings::Registry) {
    use crate::settings::{Section, choice, switch};
    let (read, write) = (player.downgrade(), player.downgrade());
    let timeline = choice(
        "Show As",
        Timeline::ALL.map(|t| (t, t.label())),
        Timeline::default(),
        move |cx| read.upgrade().map_or_default(|p| p.read(cx).timeline),
        move |timeline, cx| {
            let _ = write.update(cx, |p, cx| p.set_timeline(timeline, cx));
        },
    )
    .description(
        "How the player shows where playback is. The overview waveform analyzes each recording it shows.",
    )
    .keywords(["seek", "slider", "waveform", "overview", "progress", "position"]);
    let (read, write) = (player.downgrade(), player.downgrade());
    let scope = switch(
        "Show the Whole CD",
        false,
        move |cx| read.upgrade().is_some_and(|p| p.read(cx).full_cd),
        move |full, cx| {
            let _ = write.update(cx, |p, cx| p.prefer_full_program(full, cx));
        },
    )
    .description(
        "For a track that belongs to a CD or another program, the timeline spans all of it. Alt+W switches while listening.",
    )
    .keywords(["scope", "full cd", "full recording", "album", "disc", "chapter"]);
    registry
        .add(Section::Playback, "Timeline", timeline)
        .add(Section::Playback, "Timeline", scope);
}

pub enum PlayerEvent {
    Locate(
        Arc<crate::library::Track>,
        DiscContext,
        crate::browser::Destination,
    ),
    ContinueCd(crate::queue::Entry),
    /// Show the playing release's artwork in an Artwork panel following
    /// playback, or in the full-window view.
    ShowArtwork {
        full_window: bool,
    },
    /// Add the playing recording to Favorites, or remove it.
    ToggleFavorite(Arc<crate::library::Track>),
    TrackChanged,
    Notice(String),
    PlaySelection,
    QueueChanged,
    OutputChanged,
    WaveChanged,
    WaveEvidence,
    /// The current program's personal marker snapshot was invalidated or published.
    MarkersChanged,
    /// Accepted cue writes or a cold cue activation started or settled.
    CueActivity,
    ShowCuePoints,
    EditCuePoint(
        Box<(
            markers::MarkerContext,
            crate::store::markers::ProjectedMarker,
        )>,
    ),
    /// Play state, position jumps or availability of Previous and Next.
    StateChanged,
    /// The timeline switched between the slider and the overview waveform.
    TimelineChanged,
}
impl EventEmitter<PlayerEvent> for Player {}

pub(crate) fn reveal_items(
    mut menu: PopupMenu,
    player: &Entity<Player>,
    track: &Arc<crate::library::Track>,
    context: DiscContext,
    occurrence: Option<PlaylistOccurrence>,
) -> PopupMenu {
    use crate::browser::Destination;
    let destinations = occurrence
        .map(|occurrence| (Destination::Playlist(occurrence), "Show in Playlist"))
        .into_iter()
        .chain([
            (Destination::Library, "Show in Library"),
            (Destination::Files, "Show in Files"),
        ]);
    for (destination, label) in destinations {
        let (player, track) = (player.clone(), track.clone());
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
            player.update(cx, |_, cx| {
                cx.emit(PlayerEvent::Locate(track.clone(), context, destination))
            });
        }));
    }
    menu
}

/// Ways to look at the playing release's artwork.
fn artwork_items(menu: PopupMenu, player: &Entity<Player>) -> PopupMenu {
    let show = |full_window: bool| {
        let player = player.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            player.update(cx, |_, cx| {
                cx.emit(PlayerEvent::ShowArtwork { full_window })
            });
        }
    };
    menu.item(PopupMenuItem::new("Show in Artwork Panel").on_click(show(false)))
        .item(PopupMenuItem::new("Show Artwork in Full Window").on_click(show(true)))
}

/// What the system media overlay and the tray describe.
#[derive(Clone, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Arc<Vec<u8>>>,
}

#[derive(Clone)]
struct LevelDrag;
impl Render for LevelDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct Player {
    pub spectra: crate::spectrum_worker::Hub,
    pub can_start: bool,
    pub play_request: crate::store::Ticket,
    transport: Rc<Transport>,
    /// The master output meter in the player's master section.
    output_meter: Entity<LevelMeter>,
    wave_strip: Entity<wave::WaveStrip>,
    markers: markers::Markers,
    pub status: Status,
    queue: Arc<Queue>,
    pub volume: f32,
    muted_from: Option<f32>,
    level_bounds: Rc<Cell<Bounds<Pixels>>>,
    panel_height: Rc<Cell<Option<Pixels>>>,
    camera: camera::Camera,
    scrub: Option<wave::StripSeek>,
    pending_seek: Option<wave::PendingSeek>,
    seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    source_info: artwork::MediaInfo,
    cover_ticket: crate::store::Ticket,
    cover_job: Option<Task<()>>,
    cover: Option<Arc<Image>>,
    cover_bytes: Option<Arc<Vec<u8>>>,
    pub full_cd: bool,
    timeline: Timeline,
    /// The Waveform panels on screen, which draw the overview evidence too.
    waveform_panels: HashSet<EntityId>,
    analysis: Analysis,
    generation: u64,
    view_trace: Rc<crate::diagnostics::ViewTrace>,
    program: Option<Arc<Program>>,
    segment: Option<usize>,
    shapes: Vec<Shape>,
    unavailable: Option<String>,
    waveform_scrub: Option<Arc<crate::audio::scrub::Gesture>>,
    visible: bool,
    drawn_position: f64,
    /// Whether the player waveform moves its playhead by itself.
    cursor_retained: Rc<Cell<bool>>,
    /// The reachable frames of the shown chapter, by what they depend on.
    #[allow(clippy::type_complexity)]
    navigable: std::cell::RefCell<
        Option<(
            (usize, usize, bool, u64, Option<usize>),
            std::ops::Range<usize>,
        )>,
    >,
    /// Whether the playing recording is a Favorite. The workspace keeps it
    /// current from the catalog.
    pub favorite: bool,
    /// The playing or paused glyph every surface that owns playback draws.
    indicator: Entity<PlaybackIndicator>,
}
impl Player {
    pub fn new(
        volume: f32,
        full_cd: bool,
        timeline: Timeline,
        transport: Rc<Transport>,
        motion: crate::panels::waveform::Motion,
        catalog: &Entity<crate::catalog::Catalog>,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx
            .try_global::<crate::musical_analysis::AnalysisHost>()
            .cloned();
        let output_meter = cx.new(|_| LevelMeter::new(transport.signal.clone()));
        let player = cx.entity();
        let cursor_retained = Rc::new(Cell::new(false));
        let retained = cursor_retained.clone();
        let indicator = cx.new(|_| PlaybackIndicator::new(motion.clone()));
        let wave_strip = cx.new(|cx| wave::WaveStrip::new(player, motion, retained, cx));
        let events = transport.changed.clone();
        cx.spawn(async move |this, cx| {
            while events.recv().await.is_ok() {
                if this
                    .update(cx, |p, cx| {
                        p.sync(cx);
                        #[cfg(windows)]
                        if p.visible && p.playback() == Some(Playback::Playing) {
                            PlaybackIndicator::pulse(&p.indicator, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (analysis, updates) = Analysis::new(host);
        let markers = markers::Markers::new(catalog, cx);
        cx.spawn(async move |this, cx| {
            while let Ok((generation, event)) = updates.recv().await {
                if this
                    .update(cx, |p, cx| p.wave_update(generation, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            can_start: false,
            spectra: crate::spectrum_worker::Hub::new(transport.signal.pcm()),
            play_request: transport.sender().play_request,
            transport,
            output_meter,
            wave_strip,
            markers,
            status: Status::default(),
            queue: Arc::default(),
            volume,
            muted_from: None,
            level_bounds: Default::default(),
            panel_height: Default::default(),
            camera: Default::default(),
            scrub: None,
            pending_seek: None,
            seek_bounds: Default::default(),
            source_info: Default::default(),
            cover_ticket: Default::default(),
            cover_job: None,
            cover: None,
            cover_bytes: None,
            full_cd,
            timeline,
            waveform_panels: HashSet::new(),
            analysis,
            generation: 0,
            view_trace: Default::default(),
            program: None,
            segment: None,
            shapes: vec![],
            unavailable: None,
            waveform_scrub: None,
            visible: true,
            drawn_position: 0.,
            cursor_retained,
            navigable: Default::default(),
            favorite: false,
            indicator,
        }
    }
    pub fn command(&mut self, c: Command, cx: &mut Context<Self>) {
        if matches!(c, Command::Toggle | Command::SetPlaying(true))
            && self.status.track.is_none()
            && self.queue.upcoming().is_empty()
        {
            cx.emit(PlayerEvent::PlaySelection);
        } else if let Err(e) = self.transport.send(c, self.status.entry) {
            self.status.error = Some(e.to_string());
            cx.notify();
        }
    }
    /// The volume to remember: muting is temporary.
    pub fn saved_volume(&self) -> f32 {
        self.muted_from.unwrap_or(self.volume)
    }
    pub fn queue(&self) -> &Arc<Queue> {
        &self.queue
    }
    /// What a surface that owns playback shows, if the transport owns one.
    pub fn playback(&self) -> Option<Playback> {
        Playback::of(&self.status)
    }
    pub fn playback_glyph(&self) -> Div {
        PlaybackIndicator::glyph(&self.indicator, crate::playback_indicator::SLOT)
    }
    pub(crate) fn playback_icon(&self) -> Div {
        PlaybackIndicator::glyph(&self.indicator, crate::playback_indicator::ICON_SLOT)
    }
    pub fn playing_entry(&self) -> Option<&crate::queue::Entry> {
        self.queue
            .current_entry()
            .filter(|e| Some(e.id) == self.status.entry)
    }
    /// A sender for control paths outside the window, such as media keys.
    pub fn sender(&self) -> crate::audio::Commands {
        self.transport.sender()
    }
    /// Hidden windows suppress position-only redraws while playback continues.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.sync_evidence_demand();
        if !visible {
            self.scrub = None;
            self.pending_seek = None;
            self.wave_strip.update(cx, |strip, _| strip.clear());
            #[cfg(windows)]
            self.indicator.update(cx, |indicator, _| indicator.hide());
        }
        self.transport.set_quiet(!visible);
        self.sync_meter(cx);
        if visible {
            self.sync(cx);
            if self.program.is_none() {
                self.request_wave();
            }
            cx.notify();
        }
    }
    pub fn set_favorite(&mut self, favorite: bool, cx: &mut Context<Self>) {
        if self.favorite != favorite {
            self.favorite = favorite;
            cx.notify();
        }
    }
    pub fn timeline(&self) -> Timeline {
        self.timeline
    }
    /// Whether the timeline spans a recording's whole program when it has
    /// one. Applies now where it can, and to later recordings otherwise.
    pub fn prefer_full_program(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.full_cd == full {
            return;
        }
        self.set_perspective(full, cx);
        if self.full_cd != full {
            self.full_cd = full;
            cx.notify();
        }
        cx.emit(PlayerEvent::StateChanged);
    }
    /// Shows the slider or the overview waveform. Playback, scope and any
    /// pending seek are unaffected; a drag in progress is let go.
    pub fn set_timeline(&mut self, timeline: Timeline, cx: &mut Context<Self>) {
        if self.timeline == timeline {
            return;
        }
        self.timeline = timeline;
        self.scrub = None;
        if timeline == Timeline::Slider {
            self.wave_strip.update(cx, |strip, _| strip.clear());
            self.cursor_retained.set(false);
        }
        self.sync_evidence_demand();
        cx.emit(PlayerEvent::TimelineChanged);
        cx.notify();
    }
    /// Whether anything on screen draws the overview evidence: the player's
    /// own waveform or a Waveform panel. Until then only the program is
    /// resolved, for the scope, cue points and seeking.
    fn wants_evidence(&self) -> bool {
        self.visible && (self.timeline == Timeline::Waveform || !self.waveform_panels.is_empty())
    }
    fn sync_evidence_demand(&self) {
        self.analysis.set_evidence_wanted(self.wants_evidence());
    }

    /// A Waveform panel came on screen or left it.
    pub(crate) fn set_waveform_presented(&mut self, panel: EntityId, presented: bool) {
        if presented {
            self.waveform_panels.insert(panel);
        } else {
            self.waveform_panels.remove(&panel);
        }
        self.sync_evidence_demand();
    }

    /// The meter samples on the transport's visible updates; a hidden
    /// window or paused playback releases its subscription.
    fn sync_meter(&self, cx: &mut Context<Self>) {
        let active = self.visible && self.status.output_advancing;
        self.output_meter.update(cx, |m, cx| m.sample(active, cx));
    }
    pub fn now_playing(&self) -> Option<NowPlaying> {
        let t = self.status.track.as_deref()?;
        let info = (t.disc.is_none()).then_some(&self.source_info);
        Some(NowPlaying {
            title: info
                .and_then(|i| i.title.clone())
                .unwrap_or_else(|| t.title.clone()),
            artist: info
                .and_then(|i| i.artist.clone())
                .unwrap_or_else(|| t.artist.clone()),
            album: info
                .and_then(|i| i.album.clone())
                .unwrap_or_else(|| t.album.clone()),
            cover: self.cover_bytes.clone(),
        })
    }

    pub(crate) fn refresh_cover(&mut self, cx: &mut Context<Self>) {
        self.load_cover(self.status.track.clone(), cx);
    }

    fn load_cover(&mut self, track: Option<Arc<crate::library::Track>>, cx: &mut Context<Self>) {
        let generation = self.cover_ticket.next();
        self.cover_job = None;
        self.cover = None;
        self.cover_bytes = None;
        let Some(track) = track else {
            return;
        };
        let ticket = self.cover_ticket.clone();
        self.cover_job = Some(cx.spawn(async move |this, cx| {
            let mut info = cx
                .background_spawn(async move {
                    artwork::for_track(&track, || ticket.is_current(generation)).await
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.cover_ticket.is_current(generation) {
                    let bytes = info.cover.take().map(Arc::new);
                    p.cover = bytes
                        .as_ref()
                        .map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b.to_vec())));
                    p.cover_bytes = bytes;
                    p.source_info = info;
                    cx.emit(PlayerEvent::TrackChanged);
                    cx.notify();
                }
            });
        }));
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (status, queue) = self.transport.state();
        let settled_seek = self
            .pending_seek
            .is_some_and(|seek| status.settled_preparation >= seek.ticket);
        if settled_seek {
            self.pending_seek = None;
        }
        let closed_scrub = self
            .waveform_scrub
            .as_ref()
            .is_some_and(|scrub| scrub.closed());
        if closed_scrub {
            self.waveform_scrub = None;
        }
        if status == self.status {
            if closed_scrub {
                cx.emit(PlayerEvent::WaveChanged);
            }
            return;
        }
        if status.scrub_error != self.status.scrub_error
            && let Some((_, message)) = &status.scrub_error
        {
            cx.emit(PlayerEvent::Notice(message.clone()));
        }
        if status.skipped != self.status.skipped
            && let Some((_, text)) = &status.skipped
        {
            cx.emit(PlayerEvent::Notice(text.clone()));
        }
        let old_context = self.playing_entry().map(|e| e.disc_context);
        let new_context = queue.current_entry().map(|e| e.disc_context);
        let context_changed = old_context != new_context
            && status.track.as_ref().is_some_and(|t| !t.has_disc_context());
        let queue_changed = status.queue_revision != self.status.queue_revision;
        let same_order = Arc::ptr_eq(&queue.entries, &self.queue.entries)
            && queue.shuffle == self.queue.shuffle
            && queue.repeat == self.queue.repeat;
        if queue_changed {
            self.queue = queue;
            cx.emit(PlayerEvent::QueueChanged);
        }
        let path = status.track.as_ref().map(|t| &t.source);
        fn sheet(track: &crate::library::Track) -> Option<&std::path::Path> {
            track.disc.as_ref().map(|d| d.sheet.as_path())
        }
        let owner_changed = path != self.status.track.as_ref().map(|t| &t.source)
            || self.status.track.as_deref().and_then(sheet)
                != status.track.as_deref().and_then(sheet);
        if owner_changed
            || self.status.source_object != status.source_object
            || self.status.source_revision != status.source_revision
        {
            self.source_info = Default::default();
            self.load_cover(status.track.clone(), cx);
        }
        let track_changed = context_changed
            || self.status.track.as_deref() != status.track.as_deref()
            || self.status.entry != status.entry
            || self.status.source_revision != status.source_revision
            || self.status.source_object != status.source_object;
        let state_changed = self.status.playback_state() != status.playback_state()
            || self.status.output_advancing != status.output_advancing
            || self.status.next != status.next
            || self.status.previous != status.previous
            || (self.status.position - status.position).abs() > 1.5;
        let position_only = !track_changed && {
            let mut a = self.status.clone();
            a.position = status.position;
            if a.output.phase == status.output.phase {
                a.output = status.output.clone();
            }
            if a.scrub.map(|position| position.id) == status.scrub.map(|position| position.id) {
                a.scrub = status.scrub;
            }
            a == status
        };
        let _transition =
            track_changed.then(|| crate::diagnostics::Timer::measure(|d| &d.transition_us));
        let identity_changed = self.status.playback_identity() != status.playback_identity();
        let wave_changed = closed_scrub
            || track_changed
            || queue_changed
            || identity_changed
            || self.status.scrub.map(|position| position.id)
                != status.scrub.map(|position| position.id)
            || self.status.playing != status.playing
            || self.status.output_advancing != status.output_advancing
            || (!status.playing && self.status.position != status.position);
        let shown = Playback::of(&status);
        let output_changed = self.status.output != status.output;
        let shown_changed = shown != self.playback();
        let previous_segment = self.segment;
        self.status = status;
        if output_changed {
            cx.emit(PlayerEvent::OutputChanged);
        }
        if shown_changed {
            self.indicator
                .update(cx, |indicator, cx| indicator.set(shown, cx));
        }
        if self.visible {
            self.sync_meter(cx);
        }
        if track_changed {
            self.segment = self
                .program
                .as_ref()
                .zip(self.status.track.as_ref())
                .and_then(|(p, t)| {
                    p.index(t).filter(|&i| {
                        !context_changed
                            && self
                                .status
                                .source_revision
                                .as_ref()
                                .is_none_or(|r| r == &p.segments[i].source.stamp)
                            && self
                                .status
                                .source_object
                                .is_none_or(|file| Some(file) == p.segments[i].source.object)
                    })
                });
            if let Some(i) = self.segment {
                // Metadata and queue binding can change on a verified seek. Only
                // a different displayed chapter changes Track camera coordinates.
                if !self.disc_view() && previous_segment != Some(i) {
                    self.rebase_camera();
                }
                self.analysis.focus(i);
                if let Some((program, track)) =
                    self.program.as_mut().zip(self.status.track.as_deref())
                    && crate::timeline::Program::bind_queue_recording(program, i, track)
                {
                    self.refresh_markers(cx);
                }
            } else {
                self.request_wave();
            }
            cx.emit(PlayerEvent::TrackChanged);
        }
        if identity_changed || track_changed || self.status.scrub.is_some() {
            self.reconcile_strip_seek(previous_segment, same_order, settled_seek);
        }
        if state_changed {
            cx.emit(PlayerEvent::StateChanged);
        }
        if wave_changed {
            cx.emit(PlayerEvent::WaveChanged);
        }
        // Redraw for position alone only when the clock turns over. The
        // player waveform moves its own playhead at the display's rate; only
        // where it cannot does position redraw whenever the playhead moves on
        // screen.
        let (shown_position, shown_duration) = self.wave_time();
        let redraw = !position_only || shown_position.floor() != self.drawn_position.floor() || {
            let width = f64::from(f32::from(self.seek_bounds.get().size.width)).max(1.);
            let moved = (shown_position - self.drawn_position).abs();
            !self.cursor_retained.get() && moved * width / shown_duration.max(1.) >= 0.75
        };
        if redraw && (self.visible || !position_only) {
            self.drawn_position = shown_position;
            cx.notify();
        }
    }
    fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.apply_volume(v.clamp(0., 1.), None, cx);
    }
    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.volume > 0. {
            self.apply_volume(0., Some(self.volume), cx);
        } else {
            self.apply_volume(self.muted_from.unwrap_or(0.65), None, cx);
        }
    }
    fn apply_volume(&mut self, volume: f32, muted_from: Option<f32>, cx: &mut Context<Self>) {
        match self
            .transport
            .send(Command::Volume(volume), self.status.entry)
        {
            Ok(()) => {
                self.volume = volume;
                self.muted_from = muted_from;
                cx.emit(PlayerEvent::StateChanged);
            }
            Err(e) => self.status.error = Some(e.to_string()),
        }
        cx.notify();
    }
    fn fraction_at(&self, x: Pixels, bounds: Bounds<Pixels>) -> f32 {
        let w = f32::from(bounds.size.width).max(1.);
        (f32::from(x - bounds.origin.x) / w).clamp(0., 1.)
    }
    fn key(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        enabled: bool,
        cmd: fn() -> Command,
        cx: &mut Context<Self>,
    ) -> Button {
        let m = materials(cx);
        let size = crate::theme::metrics().icon_button;
        Button::new(id)
            .ghost()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            .icon(Icon::default().path(glyph).size(px(18.)).text_color(m.text))
            .accessibility_label(label)
            .tooltip(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |p, _, _, cx| p.command(cmd(), cx)))
    }
    fn mode(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        on: bool,
        cmd: Command,
        cx: &mut Context<Self>,
    ) -> Button {
        let m = materials(cx);
        let cmd = Rc::new(Cell::new(Some(cmd)));
        let size = crate::theme::metrics().icon_button - 2.;
        Button::new(id)
            .ghost()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            .icon(Icon::new(icon).size(px(15.)).text_color(if on {
                m.accent
            } else {
                m.text_faint
            }))
            .accessibility_label(label)
            .tooltip(label)
            .on_click(cx.listener(move |p, _, _, cx| {
                if let Some(c) = cmd.take() {
                    p.command(c, cx)
                }
            }))
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = crate::diagnostics::Timer::measure(|d| &d.ui_us);
        crate::diagnostics::stage(crate::diagnostics::begin_stage(), "player_render", 0, 0);
        let m = *materials(cx);
        let metrics = *crate::theme::metrics();
        let slider = self.timeline == Timeline::Slider;
        if slider {
            // No strip draws a playhead of its own, so position redraws the
            // slider.
            self.cursor_retained.set(false);
        }
        let s = &self.status;
        let active = s.track.is_some();
        let compact = window.viewport_size().width < px(900.);
        let (position, duration) = self.wave_time();
        // While the timeline is held or a seek settles, the clock and the
        // slider show where playback is going.
        let shown = match self.scrub_fraction() {
            Some(fraction) => fraction,
            None if duration > 0. => (position / duration).clamp(0., 1.),
            None => 0.,
        };
        let elapsed = if self.scrub_fraction().is_some() {
            shown * duration
        } else {
            position
        };

        let art_size = metrics.transport - 2. * ART_INSET;
        let art = match &self.cover {
            Some(cover) => div()
                .size(px(art_size))
                .flex_shrink_0()
                .overflow_hidden()
                .rounded(px(crate::theme::size::radius()))
                .child(img(cover.clone()).size_full().object_fit(ObjectFit::Cover)),
            None => crate::artwork::absent_cover(art_size, crate::theme::size::radius(), cx),
        };

        use crate::browser::Destination;
        let disc_context = self
            .playing_entry()
            .map_or_default(|entry| entry.disc_context);
        let occurrence = self
            .playing_entry()
            .and_then(|entry| entry.playlist_occurrence);
        let playing_destination = Destination::Current(occurrence);
        let art = art
            .overflow_hidden()
            .id("playing-artwork")
            .group("playing-artwork")
            .relative()
            .when_some(s.track.clone(), |art, track| {
                let label = "Go to Playing Track";
                let keyboard_track = track.clone();
                // The artwork is the way back to the recording; the badge
                // says so when the pointer arrives.
                art.role(Role::Button)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(black().opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_center()
                            .invisible()
                            .group_hover("playing-artwork", |d| d.visible())
                            .child(
                                Icon::new(IconName::LocateFixed)
                                    .size(px(18.))
                                    .text_color(m.text),
                            ),
                    )
                    .aria_label(label)
                    .tab_index(0)
                    .key_context("LocationControl")
                    .focus_visible(|d| d.border_1().border_color(m.accent))
                    .cursor_pointer()
                    .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PlayerEvent::Locate(
                            track.clone(),
                            disc_context,
                            playing_destination,
                        ));
                    }))
                    .on_action(cx.listener(move |_, _: &ActivateLocationControl, _, cx| {
                        cx.emit(PlayerEvent::Locate(
                            keyboard_track.clone(),
                            disc_context,
                            playing_destination,
                        ));
                    }))
            });
        // The artwork's own menu: the way back to the recording, and ways to
        // look at the release's artwork.
        let art = match s.track.clone() {
            Some(track) => {
                let player = cx.entity();
                art.context_menu(move |menu, _, _| {
                    let locate = player.clone();
                    let track = track.clone();
                    let menu = menu
                        .item(PopupMenuItem::new("Go to Playing Track").on_click(
                            move |_, _, cx| {
                                locate.update(cx, |_, cx| {
                                    cx.emit(PlayerEvent::Locate(
                                        track.clone(),
                                        disc_context,
                                        playing_destination,
                                    ))
                                });
                            },
                        ))
                        .separator();
                    artwork_items(menu, &player)
                })
                .into_any_element()
            }
            None => art.into_any_element(),
        };
        let reveal_menu = s.track.clone().map(|track| {
            let player = cx.entity();
            let source = self.queue.source.clone();
            let entry = self
                .playing_entry()
                .filter(|entry| entry.disc_context.allows(&entry.track))
                .cloned();
            Button::new("now-playing-menu")
                .ghost()
                .xsmall()
                .icon(
                    Icon::new(IconName::Ellipsis)
                        .size(px(16.))
                        .text_color(m.text_faint),
                )
                .accessibility_label("Now Playing actions")
                .tooltip("Now Playing actions")
                .dropdown_menu(move |menu, _, cx| {
                    let menu = Player::marker_menu(&player, menu, None, cx);
                    let menu = menu.when_some(source.as_ref(), |menu, label| {
                        menu.item(PopupMenuItem::label(format!("Started from {label}")))
                            .separator()
                    });
                    let menu = reveal_items(menu, &player, &track, disc_context, occurrence)
                        .when_some(entry.clone(), |menu, entry| {
                            let player = player.clone();
                            menu.item(PopupMenuItem::new("Continue This CD").on_click(
                                move |_, _, cx| {
                                    player.update(cx, |_, cx| {
                                        cx.emit(PlayerEvent::ContinueCd(entry.clone()))
                                    });
                                },
                            ))
                        });
                    artwork_items(menu.separator(), &player)
                })
        });

        let now = self.now_playing();
        let title = now
            .as_ref()
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Nothing playing".into());
        let subtitle = s.error.clone().unwrap_or_else(|| match &now {
            Some(_)
                if s.playing
                    && !s.output_advancing
                    && matches!(
                        s.output.phase,
                        crate::audio::OutputPhase::Unavailable | crate::audio::OutputPhase::Failed
                    ) =>
            {
                "Waiting for audio output · Settings → Audio".into()
            }
            Some(_) if s.scrub.is_some() => "Scrubbing".into(),
            None => "Double-click a track to start listening".into(),
            Some(n) => {
                let parts: Vec<&str> = [n.artist.as_str(), n.album.as_str()]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect();
                if parts.is_empty() {
                    s.track.as_ref().map(|t| t.format()).unwrap_or_default()
                } else {
                    parts.join("  ·  ")
                }
            }
        });

        let play_will_pause = s.scrub.map_or(s.playing, |scrub| scrub.was_playing);
        let enabled = active || self.can_start;
        // One light disc with a dark glyph: the transport's only filled
        // control, monochrome like the rest of the window.
        let play_size = metrics.control + 6.;
        let play = div()
            .id("play-pause")
            .role(Role::Button)
            .aria_label(if play_will_pause { "Pause" } else { "Play" })
            .size(px(play_size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(m.text)
            .border_2()
            .border_color(transparent_black())
            .child(
                Icon::default()
                    .path(if play_will_pause {
                        crate::assets::PLAYBACK_PAUSE
                    } else {
                        crate::assets::PLAY_FILL
                    })
                    .size(px((play_size * 0.42).round()))
                    .text_color(m.transport)
                    // The triangle's weight sits left of its box.
                    .when(!play_will_pause, |icon| icon.ml(px(2.))),
            )
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(m.text.opacity(0.88)))
                    .active(|d| d.bg(m.text.opacity(0.72)))
                    .focusable()
                    .tab_stop(true)
                    .key_context("TransportControl")
                    .focus_visible(|d| d.border_color(m.focus_line()))
                    .on_click(cx.listener(|p, _, _, cx| p.command(Command::Toggle, cx)))
            })
            .when(!enabled, |d| {
                d.opacity(0.4)
                    .a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
            })
            .tooltip(|w, cx| Tooltip::new("Play or pause · Space").build(w, cx));

        // One control group: the inner keys sit close to the play button and
        // the quieter modes stand a little apart at either end.
        let transport = h_flex()
            .flex_shrink_0()
            .gap(px(2.))
            .items_center()
            .child(self.mode(
                "shuffle",
                IconName::Shuffle,
                if s.shuffle {
                    "Shuffle on"
                } else {
                    "Shuffle off"
                },
                s.shuffle,
                Command::Shuffle(!s.shuffle),
                cx,
            ))
            .child(div().w(px(if compact { 2. } else { 8. })))
            .child(self.key(
                "previous",
                crate::assets::SKIP_BACK_FILL,
                "Previous",
                s.previous,
                || Command::Step(-1),
                cx,
            ))
            .child(div().px(px(if compact { 2. } else { 8. })).child(play))
            .child(self.key(
                "next",
                crate::assets::SKIP_FORWARD_FILL,
                "Next",
                s.next,
                || Command::Step(1),
                cx,
            ))
            .child(div().w(px(if compact { 2. } else { 8. })))
            .child(self.mode(
                "repeat",
                if s.repeat == Repeat::One {
                    IconName::Repeat1
                } else {
                    IconName::Repeat
                },
                match s.repeat {
                    Repeat::Off => "Repeat off",
                    Repeat::All => "Repeat all",
                    Repeat::One => "Repeat one",
                },
                s.repeat != Repeat::Off,
                Command::Repeat(s.repeat.cycle()),
                cx,
            ));

        let muted = self.volume <= 0.;
        let volume = h_flex()
            .flex_shrink_0()
            .gap(px(6.))
            .items_center()
            .child(
                Button::new("mute")
                    .ghost()
                    .xsmall()
                    .icon(
                        Icon::new(if muted {
                            IconName::VolumeX
                        } else if self.volume < 0.5 {
                            IconName::Volume1
                        } else {
                            IconName::Volume2
                        })
                        .size(px(16.))
                        .text_color(m.text_muted),
                    )
                    .accessibility_label(if muted { "Unmute" } else { "Mute" })
                    .tooltip(if muted { "Unmute" } else { "Mute" })
                    .on_click(cx.listener(|p, _, _, cx| p.toggle_mute(cx))),
            )
            .child({
                let bounds = self.level_bounds.clone();
                let v = self.volume;
                div()
                    .id("volume")
                    .group("volume")
                    .role(Role::Slider)
                    .aria_label("Volume")
                    .aria_value(format!("{}%", (v * 100.).round()))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_1().border_color(m.focus_line()))
                    .relative()
                    .w(px(if compact { 54. } else { VOLUME }))
                    .h(px(slider::HIT))
                    .cursor_pointer()
                    .tooltip(move |w, cx| {
                        Tooltip::new(format!("Volume {}%", (v * 100.).round())).build(w, cx)
                    })
                    .child(
                        canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    // The seek slider's rail and thumb: one gesture, one look.
                    .child(slider::rail("volume", v, m.text_muted, false, &m))
                    .child(slider::thumb("volume", v, false, &m))
                    .on_key_down(cx.listener(|p, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        let volume = match event.keystroke.key.as_str() {
                            "left" | "down" => p.volume - 0.05,
                            "right" | "up" => p.volume + 0.05,
                            "home" => 0.,
                            "end" => 1.,
                            _ => return,
                        };
                        p.set_volume(volume, cx);
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|p, e: &MouseDownEvent, _, cx| {
                            let f = p.fraction_at(e.position.x, p.level_bounds.get());
                            p.set_volume(f, cx);
                        }),
                    )
                    .on_drag(LevelDrag, |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| LevelDrag)
                    })
                    .on_drag_move(cx.listener(|p, e: &DragMoveEvent<LevelDrag>, _, cx| {
                        let f = p.fraction_at(e.event.position.x, e.bounds);
                        p.set_volume(f, cx);
                    }))
                    .on_scroll(cx.listener(|p, e: &ScrollEvent, w, cx| {
                        // One wheel notch moves about 5%; touchpads move smoothly.
                        let dy = f32::from(e.delta.pixel_delta(w.line_height()).y);
                        let step = dy / (f32::from(w.line_height()) * 20.);
                        if step != 0. {
                            p.set_volume(p.volume + step, cx);
                        }
                    }))
            });

        // With nothing playing the clock keeps its place but shows nothing.
        let time = |t: f64, id: &'static str, label: &'static str| {
            let time = clock(t);
            div()
                .id(id)
                .role(Role::Label)
                .aria_value(format!("{label} {time}"))
                .flex_shrink_0()
                .w(px(CLOCK))
                .when(!active, |d| d.invisible())
                .text_size(px(crate::theme::size::text_small()))
                .font_features(crate::theme::number_features())
                .text_color(m.text_faint)
                .child(time)
        };

        let height = self.panel_height.clone();
        let player = cx.entity_id();
        // The dock can clip its 100px minimum panel in a shorter window.
        // Measure the visible slot independently of the player content.
        let measure = canvas(
            move |b, w, _| {
                let h = b.intersect(&w.content_mask().bounds).size.height;
                if h > px(0.) && height.replace(Some(h)) != Some(h) {
                    w.on_next_frame(move |_, cx| cx.notify(player));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let favorite = s.track.clone().map(|track| {
            let liked = self.favorite;
            let label = if liked {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            };
            Button::new("now-playing-favorite")
                .ghost()
                .xsmall()
                .icon(if liked {
                    Icon::default()
                        .path(crate::assets::HEART_FILL)
                        .size(px(16.))
                        .text_color(m.accent)
                } else {
                    Icon::new(IconName::Heart)
                        .size(px(16.))
                        .text_color(m.text_faint)
                })
                .accessibility_label(label)
                .toggled(liked)
                .tooltip(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(PlayerEvent::ToggleFavorite(track.clone()))
                }))
        });

        // The recording: artwork, title with its Favorite and actions, and
        // where it comes from.
        let identity = h_flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .gap(px(if compact { 6. } else { 14. }))
            .items_center()
            .child(art)
            .child(
                v_flex()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .items_center()
                            .child(
                                div()
                                    .id("now-playing-title")
                                    .role(Role::Label)
                                    .aria_value(title.clone())
                                    .min_w_0()
                                    .mr(px(4.))
                                    .truncate()
                                    .text_size(px(crate::theme::size::title()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(m.text)
                                    .child(title),
                            )
                            .children(favorite)
                            .children(reveal_menu),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(crate::theme::size::text_small()))
                            .text_color(if s.error.is_some() {
                                m.danger
                            } else {
                                m.text_muted
                            })
                            .child(subtitle),
                    ),
            );
        // The master section: what is heard and how loud. Scope belongs with
        // how the recording is heard, so its switch sits beside the volume.
        let master = h_flex()
            .flex_1()
            // Reserve the intrinsic width of the scope and volume controls.
            // Above that minimum, the side lanes share surplus space equally.
            .flex_basis(px(0.))
            .gap(px(if compact { 4. } else { 12. }))
            .items_center()
            .justify_end()
            .when(
                !slider && !compact && self.camera.view.span < 1. && !self.camera.following,
                |row| {
                    row.child(
                        Button::new("follow-overview")
                            .ghost()
                            .xsmall()
                            .label("Follow")
                            .key_context("PanelIconButton")
                            .accessibility_label("Follow playback in overview")
                            .tooltip("Recenter the overview on playback")
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.camera.following = true;
                                cx.notify();
                            })),
                    )
                },
            )
            .children(self.scope_toggle(&m, cx))
            .child(volume)
            .child(div().flex_shrink_0().child(self.output_meter.clone()));
        // The deck: the transport, with the timeline beneath it as a slider
        // or, when the overview waveform runs beneath the whole player,
        // framed by the elapsed time and the length.
        let deck = if slider {
            v_flex()
                .flex_shrink_0()
                .w(relative(0.4))
                .min_w(px(300.))
                .max_w(px(600.))
                .gap(px(2.))
                .items_center()
                .child(transport)
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            time(elapsed, "elapsed-time", "Elapsed")
                                .text_right()
                                .text_color(m.text_muted),
                        )
                        .child(self.seek_slider(shown, cx))
                        .child(time(duration, "total-time", "Duration")),
                )
                .into_any_element()
        } else {
            h_flex()
                .flex_shrink_0()
                .gap(px(10.))
                .items_center()
                .child(
                    time(elapsed, "elapsed-time", "Elapsed")
                        .text_right()
                        .text_color(m.text_muted),
                )
                .child(transport)
                .child(time(duration, "total-time", "Duration"))
                .into_any_element()
        };
        let controls = h_flex()
            .w_full()
            .h(px(metrics.transport))
            .flex_shrink_0()
            .px(px(EDGE))
            .gap(px(if compact { 6. } else { 16. }))
            .items_center()
            .child(identity)
            .child(deck)
            .child(master);
        if slider {
            return div()
                .id("player")
                .size_full()
                .bg(m.transport)
                .child(controls);
        }
        let strip = self.wave_strip.clone();
        let seek = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(if window.is_a11y_active() {
                strip.into_any_element()
            } else {
                strip
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            });
        // The waveform runs the full client width and takes the height the
        // player is given, anchoring the window's lower edge.
        let lane = div()
            .id("timeline-lane")
            .w_full()
            .flex_1()
            .min_h(px(22.))
            .flex()
            .bg(m.transport)
            .child(seek);
        let panel_height = self.panel_height.get().unwrap_or(px(100.));
        div()
            .id("player")
            .relative()
            .size_full()
            .bg(m.transport)
            .child(measure)
            .child(
                v_flex()
                    .w_full()
                    .h(panel_height)
                    .child(controls)
                    .child(lane),
            )
    }
}
