//! Cue marker geometry for the compact overview and the detailed waveforms.
//! Paint, the retained texture and hit testing share these proportions.
//!
//! The overview is a seekable map, so a cue there is a small colored
//! triangle hanging from its upper edge and the lane stays free for the
//! playhead and seek preview. A detailed waveform has room to say which cue
//! a line is: the saved frame crosses the lane and a numbered flag hangs
//! from its leading amplitude edge, pointing into the passage it starts.
use super::*;
use std::rc::Rc;

/// The same saved frame at the weight each waveform role can carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CueStyle {
    Overview,
    Detail,
}

/// The saved frame's line in a detailed waveform, in device pixels.
pub(super) const STEM_DEVICE_PIXELS: f32 = 2.;
/// A dark rim either side of the line keeps it legible over bright evidence.
pub(super) const STEM_RIM: f32 = 1.;
pub(super) const STEM_RIM_ALPHA: f32 = 0.5;
/// The overview triangle: half its base and its depth below the upper edge.
pub(super) const TICK_HALF: f32 = 4.5;
pub(super) const TICK_DEPTH: f32 = 6.;
/// A dark keyline separates the triangle from bright evidence and neighbors.
pub(super) const KEYLINE: f32 = 1.;
pub(super) const KEYLINE_ALPHA: f32 = 0.8;
/// Detail flags: height, horizontal padding and one tabular digit.
pub(super) const FLAG_HEIGHT: f32 = 15.;
pub(super) const FLAG_PAD: f32 = 4.;
pub(super) const FLAG_DIGIT: f32 = 6.;
pub(super) const FLAG_TEXT: f32 = 10.5;
/// Flags that would overlap stack this many deep, then reuse the first lane.
pub(super) const FLAG_LANES: usize = 3;

pub(super) fn flag_size(number: usize) -> [f32; 2] {
    let digits = number.max(1).ilog10() as f32 + 1.;
    [2. * FLAG_PAD + digits * FLAG_DIGIT, FLAG_HEIGHT]
}

/// A flag's extent along the time axis and across it from the amplitude edge.
pub(super) fn flag_extent(number: usize, vertical: bool) -> [f32; 2] {
    let [width, height] = flag_size(number);
    if vertical {
        [height, width]
    } else {
        [width, height]
    }
}

/// The pitch between stacked lanes across the time axis.
fn lane_pitch(vertical: bool) -> f32 {
    flag_extent(99, vertical)[1] + 1.
}

/// Stack flags whose time extents would overlap. `items` yields each flag's
/// leading time position and its extent in increasing time order.
pub(super) fn lanes(items: impl IntoIterator<Item = (f32, f32)>) -> Vec<usize> {
    let mut ends = [f32::NEG_INFINITY; FLAG_LANES];
    items
        .into_iter()
        .map(|(start, extent)| {
            let lane = (0..FLAG_LANES)
                .find(|&lane| ends[lane] <= start)
                .unwrap_or_else(|| {
                    (0..FLAG_LANES)
                        .min_by(|&a, &b| ends[a].total_cmp(&ends[b]))
                        .unwrap_or(0)
                });
            ends[lane] = start + extent + 1.;
            lane
        })
        .collect()
}

/// The flag rectangle in surface coordinates. `stem` is the line's position
/// along the surface's time dimension; `bounds` is the lane.
pub(super) fn flag_bounds(
    bounds: Bounds<f32>,
    stem: f32,
    axis: waveform::TimeAxis,
    number: usize,
    lane: usize,
    scale: f32,
) -> Bounds<f32> {
    let [width, height] = flag_size(number).map(|v| v * scale);
    let offset = lane as f32 * lane_pitch(axis.vertical()) * scale;
    let origin = match axis {
        waveform::TimeAxis::Right => point(stem, bounds.top() + offset),
        waveform::TimeAxis::Left => point(stem - width, bounds.top() + offset),
        // The positive amplitude edge of a vertical deck is on its right.
        waveform::TimeAxis::Down => point(bounds.right() - width - offset, stem),
        waveform::TimeAxis::Up => point(bounds.right() - width - offset, stem - height),
    };
    Bounds::new(origin, size(width, height))
}

/// Text that stays legible on a saved color, with the same threshold the
/// cue pads use.
pub(crate) fn ink_on(color: Rgba) -> Rgba {
    if luminance(color) < 0.42 {
        rgb(0xf4f4f6)
    } else {
        rgb(0x121214)
    }
}

pub(crate) fn luminance(color: Rgba) -> f32 {
    color.r * 0.2126 + color.g * 0.7152 + color.b * 0.0722
}

/// Find the cue under `pointer`. Only the overview triangles and the detail
/// flags take the pointer, so the rest of either lane stays a transport
/// surface. `place` gives a row's time fraction and its display number.
pub(crate) fn cue_at(
    rows: &[ProjectedMarker],
    bounds: Bounds<Pixels>,
    axis: waveform::TimeAxis,
    style: CueStyle,
    pointer: Point<Pixels>,
    place: impl Fn(usize, &ProjectedMarker) -> (f64, usize),
) -> Option<&ProjectedMarker> {
    if !bounds.contains(&pointer) {
        return None;
    }
    let delta = pointer - bounds.origin;
    let surface = [bounds.size.width, bounds.size.height].map(|v| f64::from(f32::from(v)));
    let [time, row] = axis.to_axes([delta.x, delta.y].map(|v| f64::from(f32::from(v))), surface);
    let [length, _] = axis.dimensions(surface);
    if length <= 0. {
        return None;
    }
    let (time, row) = (time as f32, row as f32);
    let length = length as f32;
    match style {
        CueStyle::Overview => {
            if row > TICK_DEPTH + 6. {
                return None;
            }
            let reach = TICK_HALF + 3.;
            rows.iter()
                .enumerate()
                .map(|(i, m)| ((place(i, m).0 as f32) * length, m))
                .filter(|(stem, _)| (stem - time).abs() <= reach)
                // Prefer the nearest triangle. Later paint order breaks exact ties.
                .min_by(|(a, x), (b, y)| {
                    (a - time)
                        .abs()
                        .total_cmp(&(b - time).abs())
                        .then_with(|| y.marker.id.cmp(&x.marker.id))
                })
                .map(|(_, m)| m)
        }
        CueStyle::Detail => {
            let vertical = axis.vertical();
            let placed: Vec<_> = rows
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let (fraction, number) = place(i, m);
                    let extent = flag_extent(number, vertical);
                    ((fraction as f32) * length, extent, m)
                })
                .collect();
            let stack = lanes(placed.iter().map(|(stem, extent, _)| (*stem, extent[0])));
            let pitch = lane_pitch(vertical);
            // Later flags are painted over earlier ones, so search backwards.
            placed
                .iter()
                .zip(stack)
                .rev()
                .find(|((stem, extent, _), lane)| {
                    let top = *lane as f32 * pitch;
                    time >= stem - 3.
                        && time <= stem + extent[0] + 2.
                        && row >= top - 2.
                        && row <= top + extent[1] + 3.
                })
                .map(|((_, _, m), _)| *m)
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct CueHover(Rc<Cell<Option<i64>>>);

impl CueHover {
    pub(crate) fn update(&self, id: Option<i64>, w: &mut Window) {
        if self.0.replace(id) != id {
            w.refresh();
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.0.get().is_some()
    }

    pub(crate) fn label(
        &self,
        hit: &ProjectedMarker,
        text: String,
        bounds: Bounds<Pixels>,
        pointer: Point<Pixels>,
        m: &crate::theme::Materials,
    ) -> Option<Div> {
        if self.0.get() != Some(hit.marker.id) {
            return None;
        }
        let at = pointer - bounds.origin;
        let width = bounds.size.width.min(px(220.));
        Some(
            h_flex()
                .absolute()
                .left(at.x.max(px(0.)).min(bounds.size.width - width))
                .top((at.y + px(14.)).min((bounds.size.height - px(24.)).max(px(0.))))
                .max_w(width)
                .gap(px(6.))
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .bg(m.overlay)
                .border_1()
                .border_color(m.control_line)
                .text_color(m.text)
                .text_size(px(crate::theme::size::text_small()))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(hit.marker.color)),
                )
                .child(div().min_w_0().truncate().child(text)),
        )
    }
}

/// GPUI's drawing of a visible cue, used where the retained texture is
/// unavailable. `stem` is the screen coordinate along the time dimension.
pub(super) fn paint_cue(
    bounds: Bounds<Pixels>,
    stem: Pixels,
    axis: waveform::TimeAxis,
    style: CueStyle,
    color: Rgba,
    w: &mut Window,
) {
    let cross = if axis.vertical() {
        bounds.size.width
    } else {
        bounds.size.height
    };
    let at = |along: Pixels, across: Pixels| {
        if axis.vertical() {
            // The positive amplitude edge is on the right.
            point(bounds.right() - across, stem + along)
        } else {
            point(stem + along, bounds.top() + across)
        }
    };
    match style {
        CueStyle::Overview => {
            for (grow, ink) in [
                (px(KEYLINE), black().opacity(KEYLINE_ALPHA)),
                (px(0.), color.into()),
            ] {
                let mut path = PathBuilder::fill();
                path.move_to(at(-px(TICK_HALF) - grow, px(0.)));
                path.line_to(at(px(TICK_HALF) + grow, px(0.)));
                path.line_to(at(px(0.), px(TICK_DEPTH) + grow * 1.4));
                path.close();
                if let Ok(path) = path.build() {
                    w.paint_path(path, ink);
                }
            }
        }
        CueStyle::Detail => {
            let hair = px(STEM_DEVICE_PIXELS / w.scale_factor());
            let line = |width: Pixels| {
                if axis.vertical() {
                    Bounds::new(point(bounds.left(), stem - width / 2.), size(cross, width))
                } else {
                    Bounds::new(point(stem - width / 2., bounds.top()), size(width, cross))
                }
            };
            w.paint_quad(fill(
                line(hair + px(2. * STEM_RIM)).intersect(&bounds),
                black().opacity(STEM_RIM_ALPHA),
            ));
            w.paint_quad(fill(line(hair).intersect(&bounds), color));
        }
    }
}

/// GPUI's drawing of a detail flag over the lines.
pub(super) fn paint_flag(
    flag: Bounds<Pixels>,
    color: Rgba,
    number: usize,
    w: &mut Window,
    cx: &mut App,
) {
    w.paint_quad(fill(flag, color).corner_radii(px(2.)));
    let text: SharedString = number.to_string().into();
    let font = Font {
        weight: FontWeight::SEMIBOLD,
        ..font(crate::theme::interface_font())
    };
    let run = TextRun {
        len: text.len(),
        font,
        color: ink_on(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = w
        .text_system()
        .shape_line(text, px(FLAG_TEXT), &[run], None);
    let height = px(FLAG_HEIGHT);
    let origin = point(flag.left(), flag.top() + (flag.size.height - height) / 2.);
    let _ = line.paint(
        origin,
        height,
        TextAlign::Center,
        Some(flag.size.width),
        w,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::{CueStyle, FLAG_DIGIT, FLAG_PAD, ProjectedMarker, cue_at, flag_size, lanes};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn overlapping_flags_stack_and_reuse_free_lanes() {
        // Three coincident cues take three lanes. A later cue past the first
        // flag returns to the top lane.
        let stack = lanes([(10., 16.), (10., 16.), (12., 16.), (40., 16.), (41., 22.)]);
        assert_eq!(stack, vec![0, 1, 2, 0, 1]);
        // A fourth coincident flag reuses the lane that frees first.
        assert_eq!(lanes([(0., 16.), (0., 16.), (0., 16.), (0., 16.)])[3], 0);
        assert_eq!(flag_size(7)[0], 2. * FLAG_PAD + FLAG_DIGIT);
        assert_eq!(flag_size(12)[0], 2. * FLAG_PAD + 2. * FLAG_DIGIT);
    }

    fn row(id: i64, frame: usize) -> ProjectedMarker {
        ProjectedMarker {
            segment: 0,
            time: frame as u64,
            marker: crate::store::markers::SavedMarker::fixture(id, frame),
            number: id as usize,
        }
    }

    #[test]
    fn only_the_markers_take_the_pointer() {
        let rows = [row(1, 250), row(2, 500), row(3, 500)];
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(1000.), px(80.)));
        let place = |_: usize, m: &ProjectedMarker| (m.marker.frame as f64 / 1000., 1);
        let at = |x: f32, y: f32, axis, style| {
            cue_at(&rows, bounds, axis, style, point(px(x), px(y)), place).map(|m| m.marker.id)
        };
        use waveform::TimeAxis::*;
        // The overview triangle hangs from the upper edge.
        assert_eq!(at(350., 52., Right, CueStyle::Overview), Some(1));
        assert_eq!(at(350., 90., Right, CueStyle::Overview), None);
        // Coincident triangles resolve to the later one.
        assert_eq!(at(601., 52., Right, CueStyle::Overview), Some(3));
        // A detail flag extends into the following passage.
        assert_eq!(at(360., 56., Right, CueStyle::Detail), Some(1));
        assert_eq!(at(340., 56., Right, CueStyle::Detail), None);
        assert_eq!(at(360., 100., Right, CueStyle::Detail), None);
        // Coincident flags stack: the second lane holds the later cue.
        assert_eq!(at(608., 56., Right, CueStyle::Detail), Some(2));
        assert_eq!(at(608., 72., Right, CueStyle::Detail), Some(3));
        // Reversed, the flag extends toward the earlier screen edge.
        assert_eq!(at(1100. - 260., 56., Left, CueStyle::Detail), Some(1));
        assert_eq!(at(1100. - 240., 56., Left, CueStyle::Detail), None);
    }
}
