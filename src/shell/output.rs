use super::Shell;
use crate::{
    audio::{Command, Endpoint, OutputPhase, OutputPolicy, TransportState},
    player::{Player, PlayerEvent},
    theme::{materials, size},
};
use gpui_kit::{
    base::RadioGroup,
    component::{
        Sizable, WindowExt, button::Button, h_flex, radio::Radio, scroll::ScrollableElement, v_flex,
    },
    prelude::*,
    *,
};

gpui_kit::actions!(audio_output, [ActivateOutputControl]);

pub(super) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateOutputControl,
            Some("AudioOutputControl"),
        )]);
    }
}

pub(super) struct AudioOutput {
    workspace: WeakEntity<Shell>,
    player: Entity<Player>,
    details_open: bool,
    _subscription: Subscription,
}

impl AudioOutput {
    /// The output choice and its state, for the Audio page of Settings.
    pub(super) fn new(
        workspace: WeakEntity<Shell>,
        player: Entity<Player>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            _subscription: cx.subscribe(&player, |_, _, event, cx| {
                if matches!(
                    event,
                    PlayerEvent::OutputChanged | PlayerEvent::StateChanged
                ) {
                    cx.notify();
                }
            }),
            player,
            details_open: false,
            workspace,
        })
    }

    fn select(&mut self, policy: OutputPolicy, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |shell, cx| {
            if shell.output_policy != policy {
                match shell
                    .transport
                    .sender()
                    .send(Command::SelectOutput(policy.clone()))
                {
                    Ok(()) => {
                        shell.output_policy = policy;
                        shell.schedule_save(cx);
                    }
                    Err(error) => w.push_notification(error.to_string(), cx),
                }
            }
        });
        cx.notify();
    }

    fn retry(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.player.read(cx).sender().send(Command::RetryOutput) {
            w.push_notification(error.to_string(), cx);
        }
    }

    fn choice(
        &self,
        policy: OutputPolicy,
        label: String,
        selected: bool,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let id = match &policy {
            OutputPolicy::SystemDefault => "audio-default".to_string(),
            OutputPolicy::Device { id, .. } => format!("audio-endpoint-{id}"),
        };
        let click = policy.clone();
        div()
            .key_context("AudioOutputControl")
            .when(!disabled, |d| {
                d.on_action(cx.listener(move |s, _: &ActivateOutputControl, w, cx| {
                    s.select(policy.clone(), w, cx);
                }))
            })
            .child(
                Radio::new(ElementId::Name(id.into()))
                    .w_full()
                    .small()
                    .py(px(4.))
                    .label(label)
                    .checked(selected)
                    .disabled(disabled)
                    .on_change(cx.listener(move |s, _, w, cx| s.select(click.clone(), w, cx))),
            )
    }
}

impl Render for AudioOutput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let route = &player.status.output;
        // The workspace saves an accepted selection even if the driver is still opening.
        let policy = self
            .workspace
            .upgrade()
            .map(|w| w.read(cx).output_policy.clone())
            .unwrap_or_else(|| route.policy.clone());
        let selected_id = match &policy {
            OutputPolicy::SystemDefault => None,
            OutputPolicy::Device { id, .. } => Some(id.as_str()),
        };
        let mut choices = RadioGroup::new("audio-output-policy")
            .flex()
            .flex_col()
            .px(px(3.))
            .py(px(2.))
            .aria_label("Output selection")
            .child(self.choice(
                OutputPolicy::SystemDefault,
                "Follow system default".into(),
                selected_id.is_none(),
                false,
                cx,
            ));
        if let OutputPolicy::Device { id, name } = &policy
            && !route.available.iter().any(|d| d.id == *id)
        {
            let availability = if route.phase == OutputPhase::Unavailable {
                "unavailable"
            } else {
                "saved selection"
            };
            choices = choices.child(self.choice(
                policy.clone(),
                format!("{name} ({availability})"),
                true,
                true,
                cx,
            ));
        }
        let mut names = std::collections::HashMap::new();
        for endpoint in &route.available {
            *names.entry(&endpoint.name).or_insert(0_u32) += 1;
        }
        let endpoint_label = |endpoint: &Endpoint| {
            if names.get(&endpoint.name).copied().unwrap_or_default() > 1 {
                format!("{} · {}", endpoint.name, endpoint.id)
            } else {
                endpoint.name.clone()
            }
        };
        for endpoint in &route.available {
            choices = choices.child(self.choice(
                OutputPolicy::Device {
                    id: endpoint.id.clone(),
                    name: endpoint.name.clone(),
                },
                endpoint_label(endpoint),
                selected_id == Some(endpoint.id.as_str()),
                false,
                cx,
            ));
        }
        let m = *materials(cx);
        let label = |id: &'static str, text: String| {
            let text = SharedString::from(text);
            div()
                .id(id)
                .role(Role::Label)
                // AccessKit exposes a Label's value as its Windows UIA name.
                .aria_value(text.clone())
                .text_size(px(size::text_small()))
                .text_color(m.text_muted)
                .child(text)
        };
        let active = route.active.as_ref();
        let active_label = active.map_or_else(
            || "None".to_owned(),
            |active| {
                let endpoint = route
                    .available
                    .iter()
                    .find(|e| e.id == active.endpoint.id)
                    .unwrap_or(&active.endpoint);
                endpoint_label(endpoint)
            },
        );
        let transition = match route.phase {
            _ if policy != route.policy => Some("Switching output…"),
            OutputPhase::Searching => Some("Finding output devices…"),
            OutputPhase::Switching => Some("Switching output…"),
            OutputPhase::Ready => None,
            OutputPhase::Unavailable => Some("Selected output unavailable"),
            OutputPhase::Failed => Some("Audio output failed"),
        };
        let mut details = v_flex().gap(px(4.));
        if player.status.track.is_some() {
            let intent = match player.status.playback_state() {
                TransportState::Playing | TransportState::Waiting => "Play",
                TransportState::Scrubbing => "Audition",
                TransportState::Paused => "Pause",
                TransportState::Stopped | TransportState::Finished => "Stop",
            };
            let rendering = if !player.status.output_advancing {
                "idle"
            } else if player.status.scrub.is_some() {
                "audition"
            } else {
                "program"
            };
            details = details.child(label(
                "output-activity",
                format!("Transport request: {intent} · Rendering: {rendering}"),
            ));
        }
        if let Some(active) = active {
            details = details.child(label(
                "output-mix",
                format!(
                    "{} Hz · {} channels · {}",
                    active.sample_rate, active.channels, active.sample_format
                ),
            ));
            let request = active
                .requested_buffer_frames
                .map_or_else(|| "device default".into(), |n| format!("{n} frames"));
            let actual = active
                .buffer_frames
                .map_or_else(|| "unknown".into(), |n| format!("{n} frames"));
            details = details.child(label(
                "output-period",
                format!("Buffer request: {request} · Reported callback period: {actual}"),
            ));
            if route.callback_frames > 0 {
                details = details.child(label(
                    "output-callback",
                    format!(
                        "Last callback: {} frames · Driver-reported xruns: {}",
                        route.callback_frames, route.xruns
                    ),
                ));
            }
            if let Some(us) = route.latency_us {
                details = details.child(label(
                    "output-latency",
                    format!("Estimated output latency: {:.1} ms", us as f64 / 1000.),
                ));
            }
            if let Some(frames) = route.queued_source_frames {
                details = details.child(label(
                    "output-decoder",
                    format!("Estimated decoded audio ahead: {frames} source frames"),
                ));
            }
        }
        if let Some(us) = route.switch_gap_us {
            details = details.child(label(
                "output-switch-gap",
                format!("Last callback handoff: {:.1} ms", us as f64 / 1000.),
            ));
        }
        let recovery = matches!(route.phase, OutputPhase::Failed | OutputPhase::Unavailable);
        let view = cx.weak_entity();
        let toggle = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |s, cx| {
                s.details_open = !s.details_open;
                cx.notify();
            });
        };
        v_flex()
            .gap(px(crate::theme::metrics().section))
            .child(
                div()
                    .id("audio-output-list")
                    .max_h(px(180.))
                    .child(choices)
                    .overflow_y_scrollbar(),
            )
            .child(
                v_flex()
                    .gap(px(size::GAP))
                    .child(
                        label(
                            "audio-output-active",
                            format!("Active output: {active_label}"),
                        )
                        .text_size(px(size::text()))
                        .text_color(m.text),
                    )
                    .when_some(transition, |d, text| {
                        d.child(
                            label("audio-output-transition", text.into()).text_color(if recovery {
                                m.warning
                            } else {
                                m.text_muted
                            }),
                        )
                    })
                    .when_some(route.detail.clone(), |d, text| {
                        d.child(label("audio-output-message", text))
                    }),
            )
            .when(recovery, |d| {
                d.child(
                    h_flex().child(
                        div()
                            .key_context("AudioOutputControl")
                            .on_action(
                                cx.listener(|s, _: &ActivateOutputControl, w, cx| s.retry(w, cx)),
                            )
                            .child(
                                Button::new("audio-output-retry")
                                    .small()
                                    .label("Retry output")
                                    .on_click(cx.listener(|s, _, w, cx| s.retry(w, cx))),
                            ),
                    ),
                )
            })
            .when(
                active.is_some() || route.switch_gap_us.is_some() || player.status.track.is_some(),
                |d| {
                    d.child(
                        v_flex()
                            .gap(px(size::GAP))
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .child(
                                        crate::disclosure::Disclosure::new(
                                            "output-details",
                                            self.details_open,
                                            "output details",
                                        )
                                        .on_toggle(toggle.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("output-details-label")
                                            .child("Output details")
                                            .on_click(move |_, w, cx| toggle(w, cx)),
                                    ),
                            )
                            .when(self.details_open, |d| d.child(details)),
                    )
                },
            )
    }
}
