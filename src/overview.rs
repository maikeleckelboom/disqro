//! Waveform surfaces in Dekzer's views, drawn by Waveform Native.
use gpui_kit::{prelude::*, *};
use std::{
    ops::Range,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};
use waveform::PixelViewport;
use waveform::{Role, Style, View};

pub use waveform::Viewport;
pub use waveform::gpui::{SurfaceEvidence as Evidence, WaveformSurface as Texture};

#[derive(Clone)]
pub struct Surface {
    pub role: Role,
    pub rate: u32,
    pub playable: Range<usize>,
    pub viewport: Viewport,
    /// The surface the waveform is drawn on, in display codes
    /// ([`crate::theme::display_code`]). The waveform continues it rather
    /// than sitting on a plate of its own. Changing it redraws the waveform
    /// and never touches its evidence.
    pub background: [u8; 3],
    pub light: bool,
    pub intensity: f64,
    pub translucent: bool,
}

impl Surface {
    fn pixels(&self) -> PixelViewport {
        PixelViewport {
            role: self.role,
            style: Style {
                background: Some(self.background),
                intensity: self.intensity,
                light: self.light,
                ..Style::default()
            },
            rate: self.rate,
            origin: self.playable.start,
            frames: self.playable.len(),
            viewport: self.viewport,
        }
    }

    pub fn target(&self, bounds: Bounds<Pixels>, scale: f32) -> Option<(Bounds<Pixels>, View)> {
        if self.playable.is_empty() {
            return None;
        }
        waveform::gpui::target(&self.pixels(), bounds, scale)
    }

    pub fn target_on(
        &self,
        bounds: Bounds<Pixels>,
        scale: f32,
        axis: waveform::TimeAxis,
    ) -> Option<(Bounds<Pixels>, waveform::OrientedView)> {
        if self.playable.is_empty() {
            return None;
        }
        waveform::gpui::target_on(&self.pixels(), bounds, scale, axis)
    }

    #[cfg(test)]
    pub fn view(&self, width: usize, height: usize) -> View {
        self.pixels().project(width, height)
    }
}

#[derive(Clone, Default)]
pub(super) struct StripSurface {
    texture: Texture,
    pub cues: crate::player::markers::CueLayer,
    pub detail: Option<Rc<crate::waveform_detail::View>>,
}

pub(super) struct StripFrame {
    pub surface: Surface,
    pub page: Arc<waveform::EvidencePage>,
    pub source: Arc<crate::timeline::Source>,
    pub generation: u64,
}

impl StripSurface {
    pub fn paint(&self, frame: StripFrame) -> impl IntoElement + use<> {
        let image = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let _timer = crate::diagnostics::Timer::measure(|d| &d.paint_us);
                if let Some(d) = crate::diagnostics::get() {
                    d.frames.fetch_add(1, Ordering::Relaxed);
                }
                image.draw(&frame, bounds, false, window, cx);
            },
        )
        .size_full()
    }

    pub fn draw(
        &self,
        frame: &StripFrame,
        bounds: Bounds<Pixels>,
        retained: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let surface = &frame.surface;
        self.texture
            .set_background_opacity(if surface.translucent { 0 } else { 255 });
        let Some((target, mut view)) = surface.target(bounds, window.scale_factor()) else {
            return false;
        };
        if surface.viewport.span < surface.playable.len() as f64 {
            view = surface.pixels().project_continuous(view.width, view.height);
        }
        let mut evidence = Evidence {
            overview: Some(frame.page.clone()),
            ..Default::default()
        };
        if let Some(detail) = &self.detail
            && let Ok(rate) = waveform::SampleRate::new(frame.source.rate)
        {
            let first = surface.playable.start;
            let segment = waveform::FrameRange {
                start: first as u64,
                end: surface.playable.end as u64,
            };
            let preview = waveform::FrameRange::new(
                segment.start,
                segment.start + frame.page.frame_count() as u64,
            )
            .ok();
            let physical = Viewport {
                first: surface.viewport.first + first as f64,
                ..surface.viewport
            };
            let data = detail.residency(frame.generation, &frame.source, preview, |latency| {
                waveform::planning::residency(
                    rate,
                    segment,
                    view.required_range(),
                    physical,
                    view.width as f64,
                    Default::default(),
                    latency,
                )
            });
            evidence.pages = data.pages;
            evidence.samples = data.samples;
        }
        if retained {
            self.texture
                .repaint(window, cx, view, &evidence, surface.viewport.first)
        } else {
            self.texture
                .paint(window, cx, target, view, &evidence, surface.viewport.first)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Surface, Viewport};
    use gpui_kit::{Bounds, point, px, size};
    use waveform::Role;

    #[test]
    fn surface_targets_share_the_logical_transform_at_three_display_scales() {
        let surface = Surface {
            role: Role::Detail,
            rate: 192_000,
            playable: 0..24_001_123,
            viewport: Viewport::centered(12_000_553., 120. * 192_000.),
            background: [17, 17, 19],
            light: false,
            intensity: 1.0,
            translucent: false,
        };
        let logical = Bounds::new(point(px(25.3), px(39.7)), size(px(711.8), px(217.9)));
        for scale in [1., 1.5, 2.] {
            let (target, view) = surface.target(logical, scale).unwrap();
            assert_eq!(
                view.width,
                (f32::from(target.size.width) * scale).round() as usize
            );
            assert_eq!(
                view.height,
                (f32::from(target.size.height) * scale).round() as usize
            );
            assert!((f32::from(target.origin.x - logical.origin.x) * scale).abs() <= 0.5);
            let pixels = surface.viewport.first * view.pixels_per_second / f64::from(surface.rate);
            assert!((pixels - view.origin()).abs() < 1e-6);
        }
    }
}
