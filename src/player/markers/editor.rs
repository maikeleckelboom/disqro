//! The cue editor sheet. Keep the captured row and draft until the write succeeds.
use super::*;
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use std::rc::Rc;

gpui_kit::actions!(cue_points, [ActivateCuePointControl, EditCuePointControl]);

pub(crate) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateCuePointControl,
            Some("CuePointControl"),
        )]);
    }
    // F2 renames on Windows; here it opens the focused cue's editor.
    cx.bind_keys([KeyBinding::new(
        "f2",
        EditCuePointControl,
        Some("CuePointControl"),
    )]);
}

pub(super) fn action_button(
    button: Button,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let activate = Rc::new(run);
    let click = activate.clone();
    div()
        .key_context("CuePointControl")
        .on_action(move |_: &ActivateCuePointControl, window, cx| {
            cx.stop_propagation();
            if !disabled {
                activate(window, cx);
            }
        })
        .child(
            button
                .disabled(disabled)
                .on_click(move |_, w, cx| click(w, cx)),
        )
}

/// Minute counts remain unbounded on long sets. Only explicit time edits
/// take the millisecond-to-frame path.
pub(super) fn timestamp(nanos: u64) -> String {
    let ms = nanos / 1_000_000 + u64::from(nanos % 1_000_000 >= 500_000);
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn time_frame(text: &str, frames: &Range<usize>, rate: u32) -> Option<usize> {
    let (minutes, rest) = text.trim().split_once(':')?;
    let (seconds, fraction) = rest.split_once('.').unwrap_or((rest, ""));
    if minutes.is_empty()
        || seconds.is_empty()
        || seconds.len() > 2
        || fraction.len() > 3
        || ![minutes, seconds, fraction]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let seconds: u64 = seconds.parse().ok()?;
    if seconds >= 60 {
        return None;
    }
    let millis = fraction
        .bytes()
        .zip([100, 10, 1])
        .map(|(b, place)| u64::from(b - b'0') * place)
        .sum::<u64>();
    let time = minutes
        .parse::<u64>()
        .ok()?
        .checked_mul(60_000)?
        .checked_add(seconds * 1000 + millis)?;
    let offset = (u128::from(time) * u128::from(rate) + 500) / 1000;
    let length = frames.len();
    // A final sub-millisecond interval can display the rounded duration.
    if time > (crate::timeline::frame_time(length, rate).saturating_add(500_000) / 1_000_000) {
        return None;
    }
    Some(frames.start + usize::try_from(offset).ok()?.min(length.checked_sub(1)?))
}

pub(super) struct Closed {
    pub removed: bool,
}
impl EventEmitter<Closed> for Form {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveState {
    Editing,
    Writing,
    Committed { removed: bool },
}

pub(super) struct Form {
    segment: crate::timeline::Segment,
    program_label: Option<&'static str>,
    time: Entity<InputState>,
    position: Option<usize>,
    player: WeakEntity<Player>,
    at: MarkerContext,
    row: ProjectedMarker,
    name: Entity<InputState>,
    frame: Entity<InputState>,
    color: Entity<InputState>,
    precision: bool,
    save_state: SaveState,
    feedback: Option<String>,
}

impl Form {
    /// The saved cue this form edits.
    pub(super) fn cue(&self) -> i64 {
        self.row.marker.id
    }

    pub(super) fn editing(&self, id: i64) -> bool {
        self.row.marker.id == id && self.save_state == SaveState::Editing
    }

    pub(super) fn writing(&self) -> bool {
        self.save_state != SaveState::Editing
    }

    pub(super) fn focus_name(&self, window: &mut Window, cx: &mut App) {
        self.name.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn open(
        player: &Entity<Player>,
        at: MarkerContext,
        row: ProjectedMarker,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let p = player.read(cx);
        let segment = p.program.as_ref().unwrap().segments[row.segment].clone();
        let program_label = p.overview().filter(|o| o.enabled).map(|o| o.label);
        let position = Some(row.marker.frame);
        let time = cx.new(|cx| {
            InputState::new(window, cx).default_value(timestamp(row.time - segment.time.start))
        });
        // An automatic name opens as the cue's current one. Keeping it keeps
        // the name automatic, so it goes on following the cue's position.
        let shown = row.name().into_owned();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(shown));
        let frame =
            cx.new(|cx| InputState::new(window, cx).default_value(row.marker.frame.to_string()));
        let color = cx.new(|cx| {
            InputState::new(window, cx).default_value(format!("#{:06X}", row.marker.color))
        });
        name.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.new(|cx| {
            cx.subscribe(player, |form: &mut Self, _, event, cx| {
                if matches!(
                    event,
                    PlayerEvent::MarkersChanged
                        | PlayerEvent::TrackChanged
                        | PlayerEvent::StateChanged
                        | PlayerEvent::WaveChanged
                ) {
                    form.close_when_published(cx);
                    cx.notify();
                }
            })
            .detach();
            for input in [&name, &time, &frame, &color] {
                cx.subscribe_in(
                    input,
                    window,
                    |form: &mut Self, input, event, window, cx| match event {
                        InputEvent::PressEnter { .. } => form.save(false, cx),
                        InputEvent::Change if *input == form.time || *input == form.frame => {
                            let from_time = *input == form.time;
                            let value = input.read(cx).value();
                            form.position = if from_time {
                                time_frame(&value, &form.segment.frames, form.segment.source.rate)
                            } else {
                                value
                                    .trim()
                                    .parse()
                                    .ok()
                                    .filter(|f| form.segment.frames.contains(f))
                            };
                            let (peer, value) = if from_time {
                                (&form.frame, form.position.map(|f| f.to_string()))
                            } else {
                                (
                                    &form.time,
                                    form.position.map(|f| {
                                        timestamp(form.segment.at(f) - form.segment.time.start)
                                    }),
                                )
                            };
                            peer.update(cx, |s, cx| {
                                s.set_value(value.unwrap_or_default(), window, cx)
                            });
                            form.feedback = None;
                            cx.notify();
                        }
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    },
                )
                .detach();
            }
            Self {
                player: player.downgrade(),
                at,
                row,
                segment,
                program_label,
                time,
                position,
                name,
                frame,
                color,
                precision: false,
                save_state: SaveState::Editing,
                feedback: None,
            }
        })
    }

    // Sampling is a new, explicit position capture. A seek within this occurrence
    // can supply its new fence. A replaced queue, program, track or scope cannot.
    fn playhead(&self, cx: &App) -> Option<(MarkerContext, Position)> {
        let player = self.player.upgrade()?;
        let p = player.read(cx);
        let at = p.marker_context()?;
        let point = p.marker_playhead()?;
        (self.at.ticket.is_current(self.at.generation)
            && at.identity.same_queue_occurrence(self.at.identity)
            && at.current()
            && point.segment == self.row.segment)
            .then_some((at, point))
    }

    // A verified FLAC re-read can outlive the write. Returning to the list
    // earlier would expose the old frame and revision to an immediate click.
    fn close_when_published(&mut self, cx: &mut Context<Self>) {
        let SaveState::Committed { removed } = self.save_state else {
            return;
        };
        let expected = &self.row.marker;
        let old_row_visible = self.player.upgrade().is_some_and(|player| {
            player.read(cx).program_markers().is_some_and(|snapshot| {
                let owner = self.row.segment;
                snapshot.markers[row_range(snapshot, owner..owner + 1)]
                    .iter()
                    .any(|m| m.marker.id == expected.id && m.marker.revision == expected.revision)
            })
        });
        if !old_row_visible {
            self.save_state = SaveState::Editing;
            cx.emit(Closed { removed });
        }
    }

    fn save(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.save_state != SaveState::Editing {
            return;
        }
        if !self.at.current() {
            self.feedback = Some(if self.playhead(cx).is_some() {
                "Playback moved. Choose Use playhead to update the position, or reopen this cue point."
            } else {
                "The playback context changed. Reopen this cue point."
            }.into());
            cx.notify();
            return;
        }
        let expected = self.row.marker.clone();
        let edit = if remove {
            MarkerEdit::Remove { expected }
        } else {
            let color = self.color.read(cx).value();
            let color = color.trim().trim_start_matches('#');
            let Some(color) = u32::from_str_radix(color, 16)
                .ok()
                .filter(|_| color.len() == 6)
            else {
                self.feedback = Some("Use a six-digit RGB color.".into());
                cx.notify();
                return;
            };
            let Some(frame) = self.position else {
                self.feedback =
                    Some("Enter a time in m:ss.mmm or a whole frame within this track.".into());
                cx.notify();
                return;
            };
            MarkerEdit::Update {
                expected,
                frame,
                color,
                name: self.name.read(cx).value().to_string(),
            }
        };
        self.save_state = SaveState::Writing;
        self.feedback = None;
        let form = cx.weak_entity();
        let _ = self.player.update(cx, |p, cx| {
            p.submit_marker_edit(
                self.at.clone(),
                self.row.segment,
                edit,
                move |result, cx| {
                    cx.defer(move |cx| {
                        let _ = form.update(cx, |form, cx| {
                            match result {
                                Ok(()) => {
                                    form.save_state = SaveState::Committed { removed: remove };
                                    form.close_when_published(cx);
                                }
                                Err(message) => {
                                    form.save_state = SaveState::Editing;
                                    form.feedback = Some(message);
                                }
                            }
                            cx.notify();
                        });
                    });
                },
                cx,
            );
        });
        cx.notify();
    }
}

/// The editor is a sheet below the cues: fields on a label column, then a
/// fixed action row. The cues above it stay playable for auditioning.
impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::theme::{materials, size};
        let m = *materials(cx);
        let blocked = self.save_state != SaveState::Editing;
        let save = cx.weak_entity();
        let remove = save.clone();
        let close = save.clone();
        let sample = cx.weak_entity();
        let can_sample = self.playhead(cx).is_some();
        let selected = self.color.read(cx).value();
        let mut swatches = h_flex().gap(px(2.));
        for &(name, color) in crate::store::markers::CUE_COLORS {
            let input = self.color.clone();
            let hex = format!("#{color:06X}");
            let chosen = selected.eq_ignore_ascii_case(&hex);
            swatches = swatches.child(action_button(
                Button::new(("cue-color", color as u64))
                    .ghost()
                    .small()
                    .w(px(24.))
                    .h(px(24.))
                    .p_0()
                    .toggled(chosen)
                    .accessibility_label(format!("{name} cue color"))
                    .tooltip(name)
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(16.))
                            .rounded_full()
                            .bg(rgb(color))
                            .when(chosen, |d| d.border_2().border_color(m.text).shadow_sm()),
                    ),
                blocked,
                move |w, cx| {
                    input.update(cx, |input, cx| input.replace_all(hex.clone(), w, cx));
                },
            ));
        }
        let label = |text: &'static str| {
            div()
                .w(px(44.))
                .flex_shrink_0()
                .text_size(px(size::label()))
                .text_color(m.text_muted)
                .child(text)
        };
        let field = |name: &'static str, control: AnyElement| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(size::GAP))
                .child(label(name))
                .child(div().flex_1().min_w_0().child(control))
        };
        let program_time = self.program_label.map(|scope| {
            format!(
                "{scope} {}",
                self.position
                    .map(|frame| timestamp(self.segment.at(frame)))
                    .unwrap_or_else(|| "—".into())
            )
        });
        let body = v_flex()
            .id("cue-editor-fields")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px(px(size::INSET))
            .pb(px(size::GAP))
            .gap(px(6.))
            .child(field(
                "Name",
                Input::new(&self.name)
                    .small()
                    .aria_label("Cue point name")
                    .disabled(blocked)
                    .into_any_element(),
            ))
            .child(field(
                "Time",
                h_flex()
                    .gap_1()
                    .child(
                        div().flex_1().min_w(px(84.)).child(
                            Input::new(&self.time)
                                .small()
                                .aria_label("Track time")
                                .disabled(blocked),
                        ),
                    )
                    .child(action_button(
                        Button::new("cue-use-playhead")
                            .ghost()
                            .xsmall()
                            .label("Use playhead"),
                        blocked || !can_sample,
                        move |w, cx| {
                            let _ = sample.update(cx, |form, cx| {
                                if let Some((at, point)) = form.playhead(cx) {
                                    form.at = at;
                                    form.feedback = None;
                                    form.frame.update(cx, |input, cx| {
                                        input.replace_all(point.frame.to_string(), w, cx)
                                    });
                                    cx.notify();
                                }
                            });
                        },
                    ))
                    .into_any_element(),
            ))
            .when_some(program_time, |v, text| {
                v.child(
                    div()
                        .pl(px(44. + size::GAP))
                        .text_size(px(size::label()))
                        .text_color(m.text_muted)
                        .font_features(crate::theme::number_features())
                        .child(text),
                )
            })
            .child(field(
                "Color",
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(swatches)
                    .child(
                        div().w(px(84.)).child(
                            Input::new(&self.color)
                                .xsmall()
                                .aria_label("Cue point color")
                                .disabled(blocked),
                        ),
                    )
                    .into_any_element(),
            ))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        crate::disclosure::Disclosure::new(
                            "cue-frame-precision",
                            self.precision,
                            "source frame",
                        )
                        .on_toggle({
                            let editor = cx.weak_entity();
                            move |_, cx| {
                                let _ = editor.update(cx, |f, cx| {
                                    f.precision = !f.precision;
                                    cx.notify();
                                });
                            }
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(size::label()))
                            .text_color(m.text_muted)
                            .child("Exact source frame"),
                    ),
            )
            .when(self.precision, |v| {
                v.child(field(
                    "Frame",
                    Input::new(&self.frame)
                        .small()
                        .aria_label("Source frame")
                        .disabled(blocked)
                        .into_any_element(),
                ))
            })
            .when_some(self.feedback.clone(), |v, message| {
                v.child(
                    div()
                        .id("cue-edit-feedback")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .text_size(px(size::text_small()))
                        .text_color(m.warning)
                        .child(message),
                )
            });
        let color = u32::from_str_radix(selected.trim().trim_start_matches('#'), 16)
            .ok()
            .filter(|_| selected.trim().trim_start_matches('#').len() == 6)
            .unwrap_or(self.row.marker.color);
        v_flex()
            .id("cue-point-editor")
            .size_full()
            .min_h_0()
            .capture_key_down(cx.listener(|form, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" && form.save_state == SaveState::Editing {
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.emit(Closed { removed: false });
                }
            }))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(crate::theme::metrics().row))
                    .px(px(size::INSET))
                    .gap(px(size::GAP))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(10.))
                            .rounded_full()
                            .bg(rgb(color)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(size::text_small()))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Edit cue point"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(size::label()))
                            .text_color(m.text_muted)
                            .child(self.segment.track.title.clone()),
                    ),
            )
            .child(body)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(m.line)
                    .px(px(size::INSET))
                    .py(px(6.))
                    .gap_1()
                    .child(action_button(
                        Button::new("remove-cue-point")
                            .ghost()
                            .small()
                            .label("Remove")
                            .text_color(m.danger),
                        blocked,
                        move |_, cx| {
                            let _ = remove.update(cx, |form, cx| form.save(true, cx));
                        },
                    ))
                    .child(div().flex_1())
                    .child(action_button(
                        Button::new("close-cue-point")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .accessibility_label("Cancel cue point edit"),
                        blocked,
                        move |_, cx| {
                            let _ = close.update(cx, |_, cx| cx.emit(Closed { removed: false }));
                        },
                    ))
                    .child(action_button(
                        Button::new("save-cue-point")
                            .primary()
                            .small()
                            .label(if blocked { "Saving…" } else { "Save" })
                            .accessibility_label("Save"),
                        blocked,
                        move |_, cx| {
                            let _ = save.update(cx, |form, cx| form.save(false, cx));
                        },
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{time_frame, timestamp};
    #[test]
    fn track_time_rounds_once_within_its_original_frame_interval() {
        let start = 80_123;
        let range = start..start + 44_100 * 90 * 60;
        for (text, offset) in [
            ("0:00", 0),
            ("0:00.005", 221),
            ("0:12.345", 544_415),
            ("73:16.5", 193_885_650),
        ] {
            assert_eq!(
                time_frame(text, &range, 44_100),
                Some(start + offset),
                "{text}"
            );
        }
        assert_eq!(time_frame("90:00.000", &range, 44_100), Some(range.end - 1));
        for text in [
            "90:00.001",
            "-1:00",
            "0:60",
            "1:03.1234",
            "1:",
            "0:NaN",
            "18446744073709551615:00",
        ] {
            assert_eq!(time_frame(text, &range, 44_100), None);
        }
        assert_eq!(
            timestamp(crate::timeline::frame_time(544_415, 44_100)),
            "0:12.345"
        );
    }
}
