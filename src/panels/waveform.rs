//! The detail deck follows a physical source at a fixed center. Each instance
//! owns its zoom and may hold a separate position for inspection.
use super::{Home, Instances, Panel, PanelContent, PanelRequest, PanelType, Services};
use crate::{
    audio::{PlaybackIdentity, WaveSeekAnchor},
    overview::{self, Surface, Texture, Viewport},
    player::{Player, PlayerEvent, WaveTrack, markers::CueStyle},
    theme::materials,
    timeline::Source,
    waveform_detail::{Coverage, View},
};
use gpui_kit::{
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        menu::{ContextMenuExt, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Instant,
};
use waveform::analysis::DETAIL_SECONDS;
use waveform::{Role, TimeAxis};

#[cfg(all(windows, feature = "qualification"))]
mod zoom_journey;

mod scrub;
mod zoom;
use scrub::Press;

pub static TYPE: PanelType = PanelType {
    key: "dekzer.waveform",
    minimum_content: |_| size(256., 108.),
    title: "Waveform",
    instances: Instances::Multiple,
    home: Home::Main,
    build: |services, record, window, cx| {
        Rc::new(cx.new(|cx| Waveform::new(services, record.state(), window, cx)))
    },
};

/// Use the timing of this window's current native request. The scheduled
/// refresh slot removes immediate-mode wake jitter from the audio sample.
pub(crate) fn frame_time(now: Instant) -> Instant {
    #[cfg(windows)]
    if let Some(tick) = gpui_windows_gpu::frame_tick() {
        return tick.sample_at;
    }
    now
}

#[cfg(windows)]
fn signed_ns(a: Instant, b: Instant) -> i64 {
    a.saturating_duration_since(b).as_nanos() as i64
        - b.saturating_duration_since(a).as_nanos() as i64
}

/// All decks in the workspace, and the compact waveform's playhead, use one
/// native frame request. Motion updates textures the scene already
/// references. Layout owns bounds and hit testing.
#[derive(Clone, Default)]
pub(crate) struct Motion(Rc<RefCell<MotionState>>);

#[derive(Default)]
struct MotionState {
    panels: Vec<WeakEntity<Waveform>>,
    presented: Vec<WeakEntity<Waveform>>,
    spare: Vec<WeakEntity<Waveform>>,
    /// The compact waveform waiting for the next frame.
    strip: Option<WeakEntity<crate::player::WaveStrip>>,
    armed: bool,
}

impl Motion {
    fn set_presented(&self, panel: WeakEntity<Waveform>, presented: bool) {
        let mut state = self.0.borrow_mut();
        if presented {
            state.presented.push(panel);
        } else {
            state
                .presented
                .retain(|view| view.entity_id() != panel.entity_id());
            state
                .panels
                .retain(|view| view.entity_id() != panel.entity_id());
        }
    }

    fn follow_scrub(&self, owner: EntityId, window: &mut Window, cx: &App) {
        let presented = self.0.borrow().presented.clone();
        for panel in presented {
            if panel.entity_id() == owner
                || panel
                    .upgrade()
                    .is_some_and(|view| view.read(cx).position.inspecting.is_none())
            {
                self.request(panel, window);
            }
        }
    }

    fn request(&self, panel: WeakEntity<Waveform>, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        if !state
            .panels
            .iter()
            .any(|held| held.entity_id() == panel.entity_id())
        {
            state.panels.push(panel);
        }
        drop(state);
        self.request_frame(window);
    }

    /// Moves the compact waveform's playhead on the next frame, together
    /// with every deck that moves.
    pub(crate) fn request_strip(
        &self,
        strip: WeakEntity<crate::player::WaveStrip>,
        window: &mut Window,
    ) {
        self.0.borrow_mut().strip = Some(strip);
        self.request_frame(window);
    }

    /// Requests a retained presentation unless one is already pending.
    pub(crate) fn request_frame(&self, window: &mut Window) -> bool {
        let mut state = self.0.borrow_mut();
        if state.armed {
            return false;
        }
        state.armed = true;
        drop(state);
        let requested = crate::diagnostics::begin_stage();
        #[cfg(windows)]
        gpui_windows_gpu::present_retained_next_frame(window);
        let motion = self.clone();
        crate::diagnostics::stage(requested, "wave_request", 0, 0);
        window.on_next_frame(move |window, cx| {
            let (panels, strip) = {
                let mut state = motion.0.borrow_mut();
                state.armed = false;
                let spare = std::mem::take(&mut state.spare);
                (
                    std::mem::replace(&mut state.panels, spare),
                    state.strip.take(),
                )
            };
            let mut panels = panels;
            let woke = Instant::now();
            let now = frame_time(woke);
            let start = crate::diagnostics::begin_stage();
            let count = panels.len() as u64;
            crate::diagnostics::stage(requested, "wave_request_to_dispatch", count, 0);
            #[cfg(windows)]
            if let Some(tick) = gpui_windows_gpu::frame_tick() {
                crate::diagnostics::stage(
                    start,
                    "wave_frame_target",
                    signed_ns(tick.intended_at, woke) as u64,
                    tick.period.as_nanos() as u64,
                );
                crate::diagnostics::stage(
                    start,
                    "wave_frame_signal",
                    woke.saturating_duration_since(tick.at).as_nanos() as u64,
                    signed_ns(tick.sample_at, tick.at) as u64,
                );
            }
            for panel in panels.drain(..) {
                let _ = panel.update(cx, |deck, cx| {
                    let panel = cx.entity_id().as_u64();
                    if crate::diagnostics::with_panel(panel, || deck.animate(now, window, cx)) {
                        motion.request(cx.weak_entity(), window);
                    }
                });
            }
            motion.0.borrow_mut().spare = panels;
            if let Some(strip) = strip {
                let _ = strip.update(cx, |strip, cx| {
                    if strip.animate(now, window, cx) {
                        motion.request_strip(cx.weak_entity(), window);
                    }
                });
            }
            let lag = woke.saturating_duration_since(now).as_micros() as u64;
            crate::diagnostics::stage(start, "wave_frame", count, lag);
        });
        true
    }
}

#[derive(Clone, Copy, Default)]
struct Layout {
    axis: TimeAxis,
    bounds: Bounds<Pixels>,
    scale: f32,
}

impl Layout {
    fn time_length(self) -> f64 {
        let [time, _] = self
            .axis
            .dimensions([self.bounds.size.width, self.bounds.size.height]);
        f64::from(f32::from(time)).max(1.)
    }

    fn fraction(self, position: Point<Pixels>) -> f64 {
        let delta = position - self.bounds.origin;
        let size =
            [self.bounds.size.width, self.bounds.size.height].map(|p| f64::from(f32::from(p)));
        let [time, _] = self
            .axis
            .to_axes([delta.x, delta.y].map(|p| f64::from(f32::from(p))), size);
        (time / self.time_length()).clamp(0., 1.)
    }
}

struct Displayed {
    anchor: WaveSeekAnchor,
    generation: u64,
    navigable: std::ops::Range<usize>,
    overview: std::sync::Weak<waveform::EvidencePage>,
    viewport: Viewport,
    layout: Layout,
}

impl Displayed {
    fn new(track: WaveTrack, viewport: Viewport, layout: Layout) -> Option<Self> {
        Some(Self {
            anchor: track.seek?,
            generation: track.generation,
            navigable: track.navigable,
            overview: Arc::downgrade(&track.overview),
            viewport,
            layout,
        })
    }

    fn can_reuse(&self, track: &WaveTrack, viewport: Viewport) -> bool {
        self.viewport == viewport
            && self.generation == track.generation
            && track.seek.as_ref() == Some(&self.anchor)
            && self.navigable == track.navigable
            && self.overview.as_ptr() == Arc::as_ptr(&track.overview)
    }
}

struct DeckPosition {
    source: Option<Arc<Source>>,
    last: Option<(PlaybackIdentity, f64)>,
    zoom: zoom::Zoom,
    inspecting: Option<f64>,
    viewport: Viewport,
    velocity: waveform::planning::ViewVelocity,
}

impl Default for DeckPosition {
    fn default() -> Self {
        Self {
            source: None,
            last: None,
            zoom: zoom::Zoom::Seconds(8.),
            inspecting: None,
            viewport: Viewport::fit(0),
            velocity: Default::default(),
        }
    }
}

impl DeckPosition {
    fn inspection_playhead(
        &self,
        track: &WaveTrack,
        at: Instant,
        axis: TimeAxis,
    ) -> (Option<f64>, bool) {
        let presented = track.presented_frame(
            at,
            self.last
                .filter(|(id, _)| track.identity.continues(*id))
                .map(|(_, f)| f),
        );
        let position = (presented.frame - self.viewport.first) / self.viewport.span;
        let fraction = (0. ..=1.)
            .contains(&position)
            .then_some(if axis.reversed() {
                1. - position
            } else {
                position
            });
        (fraction, presented.advancing)
    }

    fn update(&mut self, track: &WaveTrack, at: Instant, grabbed: bool) -> bool {
        let source_changed = self.source.as_ref() != Some(&track.source);
        let occurrence_changed = self
            .last
            .is_some_and(|(previous, _)| !previous.same_occurrence(track.identity));
        if source_changed {
            self.source = Some(track.source.clone());
            self.last = None;
            self.velocity = Default::default();
        }
        let (frame, advancing, observed_frame) = if let Some(target) = track.scrub_frame {
            (target, false, target)
        } else {
            let previous = self
                .last
                .filter(|(identity, _)| track.identity.continues(*identity))
                .map(|(_, frame)| frame);
            let presented = track.presented_frame(at, previous);
            let (frame, sample) = (presented.frame, presented.sample);
            if let (Some(d), Some(sample)) = (crate::diagnostics::get(), sample) {
                d.wave_clock_age_us
                    .fetch_max(sample.observation_age_ns / 1000, Relaxed);
            }
            if let Some(sample) = sample {
                let start = crate::diagnostics::begin_stage();
                crate::diagnostics::stage(
                    start,
                    "wave_clock",
                    sample.phase_ns as u64,
                    sample.prediction_ns,
                );
                crate::diagnostics::stage(
                    start,
                    "wave_clock_position",
                    frame.to_bits(),
                    sample.observation_age_ns,
                );
            }
            self.last = Some((track.identity, frame));
            (
                frame,
                presented.advancing,
                sample.map_or(f64::NAN, |sample| sample.frame),
            )
        };
        if (source_changed || occurrence_changed) && self.inspecting.is_some() {
            self.inspecting = Some(frame);
        }
        let rate = f64::from(track.source.rate);
        self.viewport = Viewport::centered(
            if grabbed {
                frame
            } else {
                self.inspecting.unwrap_or(frame)
            },
            self.zoom
                .frames(track.source.rate)
                .clamp(32., DETAIL_SECONDS * rate),
        );
        self.velocity.observe(at, self.viewport.frame_at(0.5));
        if let Some(at) = crate::diagnostics::begin_stage() {
            crate::diagnostics::stage(
                Some(at),
                "wave_deck_position",
                self.viewport.frame_at(0.5).to_bits(),
                observed_frame.to_bits(),
            );
        }
        self.inspecting.is_none() && advancing
    }
}

/// The player saves only its time-axis preferences.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    vertical: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reverse_time_axis: bool,
}

impl Settings {
    fn axis(self) -> TimeAxis {
        match (self.vertical, self.reverse_time_axis) {
            (false, false) => TimeAxis::Right,
            (false, true) => TimeAxis::Left,
            (true, false) => TimeAxis::Down,
            (true, true) => TimeAxis::Up,
        }
    }
}

struct SettingsChanged;
impl EventEmitter<SettingsChanged> for Waveform {}

struct Waveform {
    settings: Settings,
    player: Entity<Player>,
    detail: View,
    motion: Motion,
    focus: FocusHandle,
    layout: Rc<Cell<Option<Layout>>>,
    displayed: Rc<RefCell<Option<Displayed>>>,
    cues: crate::player::markers::CueLayer,
    cue_hover: crate::player::markers::CueHover,
    inspection_locator: Rc<RefCell<crate::player::cursor::Locator>>,
    position: DeckPosition,
    coverage: Option<&'static str>,
    evidence_pending: bool,
    presented: bool,
    texture: Texture,
    input_at: Option<Instant>,
    zoom_label: Option<Task<()>>,
    #[cfg(all(windows, feature = "qualification"))]
    zoom_center: Rc<Cell<Option<Point<Pixels>>>>,
    zoom_focus: FocusHandle,
    zoom_editor: Option<Entity<zoom::InputState>>,
    press: Option<Press>,
}

impl Waveform {
    fn new(
        services: &Services,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(all(windows, feature = "qualification"))]
        zoom_journey::start(window, cx);
        cx.observe_window_activation(window, |panel, window, cx| {
            if !window.is_window_active() {
                panel.cancel_press(window, cx);
                if panel.zoom_editor.take().is_some() {
                    cx.notify();
                }
            }
        })
        .detach();
        cx.subscribe_in(
            &services.player,
            window,
            |panel, player, event, window, cx| {
                if matches!(event, PlayerEvent::WaveChanged) && panel.scrub_ended() {
                    panel.cancel_press(window, cx);
                }
                if panel.presented
                    && (matches!(
                        event,
                        PlayerEvent::WaveChanged | PlayerEvent::MarkersChanged
                    ) || (matches!(event, PlayerEvent::WaveEvidence)
                        && (!player.read(cx).status.playing
                            || panel.position.inspecting.is_some())))
                {
                    if let Some(d) = crate::diagnostics::get() {
                        d.wave_invalidations.fetch_add(1, Relaxed);
                    }
                    #[cfg(windows)]
                    if matches!(event, PlayerEvent::WaveEvidence)
                        && panel.displayed.borrow().is_some()
                        && !panel.texture.unavailable()
                        && !panel.texture.limited()
                    {
                        // A resident paused or inspected view can refine its
                        // evidence on the same presentation as pointer motion.
                        panel.evidence_pending = true;
                        panel.motion.request(cx.weak_entity(), window);
                        return;
                    }
                    cx.notify();
                }
            },
        )
        .detach();
        Self {
            settings,
            player: services.player.clone(),
            detail: services.player.read(cx).wave_view(),
            motion: services.wave_motion.clone(),
            focus: cx.focus_handle(),
            layout: Rc::default(),
            displayed: Rc::default(),
            cues: Default::default(),
            cue_hover: Default::default(),
            inspection_locator: Default::default(),
            position: DeckPosition::default(),
            coverage: None,
            evidence_pending: false,
            presented: false,
            texture: Default::default(),
            input_at: None,
            zoom_label: None,
            #[cfg(all(windows, feature = "qualification"))]
            zoom_center: Default::default(),
            zoom_focus: cx.focus_handle().tab_stop(true),
            zoom_editor: None,
            press: None,
        }
    }

    /// The playable source position under the pointer in the displayed deck.
    fn pointer_position(
        &self,
        pointer: Point<Pixels>,
        cx: &App,
    ) -> Option<crate::player::markers::Position> {
        let displayed = self.displayed.borrow();
        let shown = displayed.as_ref()?;
        let p = self.player.read(cx);
        let track = p.wave_track()?;
        if !shown.can_reuse(&track, self.position.viewport) {
            return None;
        }
        let frame = shown
            .viewport
            .frame_at(shown.layout.fraction(pointer))
            .round();
        if frame < 0. || !track.navigable.contains(&(frame as usize)) {
            return None;
        }
        p.marker_source_position(frame as usize)
    }

    fn cue_at(
        &self,
        pointer: Point<Pixels>,
        cx: &App,
    ) -> Option<crate::store::markers::ProjectedMarker> {
        let displayed = self.displayed.borrow();
        let shown = displayed.as_ref()?;
        let p = self.player.read(cx);
        if !shown.can_reuse(&p.wave_track()?, self.position.viewport) {
            return None;
        }
        let marks = p.marker_overlay(None)?;
        crate::player::markers::cue_at(
            marks.rows(),
            shown.layout.bounds,
            shown.layout.axis,
            CueStyle::Detail,
            pointer,
            |_, m| {
                (
                    (m.marker.frame as f64 - shown.viewport.first) / shown.viewport.span,
                    m.number,
                )
            },
        )
        .cloned()
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.press.is_some() {
            cx.stop_propagation();
            return;
        }
        let (Some(track), Some(layout)) = (self.player.read(cx).wave_track(), self.layout.get())
        else {
            return;
        };
        if !self.presented || layout.scale != window.scale_factor() {
            return;
        }
        let moving = self
            .position
            .update(&track, frame_time(Instant::now()), false);
        let input_at = crate::diagnostics::get().map(|_| Instant::now());
        let delta = e.delta.pixel_delta(px(40.));
        let (dx, dy) = (f64::from(f32::from(delta.x)), f64::from(f32::from(delta.y)));
        let state = &mut self.position;
        let followed = state.inspecting.is_none();
        let pan = e.modifiers.shift || dx.abs() > dy.abs();
        let reverse_pan = pan && layout.axis.reversed();
        let direction = if reverse_pan { -1. } else { 1. };
        let pointer = if followed {
            0.5
        } else {
            layout.fraction(e.position)
        };
        let max = (f64::from(track.source.rate) * DETAIL_SECONDS) as u64;
        let Ok(limits) = waveform::interaction::ZoomLimits::new(32, max) else {
            return;
        };
        let zoomed = limits.navigate(
            state.viewport,
            [dx * direction, dy * direction],
            e.modifiers.shift,
            pointer,
            layout.time_length(),
            track.source.frames,
            0.5,
        );
        if pan {
            state.inspecting = Some(zoomed.frame_at(0.5));
        } else if dy != 0. {
            if zoomed.span == state.viewport.span {
                cx.stop_propagation();
                return;
            }
            state.zoom = zoom::Zoom::frames_at(zoomed.span, track.source.rate);
            if state.inspecting.is_some() {
                state.inspecting = Some(zoomed.frame_at(0.5));
            }
            // A stationary deck needs its new readout on the same interaction.
            // During playback the texture moves on retained frames, so coalesce
            // label updates across fractional wheel events.
            if !moving {
                self.zoom_label.take();
                cx.notify();
            } else if self.zoom_label.is_none() {
                let panel = cx.weak_entity();
                self.zoom_label = Some(window.spawn(cx, async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(60))
                        .await;
                    let _ = panel.update(cx, |deck, cx| {
                        deck.zoom_label = None;
                        cx.notify();
                    });
                }));
            }
        }
        cx.stop_propagation();
        if followed && state.inspecting.is_some() {
            cx.notify();
        }
        self.input_at = input_at;
        self.motion.request(cx.weak_entity(), window);
    }

    /// What the deck draws: only the frames a playhead can reach, so audio
    /// of the source beyond them is never shown as if it played next. The
    /// surface's viewport counts from their start.
    /// The panel's waveform continues the panel's surface.
    fn surface(&self, track: &WaveTrack, cx: &App) -> Surface {
        let m = materials(cx);
        self.texture
            .set_background_opacity(if m.canvas.a < 1. { 0 } else { 255 });
        let reach = track.navigable.clone();
        let viewport = self.position.viewport;
        Surface {
            role: Role::Detail,
            rate: track.source.rate,
            viewport: waveform::Viewport {
                first: viewport.first - reach.start as f64,
                ..viewport
            },
            playable: reach,
            background: crate::theme::display_code(m.canvas),
            light: m.light,
            intensity: m.waveform_intensity,
            translucent: m.canvas.a < 1.,
        }
    }

    fn prepare(
        &self,
        track: &WaveTrack,
        surface: &Surface,
        view: Option<&waveform::View>,
    ) -> (overview::Evidence, Coverage) {
        // Evidence is read for the reachable frames only, counted from their
        // start, as the surface draws them.
        let reach = surface.playable.clone();
        let viewport = self.position.viewport;
        let mut evidence = overview::Evidence {
            overview: Some(track.overview.clone()),
            overview_start: track.range.start.saturating_sub(reach.start),
            ..Default::default()
        };
        let Some(view) = view else {
            self.detail.clear();
            return (evidence, Coverage::default());
        };
        let (true, Ok(rate)) = (
            track.source.available,
            waveform::SampleRate::new(track.source.rate),
        ) else {
            self.detail.clear();
            return (evidence, Coverage::default());
        };
        let preview = (!track.overview.facts().is_empty()).then(|| waveform::FrameRange {
            start: track.range.start as u64,
            end: (track.range.start + track.overview.frame_count()) as u64,
        });
        let loaded = self
            .detail
            .residency(track.generation, &track.source, preview, |latency| {
                waveform::planning::residency(
                    rate,
                    waveform::FrameRange {
                        start: reach.start as u64,
                        end: reach.end as u64,
                    },
                    view.required_range(),
                    viewport,
                    view.width as f64,
                    self.position.velocity,
                    latency,
                )
            });
        evidence.pages = loaded.pages;
        evidence.samples = loaded.samples;
        (evidence, loaded.coverage)
    }

    fn coverage(coverage: Coverage, available: bool) -> Option<&'static str> {
        if !available || coverage.unavailable > 0 {
            Some(if coverage.approximate > 0 {
                "Approximate · detail unavailable"
            } else {
                "Detail unavailable"
            })
        } else if coverage.deferred > 0 {
            Some(if coverage.approximate > 0 {
                "Approximate · detail limit reached"
            } else {
                "Detail limit reached"
            })
        } else if coverage.pending > 0 {
            Some(if coverage.approximate > 0 {
                REFINING
            } else {
                LOADING_DETAIL
            })
        } else {
            None
        }
    }

    fn release_surface(&mut self) {
        self.evidence_pending = false;
        self.cues.clear();
        self.detail.clear();
        self.texture.clear();
        *self.inspection_locator.borrow_mut() = Default::default();
        self.layout.set(None);
        self.displayed.borrow_mut().take();
        self.zoom_label = None;
        self.zoom_editor = None;
        self.input_at = None;
        self.press = None;
    }

    fn animate(&mut self, now: Instant, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.presented
            || window.visibility() != WindowVisibility::Visible
            || self.texture.unavailable()
            || self.texture.limited()
        {
            return false;
        }
        let (Some(track), Some(layout)) = (self.player.read(cx).wave_track(), self.layout.get())
        else {
            return false;
        };
        if layout.scale != window.scale_factor() {
            self.displayed.borrow_mut().take();
            cx.notify();
            return false;
        }
        let grabbed = self.grabbed();
        let moving = self.position.update(&track, now, grabbed);
        let refining = std::mem::take(&mut self.evidence_pending);
        if !refining
            && self.position.inspecting.is_some()
            && !grabbed
            && track.scrub_frame.is_none()
            && self
                .displayed
                .borrow()
                .as_ref()
                .is_some_and(|d| d.can_reuse(&track, self.position.viewport))
        {
            // The inspected evidence stays still; only the transport locator moves.
            let (fraction, advancing) = self.position.inspection_playhead(&track, now, layout.axis);
            #[cfg(windows)]
            if self.inspection_locator.borrow_mut().repaint(
                fraction,
                materials(cx).wave.cursor,
                window,
            ) {
                return advancing;
            }
            cx.notify();
            return false;
        }
        let start = crate::diagnostics::begin_stage();
        let surface = self.surface(&track, cx);
        let Some((bounds, projection)) =
            surface.target_on(layout.bounds, layout.scale, layout.axis)
        else {
            return false;
        };
        let view = projection.view;
        let marks = self.player.read(cx).marker_overlay(None);
        if self.cue_hover.active()
            && self
                .displayed
                .borrow()
                .as_ref()
                .is_none_or(|d| !d.can_reuse(&track, self.position.viewport))
        {
            cx.notify();
            return false;
        }
        crate::diagnostics::stage(start, "wave_projection", 0, 0);
        let start = crate::diagnostics::begin_stage();
        let (evidence, coverage) = self.prepare(&track, &surface, Some(&view));
        let status = Self::coverage(coverage, track.source.available);
        crate::diagnostics::stage(
            start,
            "wave_evidence_projection",
            coverage.exact as u64,
            coverage.pending as u64,
        );
        #[cfg(windows)]
        {
            let start = crate::diagnostics::begin_stage();
            let scrubbing = track.scrub_frame.is_some();
            let ready = self.cues.repaint(
                marks.as_ref(),
                CueStyle::Detail,
                projection,
                surface.viewport.first,
                window,
            ) && self.texture.repaint(
                window,
                cx,
                projection,
                &evidence,
                surface.viewport.first,
            );
            crate::diagnostics::stage(start, "wave_retained_submit", u64::from(ready), 0);
            if !ready {
                *self.displayed.borrow_mut() = None;
            } else {
                if let (Some(input), Some(d)) = (self.input_at.take(), crate::diagnostics::get()) {
                    d.wave_input_us
                        .fetch_max(input.elapsed().as_micros() as u64, Relaxed);
                }
                crate::diagnostics::stage(
                    crate::diagnostics::begin_stage(),
                    "wave_playhead",
                    self.position.viewport.frame_at(0.5).to_bits(),
                    self.position.viewport.span.to_bits(),
                );
                // The continuous device origin this retained draw shows.
                crate::diagnostics::stage(
                    crate::diagnostics::begin_stage(),
                    "wave_motion",
                    view.origin().to_bits(),
                    view.width as u64,
                );
                if scrubbing && (self.position.inspecting.is_none() || grabbed) {
                    crate::diagnostics::stage(
                        crate::diagnostics::begin_stage(),
                        "wave_scrub_draw",
                        self.position.viewport.frame_at(0.5).to_bits(),
                        cx.entity_id().as_u64(),
                    );
                }
                *self.displayed.borrow_mut() =
                    Displayed::new(track, self.position.viewport, Layout { bounds, ..layout });
            }
            if self.coverage != status || !ready {
                if scrubbing {
                    crate::diagnostics::stage(
                        crate::diagnostics::begin_stage(),
                        "wave_scrub_layout",
                        u64::from(ready),
                        0,
                    );
                }
                cx.notify();
            }
            moving && ready
        }
        #[cfg(not(windows))]
        {
            let _ = (bounds, view, evidence, status);
            cx.notify();
            moving
        }
    }
}

/// Detail on its way: shown as an indicator, named by its tooltip.
const LOADING_DETAIL: &str = "Loading detail";
const REFINING: &str = "Refining waveform";

impl Waveform {
    /// The display's status, a way back to following playback while the
    /// listener inspects, and the visible span, which edits as a zoom.
    fn header(
        &mut self,
        context: super::header::HeaderContext,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let material = *materials(cx);
        let track = self.player.read(cx).wave_track()?;
        let seconds = self.position.viewport.span / f64::from(track.source.rate);
        let title = zoom::scale_label(seconds);
        let status = if self.texture.unavailable() {
            Some("Waveform display unavailable")
        } else if self.texture.limited() {
            Some("Waveform display limit reached")
        } else {
            self.coverage
        };
        let inspecting = self.position.inspecting.is_some() && !self.grabbed();
        // Work in progress is an indicator; a limit or a failure keeps its words.
        let (notice, working) = match status {
            Some(status @ (LOADING_DETAIL | REFINING)) => (None, Some(status)),
            status => (status, None),
        };
        Some(
            super::header::controls()
                .child(match notice {
                    Some(status) => context.detail(status, &material),
                    None => context.space(),
                })
                .when(inspecting, |header| {
                    header.child(
                        Button::new("follow-waveform")
                            .ghost()
                            .xsmall()
                            .label("Follow playback")
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.position.inspecting = None;
                                cx.notify();
                            })),
                    )
                })
                .children(
                    working
                        .map(|label| crate::activity::Activity::running("waveform-detail", label)),
                )
                .child(self.zoom_control(title, cx)),
        )
    }
}

impl PanelContent for Entity<Waveform> {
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
        "Waveform".into()
    }
    fn header(
        &self,
        context: super::header::HeaderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.update(cx, |panel, cx| panel.header(context, cx))
            .map(IntoElement::into_any_element)
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).settings).unwrap_or_default()
    }
    fn watch(&self, cx: &mut Context<Panel>) -> Vec<Subscription> {
        vec![cx.subscribe(self, |_, _, _: &SettingsChanged, cx| {
            cx.emit(PanelRequest::Changed)
        })]
    }
    fn set_presented(&self, presented: bool, cx: &mut App) {
        self.update(cx, |panel, cx| {
            panel.presented = presented;
            panel.motion.set_presented(cx.weak_entity(), presented);
            // The player measures the overview this panel draws once it is
            // on screen.
            let id = cx.entity_id();
            panel
                .player
                .update(cx, |p, _| p.set_waveform_presented(id, presented));
            if !presented {
                panel.release_surface();
            }
            cx.notify();
        });
    }
}

impl Render for Waveform {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.evidence_pending = false;
        let material = *materials(cx);
        let layout = v_flex()
            .size_full()
            .bg(material.canvas)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && panel.cancel_press(window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }));
        let Some(track) = self.player.read(cx).wave_track() else {
            self.release_surface();
            return layout.child(
                div()
                    .p_3()
                    .text_color(material.text_muted)
                    .child("Play a recording to see its waveform."),
            );
        };
        let grabbed = self.grabbed();
        let moving = self
            .position
            .update(&track, frame_time(Instant::now()), grabbed);
        let active = self.presented && window.visibility() == WindowVisibility::Visible;
        let surface = self.surface(&track, cx);
        let shown = self.position.viewport;
        let axis = self.settings.axis();
        let target = self
            .layout
            .get()
            .filter(|_| active)
            .and_then(|layout| surface.target_on(layout.bounds, layout.scale, axis));
        let panel_id = cx.entity_id().as_u64();
        let (evidence, coverage) = crate::diagnostics::with_panel(panel_id, || {
            let start = crate::diagnostics::begin_stage();
            let (evidence, coverage) =
                self.prepare(&track, &surface, target.as_ref().map(|(_, p)| &p.view));
            crate::diagnostics::stage(
                start,
                "wave_scene",
                self.position.viewport.span.to_bits(),
                coverage.approximate as u64,
            );
            (evidence, coverage)
        });
        self.coverage = Self::coverage(coverage, track.source.available);
        let failed = self.texture.unavailable();
        let limited = self.texture.limited();
        if active && moving && !failed && !limited {
            self.motion.request(cx.weak_entity(), window);
        }
        let bounds = self.layout.clone();
        let displayed = self.displayed.clone();
        let panel = cx.weak_entity();
        let texture = self.texture.clone();
        let settings = self.settings;
        let menu_panel = cx.weak_entity();
        let markers = self.player.read(cx).marker_overlay(None);
        let cues = self.cues.clone();
        let input = self.input_at.take();
        let inspecting = self.position.inspecting.is_some() && !grabbed;
        let hover_label = self
            .cue_hover
            .active()
            .then(|| self.cue_at(window.mouse_position(), cx))
            .flatten()
            .and_then(|row| {
                self.cue_hover.label(
                    &row,
                    self.player.read(cx).cue_label(&row),
                    self.layout.get()?.bounds,
                    window.mouse_position(),
                    &material,
                )
            });
        let inspection_locator = self.inspection_locator.clone();
        let locator = if inspecting {
            let (fraction, advancing) =
                self.position
                    .inspection_playhead(&track, frame_time(Instant::now()), axis);
            if active && advancing {
                self.motion.request(cx.weak_entity(), window);
            }
            fraction
        } else {
            *inspection_locator.borrow_mut() = Default::default();
            Some(0.5)
        };
        layout.child(
            div()
                .id("waveform-viewport")
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .when(grabbed, |viewport| viewport.cursor_grabbing())
                .when(!grabbed, |viewport| viewport.cursor_grab())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, window, cx| {
                            if !active {
                                return;
                            }
                            Self::listen_for_scrub(&panel, window);
                            let _timer = crate::diagnostics::Timer::measure(|d| &d.paint_us);
                            if let Some(d) = crate::diagnostics::get() {
                                d.frames.fetch_add(1, Relaxed);
                            }
                            let scale = window.scale_factor();
                            let previous = bounds.replace(Some(Layout {
                                bounds: b,
                                scale,
                                axis,
                            }));
                            let Some((target, projection)) = surface.target_on(b, scale, axis)
                            else {
                                displayed.borrow_mut().take();
                                return;
                            };
                            let start = crate::diagnostics::begin_stage();
                            let view = projection.view;
                            let layout = Layout {
                                axis,
                                bounds: target,
                                scale,
                            };
                            let ready = crate::diagnostics::with_panel(panel_id, || {
                                #[cfg(windows)]
                                let ready = texture.paint(
                                    window,
                                    cx,
                                    target,
                                    projection,
                                    &evidence,
                                    surface.viewport.first,
                                );
                                cues.paint(
                                    markers.as_ref(),
                                    CueStyle::Detail,
                                    projection,
                                    surface.viewport.first,
                                    target,
                                    window,
                                    cx,
                                );
                                #[cfg(not(windows))]
                                let ready = {
                                    let _ = &texture;
                                    false
                                };
                                crate::diagnostics::stage(
                                    start,
                                    "wave_deck_paint",
                                    u64::from(ready),
                                    (scale * 96.).round() as u64,
                                );
                                if ready {
                                    crate::diagnostics::stage(
                                        start,
                                        "wave_scene_motion",
                                        view.origin().to_bits(),
                                        view.width as u64,
                                    );
                                    crate::diagnostics::stage(
                                        start,
                                        "wave_scene_playhead",
                                        shown.frame_at(0.5).to_bits(),
                                        shown.span.to_bits(),
                                    );
                                }
                                ready
                            });
                            *displayed.borrow_mut() = if ready {
                                Displayed::new(track, shown, layout)
                            } else {
                                None
                            };
                            if let (true, Some(d), Some(input)) =
                                (ready, crate::diagnostics::get(), input)
                            {
                                d.wave_input_us
                                    .fetch_max(input.elapsed().as_micros() as u64, Relaxed);
                            }
                            if previous.is_none_or(|p| {
                                p.bounds.size != b.size || p.scale != scale || p.axis != axis
                            }) || failed != texture.unavailable()
                                || limited != texture.limited()
                            {
                                window.on_next_frame(move |_, cx| {
                                    let _ = panel.update(cx, |deck, cx| {
                                        if deck.presented {
                                            cx.notify();
                                        }
                                    });
                                });
                            }
                        },
                    )
                    .size_full(),
                )
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            #[cfg(windows)]
                            if inspecting
                                && inspection_locator.borrow_mut().paint(
                                    bounds,
                                    axis.vertical(),
                                    true,
                                    locator,
                                    material.wave.cursor,
                                    w,
                                )
                            {
                                return;
                            }
                            if let Some(fraction) = locator {
                                crate::player::cursor::paint_locator(
                                    bounds,
                                    fraction,
                                    axis.vertical(),
                                    true,
                                    material.wave.cursor,
                                    w,
                                );
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .children(hover_label)
                .on_hover(cx.listener(|panel, inside: &bool, w, _| {
                    if !inside {
                        panel.cue_hover.update(None, w);
                    }
                }))
                .on_mouse_move(cx.listener(|panel, e: &MouseMoveEvent, w, cx| {
                    if panel.layout.get().is_some() {
                        let hit = if panel.press.is_some() {
                            None
                        } else {
                            panel.cue_at(e.position, cx)
                        };
                        panel
                            .cue_hover
                            .update(hit.as_ref().map(|row| row.marker.id), w);
                    }
                }))
                .on_scroll(cx.listener(|panel, e, window, cx| panel.wheel(e, window, cx)))
                .on_mouse_down(MouseButton::Left, cx.listener(Waveform::mouse_down))
                .context_menu(move |mut menu, window, cx| {
                    if let Some(panel) = menu_panel.upgrade() {
                        let player = panel.read(cx).player.clone();
                        if let Some(row) = panel.read(cx).cue_at(window.mouse_position(), cx) {
                            menu = Player::cue_context_menu(&player, menu, &row, window, cx);
                        }
                        let selected = panel.read(cx).pointer_position(window.mouse_position(), cx);
                        menu = Player::marker_menu(&player, menu, selected, cx).separator();
                    }
                    for (label, vertical, checked) in [
                        ("Vertical Time Axis", true, settings.vertical),
                        ("Reverse Time Axis", false, settings.reverse_time_axis),
                    ] {
                        let panel = menu_panel.clone();
                        menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                            move |_, window, cx| {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.cancel_press(window, cx);
                                    if vertical {
                                        panel.settings.vertical = !panel.settings.vertical;
                                    } else {
                                        panel.settings.reverse_time_axis =
                                            !panel.settings.reverse_time_axis;
                                    }
                                    panel.displayed.borrow_mut().take();
                                    panel.layout.set(None);
                                    cx.emit(SettingsChanged);
                                    cx.notify();
                                });
                            },
                        ));
                    }
                    menu
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn panel_orientation_roundtrips_and_registers_the_time_dimension() {
        use super::{Layout, TimeAxis};
        use gpui_kit::{Bounds, point, px, size};

        for (vertical, reverse, axis) in [
            (false, false, TimeAxis::Right),
            (true, false, TimeAxis::Down),
            (false, true, TimeAxis::Left),
            (true, true, TimeAxis::Up),
        ] {
            let settings = Settings {
                vertical,
                reverse_time_axis: reverse,
            };
            let decoded: Settings =
                serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
            assert_eq!(decoded.axis(), axis);
            let layout = Layout {
                axis,
                bounds: Bounds::new(point(px(10.), px(16.)), size(px(400.), px(200.))),
                scale: 1.5,
            };
            let [time, amplitude] = axis.dimensions([400., 200.]);
            let [x, y] = axis.to_surface([0.25 * time, 0.7 * amplitude], [400., 200.]);
            assert_eq!(layout.time_length(), time);
            assert_eq!(
                layout.fraction(layout.bounds.origin + point(px(x as f32), px(y as f32))),
                0.25
            );
        }
    }

    #[test]
    fn legacy_inspection_preferences_do_not_change_player_presentation() {
        let saved = serde_json::json!({
            "vertical": true, "reverseTimeAxis": true,
            "showSamplePoints": true, "showSampleRuler": true
        });
        let settings: Settings = serde_json::from_value(saved).unwrap();
        assert_eq!(settings.axis(), super::TimeAxis::Up);
        assert_eq!(
            serde_json::to_value(settings).unwrap(),
            serde_json::json!({"vertical": true, "reverseTimeAxis": true})
        );
        assert_eq!(
            serde_json::to_value(Settings::default()).unwrap(),
            serde_json::json!({})
        );
    }
}
