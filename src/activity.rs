//! Transient work, shown where it happens as a small, muted indicator rather
//! than a status word: a turning arc while the extent of the work is
//! unknown, a ring that fills once it is known, and an empty ring while the
//! work waits its turn. The indicator appears only once the work has lasted
//! [`REVEAL`], so near-instant work never flashes. Its tooltip and
//! accessible name say what the work is. Reduced motion stills the arc, and
//! a surface that is not drawn animates nothing.
use crate::theme::materials;
use gpui_kit::{
    IntoElement,
    assets::IconName,
    component::{Sizable, progress::ProgressCircle, spinner::Spinner, tooltip::Tooltip},
    prelude::*,
    *,
};
use std::time::{Duration, Instant};

/// How long work runs before its indicator appears.
pub const REVEAL: Duration = Duration::from_millis(400);
/// The indicator's side beside text in rows and headers.
pub const SIZE: f32 = 14.;

/// How far along the work is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Waiting behind other work.
    Queued,
    /// Running, its extent unknown.
    Running,
    /// Running, with this fraction done, from 0 to 1.
    Progress(f32),
}

/// One piece of transient work, named for assistive technology and tooltips.
#[derive(IntoElement)]
pub struct Activity {
    id: ElementId,
    label: SharedString,
    phase: Phase,
    size: f32,
}

impl Activity {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, phase: Phase) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            phase,
            size: SIZE,
        }
    }

    /// An open-ended piece of work.
    pub fn running(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, label, Phase::Running)
    }

    /// A larger indicator, for a surface that has nothing else to show yet.
    pub fn large(mut self) -> Self {
        self.size = 20.;
        self
    }
}

impl RenderOnce for Activity {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shown = revealed(&self.id, window, cx);
        let color = materials(cx).text_faint;
        let (label, size) = (self.label, self.size);
        // The slot keeps its size before the indicator appears, so nothing
        // around it moves when it does.
        div()
            .id(self.id)
            .size(px(size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when(shown, |d| {
                let tip = label.clone();
                d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(match self.phase {
                        Phase::Running => div()
                            .id("spinner")
                            .role(Role::ProgressIndicator)
                            .aria_label(label)
                            .child(
                                Spinner::new()
                                    .icon(IconName::LoaderCircle)
                                    .ease(|t| t)
                                    .color(color)
                                    .with_size(px(size)),
                            )
                            .into_any_element(),
                        Phase::Queued | Phase::Progress(_) => ProgressCircle::new("progress")
                            .value(match self.phase {
                                Phase::Progress(done) => done.clamp(0., 1.) * 100.,
                                _ => 0.,
                            })
                            .color(color)
                            .size(px(size - 2.))
                            .accessibility_label(label)
                            .into_any_element(),
                    })
            })
    }
}

/// Whether the work under `id` has lasted long enough to show. The first
/// render starts the clock, and the view draws again when it runs out.
fn revealed(id: &ElementId, window: &mut Window, cx: &mut App) -> bool {
    let since = window.use_keyed_state(id.clone(), cx, |_, cx| {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REVEAL).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        Instant::now()
    });
    since.read(cx).elapsed() >= REVEAL
}
