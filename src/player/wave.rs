use super::*;
use crate::audio::scrub::{End as ScrubEnd, Gesture};
use crate::audio::{PlaybackIdentity, Presentation, WaveSeekAnchor};
use crate::theme::Materials;
use crate::{
    overview::{StripFrame, StripSurface, Surface},
    timeline::{Overview, Source},
};
use gpui_kit::component::menu::ContextMenuExt;
use std::time::Instant;
use std::{cell::RefCell, collections::BTreeMap};
use waveform::{EvidencePage as Page, Role as WaveRole};

const UNAVAILABLE_POSITION: &str = "This waveform position is unavailable.";
const UNAVAILABLE_TRACK: &str = "This track is unavailable.";

#[derive(Clone, Copy)]
pub(super) struct PendingSeek {
    pub(super) ticket: u64,
    position: f64,
    series: u64,
}

pub(super) struct StripSeek {
    identity: PlaybackIdentity,
    preparation: u64,
    disc: bool,
    bounds: Bounds<Pixels>,
    preview: Option<f64>,
    camera: camera::Camera,
    #[cfg(windows)]
    capture: crate::pointer_capture::PointerCapture,
    scale: f32,
}

impl StripSeek {
    fn applies_to(&self, player: &Player) -> bool {
        player.status.playback_identity() == Some(self.identity)
            && player.transport.preparation_revision() == self.preparation
            && player.disc_view() == self.disc
            && player.seek_bounds.get() == self.bounds
    }

    fn has_capture(&self, window: &Window) -> bool {
        if self.scale != window.scale_factor() {
            return false;
        }
        #[cfg(windows)]
        return self.capture.has_capture_at(self.scale);
        #[cfg(not(windows))]
        true
    }

    fn fraction(&self, x: Pixels) -> f64 {
        let width = f64::from(f32::from(self.bounds.size.width)).max(1.);
        let offset = f64::from(f32::from(x)) - f64::from(f32::from(self.bounds.origin.x));
        self.camera.view.frame_at((offset / width).clamp(0., 1.))
    }
}

pub(crate) struct WaveTrack {
    pub generation: u64,
    pub source: Arc<Source>,
    pub range: std::ops::Range<usize>,
    pub overview: Arc<Page>,
    pub identity: PlaybackIdentity,
    pub seek: Option<WaveSeekAnchor>,
    /// Source frames the deck may seek to: the playing chapter for Track,
    /// every authored chapter continuing it in this source for Full CD.
    pub navigable: std::ops::Range<usize>,
    pub frame: usize,
    presentation: Option<Presentation>,
    pub playing: bool,
    pub scrub_frame: Option<f64>,
}

/// The source frame a playhead shows, and how it got there.
pub(crate) struct Presented {
    pub frame: f64,
    /// Whether playback moves it.
    pub advancing: bool,
    pub sample: Option<crate::audio::RendererPosition>,
}

impl WaveTrack {
    pub fn position(&self, at: Instant) -> Option<crate::audio::RendererPosition> {
        self.presentation.as_ref().map_or(
            Some(crate::audio::RendererPosition::held(self.frame as f64)),
            |clock| clock.position(at),
        )
    }

    /// The frame every playhead shows when `at` reaches the screen: the
    /// grabbed frame while the detailed waveform is held, otherwise the
    /// stabilized audio clock, which never moves back from `previous` (the
    /// frame this playhead last showed for this playback) while it advances.
    pub fn presented_frame(&self, at: Instant, previous: Option<f64>) -> Presented {
        if let Some(target) = self.scrub_frame {
            return Presented {
                frame: target,
                advancing: false,
                sample: None,
            };
        }
        let sample = self.position(at);
        let advancing = (self.playing && self.presentation.is_some())
            || sample.is_some_and(|position| position.advancing);
        let mut frame = sample.map_or_else(|| previous.unwrap_or(self.frame as f64), |p| p.frame);
        if let Some(previous) = previous
            && advancing
        {
            frame = frame.max(previous);
        }
        Presented {
            frame: frame.clamp(0., self.source.frames.saturating_sub(1) as f64),
            advancing,
            sample,
        }
    }
}

impl Player {
    /// A Full CD camera survives the natural transition to the next chapter.
    /// Binding the same Track to its verified reader also preserves its coordinates.
    pub(super) fn reconcile_strip_seek(
        &mut self,
        previous_segment: Option<usize>,
        same_order: bool,
        settled_seek: bool,
    ) {
        let Some(mut seek) = self.scrub.take() else {
            return;
        };
        let Some(identity) = self.status.playback_identity() else {
            return;
        };
        if self.status.scrub.is_some()
            || self.status.error.is_some()
            || seek.preparation != self.transport.preparation_revision()
            || seek.disc != self.disc_view()
            || (!seek.disc && previous_segment != self.segment)
        {
            return;
        }
        // A multi-file CD starts a new physical voice at the next authored
        // chapter. Full CD still uses the same immutable program coordinates.
        // Explicit transport edits advance the preparation ticket above.
        let next_chapter = seek.disc
            && same_order
            && previous_segment
                .zip(self.segment)
                .is_some_and(|(old, new)| old.checked_add(1) == Some(new));
        if identity == seek.identity
            || settled_seek
            || next_chapter
            || (identity.continues(seek.identity)
                && (identity.same_queue_occurrence(seek.identity) || (seek.disc && same_order)))
        {
            seek.identity = identity;
            self.scrub = Some(seek);
        }
    }

    pub(crate) fn wave_view(&self) -> crate::waveform_detail::View {
        self.analysis.view()
    }

    pub(crate) fn wave_track(&self) -> Option<WaveTrack> {
        let index = self.segment?;
        let program = self.program.as_ref()?;
        let segment = program.segments.get(index)?;
        let identity = self.status.playback_identity()?;
        let seek =
            (segment.track.disc.is_none() || program.sheet.is_some()).then(|| WaveSeekAnchor {
                identity,
                source: segment.source.clone(),
                playable: segment.frames.clone(),
                sheet: program.sheet.clone(),
            });
        Some(WaveTrack {
            generation: self.generation,
            source: segment.source.clone(),
            range: segment.frames.clone(),
            overview: self.shapes.get(index)?.track.clone(),
            identity,
            seek,
            navigable: self.navigable(program, index),
            frame: segment.elapsed_frame(self.status.position),
            // A parked renderer can retain its clock through a disconnect.
            // Expose the transport's held frame until a route is attached.
            presentation: self
                .status
                .output
                .active
                .as_ref()
                .and(self.status.presentation.as_ref())
                .cloned(),
            playing: self.status.playing,
            scrub_frame: self
                .waveform_scrub
                .as_ref()
                .filter(|gesture| !gesture.closed() && gesture.anchor.identity == identity)
                .and_then(|gesture| gesture.frame().or_else(|| gesture.held())),
        })
    }

    /// The source frames a playhead can reach from chapter `index` without
    /// leaving its source: in Full CD the authored chapters that continue it,
    /// whatever the queue holds; in Track the chapters the queue plays on
    /// from it without a gap, before and after. The detailed waveform draws,
    /// scrubs and seeks within exactly these frames, and the transport
    /// checks a gesture against the same rule, so audio a playhead cannot
    /// reach is never shown as continuation.
    fn navigable(&self, p: &Program, index: usize) -> std::ops::Range<usize> {
        let segment = &p.segments[index];
        let key = (
            std::ptr::from_ref(p) as usize,
            index,
            self.disc_view(),
            self.queue.revision,
            self.queue.current,
        );
        if let Some((cached, frames)) = &*self.navigable.borrow()
            && *cached == key
        {
            return frames.clone();
        }
        let run = match self.program_tracks() {
            Some(program) => crate::audio::program_run(&program, &segment.source, &segment.frames),
            None => crate::audio::scrub_run(&self.queue, &segment.source),
        };
        let frames = run
            .map(|(_, frames)| frames)
            .filter(|frames| {
                frames.start <= segment.frames.start && segment.frames.end <= frames.end
            })
            .unwrap_or_else(|| segment.frames.clone());
        *self.navigable.borrow_mut() = Some((key, frames.clone()));
        frames
    }

    fn program_tracks(&self) -> Option<crate::library::TrackList> {
        let p = self.program.as_ref().filter(|_| self.disc_view())?;
        Some(p.segments.iter().map(|s| s.track.clone()).collect())
    }

    pub(crate) fn waveform_grabbed(&self) -> bool {
        self.waveform_scrub
            .as_ref()
            .is_some_and(|gesture| !gesture.closed())
    }

    pub(crate) fn begin_waveform_scrub(
        &mut self,
        anchor: WaveSeekAnchor,
        origin: f64,
        was_playing: bool,
        cx: &mut Context<Self>,
    ) -> Option<Arc<Gesture>> {
        if self.waveform_grabbed()
            || self.status.playing != was_playing
            || self.wave_track().and_then(|track| track.seek).as_ref() != Some(&anchor)
        {
            return None;
        }
        // Full CD navigates the authored program; Track keeps the contiguous
        // queue sequence: the frames the waveform shows.
        let program = self.program_tracks();
        let bounds = self.wave_track()?.navigable;
        let gesture = Gesture::new(
            self.transport.sender().scrub_control,
            anchor,
            origin,
            was_playing,
            bounds,
        );
        let gesture = Arc::new(match program {
            Some(program) => gesture.within_program(program),
            None => gesture,
        });
        match self
            .transport
            .send(Command::BeginWaveScrub(gesture.clone()), self.status.entry)
        {
            Ok(()) => {
                self.waveform_scrub = Some(gesture.clone());
                cx.emit(PlayerEvent::WaveChanged);
            }
            Err(error) => {
                cx.emit(PlayerEvent::Notice(error.to_string()));
                return None;
            }
        }
        Some(gesture)
    }

    pub(super) fn request_wave(&mut self) {
        self.markers.reset();
        if let Some(gesture) = self.waveform_scrub.take() {
            gesture.finish(ScrubEnd::Cancel);
        }
        self.program = None;
        self.segment = None;
        self.shapes.clear();
        self.unavailable = None;
        self.scrub = None;
        self.pending_seek = None;
        self.rebase_camera();
        self.generation = 0;
        self.view_trace
            .request
            .set(crate::diagnostics::get().map(|_| std::time::Instant::now()));
        self.view_trace.first_paint.set(None);
        if let Some(entry) = self.playing_entry() {
            self.generation = self.analysis.request(
                entry.track.clone(),
                entry.disc_context,
                self.wants_evidence(),
            );
        } else {
            self.analysis.cancel();
        }
    }
    pub(super) fn wave_update(&mut self, generation: u64, event: Update, cx: &mut Context<Self>) {
        if self.generation != generation {
            return;
        }
        let structural = matches!(
            event,
            Update::Program(_) | Update::Changed | Update::Failed(_)
        );
        match event {
            Update::Program(mut p) => {
                self.segment = self.status.track.as_ref().and_then(|t| p.index(t));
                if let Some((i, track)) = self.segment.zip(self.status.track.as_deref()) {
                    Program::bind_queue_recording(&mut p, i, track);
                    if self
                        .status
                        .source_revision
                        .as_ref()
                        .is_some_and(|r| r != &p.segments[i].source.stamp)
                        || self
                            .status
                            .source_object
                            .is_some_and(|r| Some(r) != p.segments[i].source.object)
                    {
                        self.segment = None;
                        self.generation = 0;
                        self.analysis.cancel();
                        self.unavailable = Some("Media source changed since playback began".into());
                        cx.emit(PlayerEvent::WaveChanged);
                        cx.notify();
                        return;
                    }
                    self.analysis.focus(i);
                }
                self.shapes = vec![Shape::default(); p.segments.len()];
                self.program = Some(p);
                self.rebase_camera();
                self.refresh_markers(cx);
            }
            Update::Wave(i, shape) => {
                if let Some(slot) = self.shapes.get_mut(i) {
                    *slot = shape;
                    if let Some(d) = crate::diagnostics::get() {
                        if self.segment == Some(i)
                            && let Some(start) = self.view_trace.request.take()
                        {
                            d.first_data
                                .fetch_max(start.elapsed().as_micros() as u64, Ordering::Relaxed);
                            self.view_trace.first_paint.set(Some(start));
                        }
                        let bytes = self.shapes.iter().map(|s| s.track.bytes()).sum::<usize>();
                        d.geometry_bytes.fetch_max(bytes as u64, Ordering::Relaxed);
                    }
                }
            }
            Update::Failed(e) => self.unavailable = Some(e),
            Update::Changed => self.request_wave(),
            Update::Detail => {
                if self.visible {
                    if self.timeline == Timeline::Waveform && self.camera.view.span < 1. {
                        App::notify(cx, self.wave_strip.entity_id());
                    }
                    cx.emit(PlayerEvent::WaveEvidence);
                }
                return;
            }
        }
        if self.visible {
            cx.emit(if structural {
                PlayerEvent::WaveChanged
            } else {
                PlayerEvent::WaveEvidence
            });
            if structural {
                cx.notify();
            } else if self.timeline == Timeline::Waveform {
                App::notify(cx, self.wave_strip.entity_id());
            }
        }
    }
    pub(super) fn overview(&self) -> Option<Overview> {
        self.status
            .track
            .as_ref()
            .and_then(|t| Overview::for_track(t, self.program.as_deref()))
    }
    fn full_cd_available(&self) -> bool {
        self.overview().is_some_and(|overview| overview.enabled)
    }
    pub(super) fn disc_view(&self) -> bool {
        self.full_cd && self.segment.is_some() && self.full_cd_available()
    }
    pub(crate) fn set_perspective(&mut self, full_cd: bool, cx: &mut Context<Self>) {
        if self.full_cd == full_cd || !self.full_cd_available() {
            return;
        }
        let _timer = crate::diagnostics::Timer::measure(|d| &d.switch_us);
        if let Some(d) = crate::diagnostics::get() {
            self.view_trace
                .switch
                .set(Some((std::time::Instant::now(), full_cd)));
            d.entry
                .store(self.status.entry.unwrap_or(0), Ordering::Relaxed);
            d.chapter_ms
                .store((self.status.position * 1000.) as u64, Ordering::Relaxed);
            if let Some((p, i)) = self.program.as_ref().zip(self.segment) {
                let seg = &p.segments[i];
                d.disc_ms.store(
                    seg.at(seg.elapsed_frame(self.status.position)) / 1_000_000,
                    Ordering::Relaxed,
                );
            }
            d.changes.fetch_add(1, Ordering::Relaxed);
        }
        self.full_cd = full_cd;
        self.rebase_camera();
        self.markers.invalidate_actions();
        cx.emit(PlayerEvent::WaveChanged);
        self.scrub = None;
        self.pending_seek = None;
        cx.notify();
    }
    fn scope_frames(&self) -> Option<usize> {
        let program = self.program.as_ref()?;
        let segment = &program.segments[self.segment?];
        Some(if self.disc_view() {
            (program.duration as f64 * f64::from(segment.source.rate) / SECOND as f64).round()
                as usize
        } else {
            segment.frames.len()
        })
    }

    pub(super) fn rebase_camera(&mut self) {
        let (position, duration) = self.wave_time();
        self.camera.rebase(self.scope_frames(), duration, position);
    }

    pub(super) fn wave_time(&self) -> (f64, f64) {
        let Some((p, (i, frame))) = self.program.as_ref().zip(self.visible_wave_segment()) else {
            return (self.status.position, self.status.duration);
        };
        let s = &p.segments[i];
        let ns = s.at(frame.unwrap_or_else(|| s.elapsed_frame(self.status.position)));
        if self.disc_view() {
            (ns as f64 / SECOND as f64, p.duration as f64 / SECOND as f64)
        } else {
            (
                (ns - s.time.start) as f64 / SECOND as f64,
                (s.time.end - s.time.start) as f64 / SECOND as f64,
            )
        }
    }
    pub(super) fn scrub_fraction(&self) -> Option<f64> {
        match &self.scrub {
            Some(seek) => seek.preview,
            None => self.pending_seek.map(|seek| seek.position),
        }
    }

    fn visible_wave_segment(&self) -> Option<(usize, Option<usize>)> {
        let active = self.segment?;
        if let Some(position) = self.status.scrub {
            let program = self.program.as_ref()?;
            let source = &program.segments[active].source;
            let frame = position.frame.floor() as usize;
            if let Some(index) = program
                .segments
                .iter()
                .position(|segment| segment.source == *source && segment.frames.contains(&frame))
            {
                return Some((index, Some(frame)));
            }
        }
        Some((active, None))
    }

    fn target_in(&self, fraction: f64, disc: bool) -> Result<Command, &'static str> {
        let Some((p, active)) = self.program.as_ref().zip(self.segment) else {
            return Ok(Command::Seek(fraction));
        };
        let (i, frame) =
            Self::locate_fraction(p, active, fraction, disc).ok_or(UNAVAILABLE_POSITION)?;
        self.target_frame(p, i, frame).map(Command::SeekProgram)
    }

    fn locate_fraction(
        p: &Program,
        active: usize,
        fraction: f64,
        disc: bool,
    ) -> Option<(usize, usize)> {
        let seg = &p.segments[active];
        let range = if disc {
            0..p.duration
        } else {
            seg.time.clone()
        };
        let length = range.end - range.start;
        // Keep the click in f64 and round once to timeline nanoseconds. A
        // boundary pixel belongs to the chapter which starts there.
        let time = range.start + ((fraction * length as f64).round() as u64).min(length - 1);
        p.locate(time)
    }

    /// A seek to `frame` of chapter `i`, anywhere in the authored program.
    /// The transport decides which queue occurrence it activates.
    pub(super) fn target_frame(
        &self,
        p: &Program,
        i: usize,
        frame: usize,
    ) -> Result<Box<crate::audio::ProgramSeek>, &'static str> {
        let seg = p.segments.get(i).ok_or(UNAVAILABLE_POSITION)?;
        if !seg.frames.contains(&frame) {
            return Err(UNAVAILABLE_POSITION);
        }
        if !seg.source.available {
            return Err(UNAVAILABLE_TRACK);
        }
        let origin = self.status.entry.ok_or(UNAVAILABLE_POSITION)?;
        Ok(Box::new(crate::audio::ProgramSeek {
            overview_series: None,
            marker: None,
            origin,
            program: p.segments.iter().map(|s| s.track.clone()).collect(),
            chapter: i,
            source_revision: seg.source.stamp.clone(),
            sheet_revision: p.sheet.as_ref().map(|(_, s)| s.stamp.clone()),
            seconds: (frame - seg.frames.start) as f64 / f64::from(seg.source.rate),
            duration: seg.frames.len() as f64 / f64::from(seg.source.rate),
        }))
    }
    fn move_scrub(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut seek) = self.scrub.take() else {
            return;
        };
        #[cfg(windows)]
        let first = seek.preview.is_none();
        if seek.applies_to(self) && seek.has_capture(window) {
            let fraction = seek.fraction(x);
            crate::diagnostics::stage(
                crate::diagnostics::begin_stage(),
                "wave_overview_input",
                seek.camera.screen(fraction).to_bits(),
                0,
            );
            // Only project against resident metadata while held. The release
            // constructs and verifies one command at its own exact coordinate.
            let available = self
                .program
                .as_ref()
                .zip(self.segment)
                .is_none_or(|(program, i)| {
                    Self::locate_fraction(program, i, fraction, seek.disc)
                        .is_some_and(|(chapter, _)| program.segments[chapter].source.available)
                });
            seek.preview = available.then_some(fraction);
            #[cfg(windows)]
            if first
                && self.timeline == Timeline::Waveform
                && let Some(fraction) = seek.preview
            {
                // The input can arrive before an already queued scene is presented.
                // Its retained texture can display this press in that same frame.
                self.wave_strip.read(cx).cursor.borrow_mut().locator.press(
                    seek.camera.screen(fraction),
                    materials(cx).warning,
                    window,
                );
            }
            self.scrub = Some(seek);
        }
        match self.timeline {
            Timeline::Waveform => self
                .wave_strip
                .read(cx)
                .motion
                .request_strip(self.wave_strip.downgrade(), window),
            Timeline::Slider => cx.notify(),
        }
    }

    /// Takes hold of the timeline at `x`, the overview waveform or the seek
    /// slider, and previews the position under it until release.
    pub(super) fn grab_timeline(
        &mut self,
        x: Pixels,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(identity) = self.status.playback_identity() else {
            return false;
        };
        self.scrub = None;
        #[cfg(windows)]
        let Some(capture) = crate::pointer_capture::PointerCapture::acquire(w, cx, |p, _, cx| {
            p.scrub = None;
            cx.notify();
        }) else {
            return false;
        };
        let camera = match self.timeline {
            Timeline::Slider => camera::Camera::default(),
            Timeline::Waveform => self.camera,
        };
        self.scrub = Some(StripSeek {
            camera,
            identity,
            preparation: self.transport.preparation_revision(),
            disc: self.disc_view(),
            bounds: self.seek_bounds.get(),
            preview: None,
            #[cfg(windows)]
            capture,
            scale: w.scale_factor(),
        });
        crate::diagnostics::stage(
            crate::diagnostics::begin_stage(),
            "wave_overview_grab_camera",
            camera.view.first.to_bits(),
            camera.view.span.to_bits(),
        );
        self.move_scrub(x, w, cx);
        true
    }

    /// Seeks to `fraction` of the timeline in the current scope, as a
    /// release on the timeline would.
    pub(super) fn seek_fraction(&mut self, fraction: f64, cx: &mut Context<Self>) {
        if self.status.playback_identity().is_none() {
            return;
        }
        let fraction = fraction.clamp(0., 1.);
        match self.target_in(fraction, self.disc_view()) {
            Ok(mut command) => {
                let preparation = self.transport.preparation_revision();
                let series = self
                    .pending_seek
                    .filter(|pending| pending.ticket == preparation)
                    .map_or(preparation, |pending| pending.series);
                if let Command::SeekProgram(target) = &mut command {
                    target.overview_series = Some(series);
                }
                match self
                    .transport
                    .send_overview_seek(command, self.status.entry)
                {
                    Ok(ticket) => {
                        self.pending_seek = Some(PendingSeek {
                            ticket,
                            position: fraction,
                            series,
                        })
                    }
                    Err(error) => cx.emit(PlayerEvent::Notice(error.to_string())),
                }
            }
            Err(reason) => cx.emit(PlayerEvent::Notice(reason.into())),
        }
        cx.notify();
    }

    fn end_scrub(&mut self, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let Some(seek) = self.scrub.take() else {
            return;
        };
        if seek.applies_to(self) && seek.has_capture(window) {
            let position = seek.fraction(x);
            crate::diagnostics::stage(
                crate::diagnostics::begin_stage(),
                "wave_overview_release",
                position.to_bits(),
                0,
            );
            match self.target_in(position, seek.disc) {
                Ok(mut command) => {
                    let series = self
                        .pending_seek
                        .filter(|pending| pending.ticket == seek.preparation)
                        .map_or(seek.preparation, |pending| pending.series);
                    if let Command::SeekProgram(target) = &mut command {
                        target.overview_series = Some(series);
                    }
                    match self
                        .transport
                        .send_overview_seek(command, self.status.entry)
                    {
                        Ok(ticket) => {
                            self.pending_seek = Some(PendingSeek {
                                ticket,
                                position,
                                series,
                            })
                        }
                        Err(error) => cx.emit(PlayerEvent::Notice(error.to_string())),
                    }
                }
                Err(reason) => {
                    crate::diagnostics::stage(
                        crate::diagnostics::begin_stage(),
                        "wave_compact_blocked",
                        u64::from(reason == UNAVAILABLE_TRACK),
                        0,
                    );
                    cx.emit(PlayerEvent::Notice(reason.into()));
                }
            }
        }
        cx.notify();
    }

    /// The source position under the pointer in the compact strip.
    pub(super) fn strip_position(&self, pointer: Point<Pixels>) -> Option<markers::Position> {
        let bounds = self.seek_bounds.get();
        let width = f32::from(bounds.size.width);
        let (program, active) = self.program.as_ref().zip(self.segment)?;
        let x = f64::from(f32::from(pointer.x - bounds.left())) / f64::from(width);
        let fraction = self.camera.view.frame_at(x);
        ((0. ..=1.).contains(&fraction) && width > 0.)
            .then(|| Self::locate_fraction(program, active, fraction, self.disc_view()))
            .flatten()
            .map(|(segment, frame)| markers::Position { segment, frame })
    }

    pub(super) fn listen_for_overview_seek(player: &WeakEntity<Player>, window: &mut Window) {
        let moving = player.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
            if phase == DispatchPhase::Capture {
                let _ = moving.update(cx, |p, cx| {
                    if let Some(seek) = &p.scrub {
                        if e.pressed_button == Some(MouseButton::Left) {
                            p.move_scrub(e.position.x, w, cx);
                        } else if !seek.has_capture(w) {
                            p.scrub = None;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                });
            }
        });
        let releasing = player.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
            if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                let _ = releasing.update(cx, |p, cx| {
                    if p.scrub.is_some() {
                        p.end_scrub(e.position.x, w, cx);
                        cx.stop_propagation();
                    }
                });
            }
        });
        let player = player.clone();
        window.on_key_event(move |e: &KeyDownEvent, phase, w, cx| {
            if phase == DispatchPhase::Capture && e.keystroke.key == "escape" {
                let _ = player.update(cx, |p, cx| {
                    if p.scrub.take().is_some() {
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    }
                });
            }
        });
    }
    /// Why the larger scope is unavailable, when it is.
    fn scope_reason(&self) -> Option<&str> {
        self.unavailable
            .as_deref()
            .or_else(|| self.program.as_ref()?.limitation.as_deref())
    }

    /// The scope switch beside the volume: shown for a recording that belongs
    /// to a larger program, lit while the timeline shows all of it.
    pub(super) fn scope_toggle(&self, m: &Materials, cx: &Context<Self>) -> Option<AnyElement> {
        let overview = self.overview()?;
        let full = self.disc_view();
        let label = overview.label;
        let tip = if !overview.enabled {
            overview.unavailable_tip(self.scope_reason(), self.program.is_none())
        } else if full {
            format!("Showing the {label} · Show Track · Alt+W")
        } else {
            format!("Show the {label} · Alt+W")
        };
        let button = Button::new("timeline-scope")
            .ghost()
            .xsmall()
            .h(px(crate::theme::metrics().icon_button))
            .toggled(full)
            .disabled(!overview.enabled)
            .icon(
                Icon::new(IconName::Disc3)
                    .size(px(crate::theme::size::ICON))
                    .text_color(if full { m.accent } else { m.text_faint }),
            )
            .when(full, |b| b.label(label))
            .accessibility_label(format!("{label} scope"))
            .tooltip(tip)
            .on_click(cx.listener(move |p, _, _, cx| p.set_perspective(!full, cx)));
        Some(button.into_any_element())
    }

    /// The timeline's own menu: its scope and how it is drawn.
    pub(super) fn timeline_items(player: &Entity<Player>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let p = player.read(cx);
        let full = p.disc_view();
        let waveform = p.timeline == Timeline::Waveform;
        let menu =
            match p.overview() {
                Some(overview) => {
                    let (track, program) = (player.downgrade(), player.downgrade());
                    menu.item(PopupMenuItem::new("Track").checked(!full).on_click(
                        move |_, _, cx| {
                            let _ = track.update(cx, |p, cx| p.set_perspective(false, cx));
                        },
                    ))
                    .item(
                        PopupMenuItem::new(overview.label)
                            .checked(full)
                            .disabled(!overview.enabled)
                            .on_click(move |_, _, cx| {
                                let _ = program.update(cx, |p, cx| p.set_perspective(true, cx));
                            }),
                    )
                    .separator()
                }
                None => menu,
            };
        let toggle = player.downgrade();
        menu.item(
            PopupMenuItem::new("Show Overview Waveform")
                .checked(waveform)
                .on_click(move |_, _, cx| {
                    let _ = toggle.update(cx, |p, cx| {
                        p.set_timeline(
                            if waveform {
                                Timeline::Slider
                            } else {
                                Timeline::Waveform
                            },
                            cx,
                        )
                    });
                }),
        )
    }
    pub(super) fn waveform(
        &self,
        progress: f32,
        cursor: AnyElement,
        cx: &Context<Self>,
        strip: &mut WaveStrip,
        pointer: Option<Point<Pixels>>,
    ) -> impl IntoElement {
        let m = materials(cx);
        let active = self.status.track.is_some();
        let images = &mut strip.images;
        let hover = &strip.cue_hover;
        let bounds = self.seek_bounds.clone();
        let trace = self.view_trace.clone();
        let phase = if self.disc_view() {
            "wave_compact_disc"
        } else {
            "wave_compact_track"
        };
        let entry = self.status.entry.unwrap_or(0);
        let queue_entry = self.queue.current_entry().map_or(0, |entry| entry.id);
        let queue_len = self.queue.entries.len() as u64;
        let queue_state = if self.status.playing {
            "wave_compact_playing"
        } else {
            "wave_compact_paused"
        };
        let settled = self.scrub.is_none();
        let player = cx.weak_entity();
        let camera = self.camera.view;
        let mut wave = div()
            .id("seek")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |b, _, window, _| {
                        trace.painted();
                        if active {
                            Self::listen_for_overview_seek(&player, window);
                        }
                        if settled && let Some(at) = crate::diagnostics::begin_stage() {
                            crate::diagnostics::stage(
                                Some(at),
                                "wave_compact_camera",
                                camera.first.to_bits(),
                                camera.span.to_bits(),
                            );
                            let scale = window.scale_factor();
                            let left = f64::from(f32::from(b.origin.x) * scale);
                            let width = f64::from(f32::from(b.size.width) * scale);
                            crate::diagnostics::stage(
                                Some(at),
                                "wave_compact_bounds",
                                left.to_bits(),
                                width.to_bits(),
                            );
                            let top = f64::from(f32::from(b.origin.y) * scale);
                            let height = f64::from(f32::from(b.size.height) * scale);
                            crate::diagnostics::stage(
                                Some(at),
                                "wave_compact_rows",
                                top.to_bits(),
                                height.to_bits(),
                            );
                            crate::diagnostics::stage(
                                Some(at),
                                phase,
                                f64::from(progress).to_bits(),
                                entry,
                            );
                            crate::diagnostics::stage(
                                Some(at),
                                queue_state,
                                queue_entry,
                                queue_len,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        if let Some((p, (k, _))) = self.program.as_ref().zip(self.visible_wave_segment()) {
            let full = self.disc_view();
            let indices = if full { 0..p.segments.len() } else { k..k + 1 };
            let part = |i: usize| {
                self.camera
                    .chapter(&p.segments[i], full.then_some(p.duration))
            };
            images.retain(|i, _| indices.contains(i) && part(*i).is_some());
            for i in indices {
                let Some((left, width, viewport)) = part(i) else {
                    continue;
                };
                let s = &p.segments[i];
                let page = &self.shapes[i].track;
                let can_seek = s.source.available;
                let mut part = div()
                    .id(("wave-segment", i))
                    .absolute()
                    .h_full()
                    .left(relative(left as f32))
                    .w(relative(width as f32))
                    .when(full && i == k, |d| d.bg(m.selected.opacity(0.65)))
                    .when(can_seek, |d| d.cursor_pointer());
                let surface = strip_surface(s, viewport, self.camera.view.span < 1., m);
                let deep = surface.role == WaveRole::Detail;
                if page.frame_count() > 0 || deep {
                    let image = images.entry(i).or_default();
                    if deep {
                        image
                            .detail
                            .get_or_insert_with(|| Rc::new(self.wave_view()));
                    } else {
                        image.detail = None;
                    }
                    part = part.child(image.paint(StripFrame {
                        surface: surface.clone(),
                        page: page.clone(),
                        source: s.source.clone(),
                        generation: self.generation,
                    }));
                    if full && i == k {
                        part = part.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(m.selected),
                        );
                    }
                }
                if let Some(markers) = self.marker_overlay(Some(i)) {
                    let cues = images.entry(i).or_default().cues.clone();
                    part = part.child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                if let Some((target, projection)) = surface.target_on(
                                    bounds,
                                    window.scale_factor(),
                                    waveform::TimeAxis::Right,
                                ) {
                                    cues.paint(
                                        Some(&markers),
                                        markers::CueStyle::Overview,
                                        projection,
                                        surface.viewport.first,
                                        target,
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    );
                } else if let Some(image) = images.get(&i) {
                    image.cues.clear();
                }
                if full {
                    let mut label = s.track.title.clone();
                    if let Some(n) = s.track.display_number() {
                        label = format!("{n:02} · {label}");
                    }
                    if !s.source.available {
                        label.push_str(" · Source file unavailable");
                    }
                    part = part.tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx));
                    if i > 0 && viewport.first == 0. {
                        part = part.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(1.))
                                .bg(m.text_faint.opacity(0.6)),
                        );
                    }
                }
                wave = wave.child(part);
            }
        }
        let menu_player = cx.weak_entity();
        let timeline = menu_player.clone();
        let zoomed = !self.camera.is_fit();
        let hover_move = hover.clone();
        let hover_leave = hover.clone();
        wave.when(active, |d| {
            d.child(cursor)
                .children(pointer.and_then(|pointer| {
                    self.strip_cue(pointer).and_then(|row| {
                        hover.label(row, self.cue_label(row), self.seek_bounds.get(), pointer, m)
                    })
                }))
                .on_hover(move |inside, w, _| {
                    if !inside {
                        hover_leave.update(None, w);
                    }
                })
                .on_mouse_move(cx.listener(move |p, e: &MouseMoveEvent, w, _| {
                    let hit = if p.scrub.is_none() {
                        p.strip_cue(e.position)
                    } else {
                        None
                    };
                    hover_move.update(hit.map(|row| row.marker.id), w);
                }))
                .on_scroll(cx.listener(|p, e: &ScrollEvent, _, cx| {
                    if p.scrub.is_some() {
                        return;
                    }
                    let Some(frames) = p.scope_frames() else {
                        return;
                    };
                    let (_, duration) = p.wave_time();
                    let bounds = p.seek_bounds.get();
                    let width = f64::from(f32::from(bounds.size.width)).max(1.);
                    let pointer = f64::from(f32::from(e.position.x - bounds.origin.x)) / width;
                    let delta = e.delta.pixel_delta(px(40.));
                    p.camera.navigate(
                        frames,
                        duration,
                        [delta.x, delta.y].map(|v| f64::from(f32::from(v))),
                        e.modifiers.shift,
                        pointer.clamp(0., 1.),
                        width,
                    );
                    cx.stop_propagation();
                    cx.notify();
                }))
                .capture_any_mouse_down(cx.listener(|p, e: &MouseDownEvent, w, cx| {
                    if e.button != MouseButton::Left {
                        return;
                    }
                    // Alt-click marks the position under the pointer without seeking.
                    if e.modifiers.alt {
                        if let Some((at, position)) =
                            p.marker_context().zip(p.strip_position(e.position))
                        {
                            p.add_cue_point(at, position, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if let Some(row) = p.strip_cue(e.position).cloned() {
                        if let Some(at) = p.marker_context() {
                            p.go_to_marker(at, &row, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if p.grab_timeline(e.position.x, w, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
        })
        .context_menu(move |menu, window, cx| {
            if !active {
                return match timeline.upgrade() {
                    Some(player) => Self::timeline_items(&player, menu, cx),
                    None => menu,
                };
            }
            let fit = menu_player.clone();
            let follow = menu_player.clone();
            let menu = if let Some(player) = menu_player.upgrade() {
                let p = player.read(cx);
                let menu = if let Some(row) = p.strip_cue(window.mouse_position()).cloned() {
                    Self::cue_context_menu(&player, menu, &row, window, cx)
                } else {
                    menu
                };
                let selected = player.read(cx).strip_position(window.mouse_position());
                Self::marker_menu(&player, menu, selected, cx).separator()
            } else {
                menu
            };
            menu.item(
                PopupMenuItem::new("Fit Overview")
                    .disabled(!zoomed)
                    .on_click(move |_, _, cx| {
                        let _ = fit.update(cx, |p, cx| {
                            p.camera = Default::default();
                            cx.notify();
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("Follow Playback")
                    .disabled(!zoomed)
                    .on_click(move |_, _, cx| {
                        let _ = follow.update(cx, |p, cx| {
                            p.camera.following = true;
                            cx.notify();
                        });
                    }),
            )
            .separator()
            .when_some(timeline.upgrade(), |menu, player| {
                Self::timeline_items(&player, menu, cx)
            })
        })
    }
}

/// What the overview draws of `segment`, composed on the transport's
/// surface so the timeline is part of the bar rather than a plate in it.
fn strip_surface(
    segment: &crate::timeline::Segment,
    viewport: waveform::Viewport,
    zoomed: bool,
    m: &crate::theme::Materials,
) -> Surface {
    let deep = zoomed
        && viewport.span < f64::from(segment.source.rate) * waveform::analysis::DETAIL_SECONDS;
    Surface {
        role: if deep {
            WaveRole::Detail
        } else {
            WaveRole::Overview
        },
        rate: segment.source.rate,
        playable: segment.frames.clone(),
        viewport,
        background: crate::theme::display_code(m.transport),
        light: m.light,
        intensity: m.waveform_intensity,
        translucent: m.transport.a < 1.,
    }
}

/// Reuse the waveform scene on meter-only redraws. Player notifications still
/// invalidate it for transport, scrubbing, perspective and analysis updates.
/// Between them, only its playhead moves, through `animate`.
pub(crate) struct WaveStrip {
    player: WeakEntity<Player>,
    images: BTreeMap<usize, StripSurface>,
    generation: u64,
    cue_hover: markers::CueHover,
    motion: crate::panels::waveform::Motion,
    cursor: Rc<RefCell<cursor::Cursor>>,
    /// Where the playhead is by the last transport snapshot, for when the
    /// clock cannot place it.
    progress: Rc<Cell<f64>>,
    /// Shared with the player: whether the playhead moves without the strip
    /// being rebuilt, so position alone need not redraw the player.
    retained: Rc<Cell<bool>>,
}

impl WaveStrip {
    pub(super) fn clear(&mut self) {
        self.images.clear();
        *self.cursor.borrow_mut() = Default::default();
    }
    pub(super) fn new(
        player: Entity<Player>,
        motion: crate::panels::waveform::Motion,
        retained: Rc<Cell<bool>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        Self {
            player: player.downgrade(),
            images: BTreeMap::new(),
            generation: 0,
            cue_hover: Default::default(),
            motion,
            cursor: Default::default(),
            progress: Default::default(),
            retained,
        }
    }

    /// Reuse a full-width chapter's existing texture while camera motion
    /// keeps the chapter bounds in place. Both evidence and cue ink adopt
    /// the new projection before it becomes available to hit testing.
    fn repaint_follow(
        &self,
        p: &mut Player,
        next: camera::Camera,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some((program, index)) = p.program.as_ref().zip(p.segment) else {
            return false;
        };
        let Some(image) = self
            .images
            .get(&index)
            .filter(|_| self.images.len() == 1 && self.generation == p.generation)
        else {
            return false;
        };
        let segment = &program.segments[index];
        let disc = p.disc_view().then_some(program.duration);
        let full_width = |camera: camera::Camera| {
            let (left, width, viewport) = camera.chapter(segment, disc)?;
            (left.abs() < 1e-10 && (width - 1.).abs() < 1e-10).then_some(viewport)
        };
        let Some((old, new)) = full_width(p.camera).zip(full_width(next)) else {
            return false;
        };
        if disc.is_some() && index > 0 && (old.first == 0.) != (new.first == 0.) {
            return false;
        }
        if self.cue_hover.active() {
            return false;
        }
        let frame = StripFrame {
            surface: strip_surface(segment, new, true, materials(cx)),
            page: p.shapes[index].track.clone(),
            source: segment.source.clone(),
            generation: p.generation,
        };
        let Some((_, projection)) = frame.surface.target_on(
            p.seek_bounds.get(),
            window.scale_factor(),
            waveform::TimeAxis::Right,
        ) else {
            return false;
        };
        if !image.cues.repaint(
            p.marker_overlay(Some(index)).as_ref(),
            markers::CueStyle::Overview,
            projection,
            frame.surface.viewport.first,
            window,
        ) || !image.draw(&frame, p.seek_bounds.get(), true, window, cx)
        {
            return false;
        }
        p.camera = next;
        true
    }

    /// Moves the playhead for the frame shown at `now`. Returns whether it
    /// keeps moving. Nothing else in the strip or the player is rebuilt.
    pub(crate) fn animate(
        &mut self,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if window.visibility() != WindowVisibility::Visible {
            return false;
        }
        let Some(player) = self.player.upgrade() else {
            return false;
        };
        let p = player.read(cx);
        if !p.visible || p.timeline != Timeline::Waveform || p.status.track.is_none() {
            return false;
        }
        let place = self.cursor.borrow_mut().place(p.wave_track().as_ref(), now);
        let moving = place.as_ref().is_some_and(|place| place.moving);
        let position = place.map_or(self.progress.get(), |place| place.fraction);
        let mut camera = p.camera;
        let preview = p.scrub_fraction().map(|f| camera.screen(f));
        let width = f64::from(f32::from(p.seek_bounds.get().size.width) * window.scale_factor());
        if camera.following && moving && p.scrub.is_none() && p.pending_seek.is_none() {
            let mut next = camera;
            next.follow(position);
            let travel = (next.view.first - camera.view.first).abs() * width / camera.view.span;
            if travel > 0. {
                if player.update(cx, |p, cx| self.repaint_follow(p, next, window, cx)) {
                    camera = next;
                } else if travel >= 0.5 {
                    cx.notify();
                    return false;
                }
            }
        }
        let color = materials(cx).wave.cursor;
        let fraction = camera.screen(position);
        let mut cursor = self.cursor.borrow_mut();
        #[cfg(windows)]
        cursor.locator.set_preview(preview, materials(cx).warning);
        #[cfg(windows)]
        if !cursor.locator.repaint(
            (0. ..=1.).contains(&fraction).then_some(fraction),
            color,
            window,
        ) {
            drop(cursor);
            cx.notify();
            return false;
        }
        #[cfg(not(windows))]
        {
            let _ = (color, window);
            drop(cursor);
            cx.notify();
        }
        if let Some(at) = crate::diagnostics::begin_stage() {
            if let Some(x) = preview {
                crate::diagnostics::stage(Some(at), "wave_overview_preview", x.to_bits(), 1);
            }
            crate::diagnostics::stage(
                Some(at),
                "wave_compact_cursor",
                (fraction * width).to_bits(),
                width.round() as u64,
            );
        }
        moving
    }

    /// The playhead over the overview: a GPU target the strip paints once and
    /// `animate` redraws, or an element where no target is available.
    fn cursor(&self, cx: &mut Context<Self>) -> AnyElement {
        let (cursor, motion, strip) = (self.cursor.clone(), self.motion.clone(), cx.weak_entity());
        let progress = self.progress.clone();
        let (player, retained) = (self.player.clone(), self.retained.clone());
        let color = materials(cx).wave.cursor;
        let preview_color = materials(cx).warning;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let Some(player) = player.upgrade() else {
                    return;
                };
                let (track, visible, camera, preview) = {
                    let player = player.read(cx);
                    (
                        player.wave_track(),
                        player.visible,
                        player.camera,
                        player.scrub_fraction().map(|f| player.camera.screen(f)),
                    )
                };
                let at = crate::panels::waveform::frame_time(Instant::now());
                let mut cursor = cursor.borrow_mut();
                let place = cursor.place(track.as_ref(), at);
                let fraction = camera.screen(place.as_ref().map_or(progress.get(), |p| p.fraction));
                let visible_cursor = (0. ..=1.).contains(&fraction);
                #[cfg(windows)]
                cursor.locator.set_preview(preview, preview_color);
                #[cfg(windows)]
                let drawn = cursor.locator.paint(
                    bounds,
                    false,
                    false,
                    visible_cursor.then_some(fraction),
                    color,
                    window,
                );
                #[cfg(not(windows))]
                let drawn = false;
                retained.set(drawn);
                if !drawn && visible_cursor {
                    cursor::paint_locator(bounds, fraction, false, false, color, window);
                }
                if let Some(x) = preview {
                    if !drawn {
                        let left = (bounds.size.width * x as f32)
                            .min((bounds.size.width - px(1.)).max(px(0.)));
                        window.paint_quad(fill(
                            Bounds::new(
                                bounds.origin + point(left, px(0.)),
                                size(px(1.), bounds.size.height),
                            ),
                            preview_color,
                        ));
                    }
                    crate::diagnostics::stage(
                        crate::diagnostics::begin_stage(),
                        "wave_overview_preview",
                        x.to_bits(),
                        0,
                    );
                }
                if drawn && visible && place.is_some_and(|p| p.moving) {
                    motion.request_strip(strip.clone(), window);
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

impl Render for WaveStrip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diagnostics::stage(crate::diagnostics::begin_stage(), "wave_strip_render", 0, 0);
        let cursor = self.cursor(cx);
        self.player
            .clone()
            .update(cx, |p, cx| {
                if self.generation != p.generation {
                    self.images.clear();
                    self.generation = p.generation;
                }
                let (position, duration) = p.wave_time();
                let progress = (if duration > 0. {
                    (position / duration).clamp(0., 1.)
                } else {
                    0.
                }) as f32;
                {
                    let mut cursor = self.cursor.borrow_mut();
                    let mapping = p.program.clone().zip(p.visible_wave_segment()).map(
                        |(program, (segment, _))| cursor::Mapping {
                            program,
                            segment,
                            full_cd: p.disc_view(),
                        },
                    );
                    if mapping
                        .as_ref()
                        .map(|m| (Arc::as_ptr(&m.program), m.segment, m.full_cd))
                        != cursor
                            .mapping
                            .as_ref()
                            .map(|m| (Arc::as_ptr(&m.program), m.segment, m.full_cd))
                    {
                        cursor.reset();
                    }
                    cursor.mapping = mapping;
                }
                if p.camera.following && p.scrub.is_none() && p.pending_seek.is_none() {
                    let now = crate::panels::waveform::frame_time(Instant::now());
                    let fraction = self
                        .cursor
                        .borrow_mut()
                        .place(p.wave_track().as_ref(), now)
                        .map_or(f64::from(progress), |place| place.fraction);
                    p.camera.follow(fraction);
                }
                self.progress.set(f64::from(progress));
                let pointer =
                    (self.cue_hover.active() && p.scrub.is_none()).then(|| window.mouse_position());
                p.waveform(progress, cursor, cx, self, pointer)
                    .into_any_element()
            })
            .unwrap_or_else(|_| Empty.into_any_element())
    }
}
