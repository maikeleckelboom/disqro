//! A viewport owns one metadata subscription. The open inspector belongs to
//! the occurrence that opened it, even when a playlist repeats a Track.
use super::*;
use crate::musical_analysis::previews::Preview;

/// The analysis state is still being read.
const READING: &str = "Reading…";
use crate::{
    analysis_observation::{Observer, Query, RequestAction, Snapshot, State},
    musical_analysis::presentation::{self, Preparation, TrackState, product},
    panels::{RouterEvent, preparation::action},
    theme::{Materials, size},
};
use analysis_core::{CatalogPreview, RequestId, TrackKey, TrackRequest, TrackSummary};
use gpui_kit::{base::Popover, component::v_flex};

#[derive(Default)]
pub(super) struct AnalysisCells {
    query: Option<Query>,
    watch: Option<(Entity<Observer>, Subscription)>,
    inspector: Option<(RowKey, Entity<Inspector>)>,
}

struct Inspector {
    key: TrackKey,
    title: String,
    products: Entity<Observer>,
    summary: Entity<Observer>,
    _subscriptions: [Subscription; 2],
    router: Option<Entity<crate::panels::Router>>,
    notice: Option<String>,
}

fn summary(observer: &Observer, key: TrackKey) -> Option<&TrackSummary> {
    if let State::Ready(s) = observer.state()
        && let Snapshot::Summary { tracks: rows, .. } = &s.data
    {
        rows.iter().find(|r| r.key == key)
    } else {
        None
    }
}

impl MusicTable {
    pub(crate) fn filtered_preparation(&self) -> Option<Preparation> {
        let Contents::Library(p) = &self.rows.data else {
            return None;
        };
        if !p.loaded || p.search.trim().is_empty() {
            return None;
        }
        let keys = if p.scope.keys_are_entries() {
            &p.playlist_tracks[..]
        } else {
            &p.keys
        };
        if keys.is_empty() || keys.len() > analysis_core::SELECTION_LIMIT {
            return None;
        }
        let mut ids = keys.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let count = ids.len();
        let noun = if count == 1 { "Track" } else { "Tracks" };
        Some(Preparation::catalog(
            p.catalog?,
            analysis_core::Scope::Selection(ids),
            format!("{count} filtered {}", noun.to_lowercase()),
            &format!("{count} Filtered {noun}"),
        ))
    }

    pub(super) fn analysis_selection(&self, row: usize, title: &str) -> Option<Preparation> {
        let mut ids: Vec<_> = self
            .target_indices(Some(row), None)
            .into_iter()
            .map(|i| match &self.rows.data {
                Contents::Library(p) if p.scope.keys_are_entries() => {
                    p.playlist_tracks.get(i).copied()
                }
                Contents::Library(p) => p.keys.get(i).copied(),
                Contents::Folder { .. } => self.folder_row(i).map(|row| row.id),
            })
            .collect::<Option<_>>()?;
        ids.sort_unstable();
        ids.dedup();
        let catalog = self.analysis_catalog()?;
        match ids.as_slice() {
            [id] => Some(Preparation::catalog(
                catalog,
                analysis_core::Scope::Track(*id),
                title.to_owned(),
                "Track",
            )),
            _ if (2..=analysis_core::SELECTION_LIMIT).contains(&ids.len()) => {
                let count = ids.len();
                Some(Preparation::catalog(
                    catalog,
                    analysis_core::Scope::Selection(ids),
                    format!("{count} selected tracks"),
                    &format!("{count} Tracks"),
                ))
            }
            _ => None,
        }
    }

    fn track_analysis_key(&self, row: usize) -> Option<TrackKey> {
        Some(TrackKey {
            catalog: self.analysis_catalog()?,
            track: self.catalog_row(row)?.id,
        })
    }

    pub(super) fn sync_analysis(&mut self, presented: bool, cx: &mut Context<TableState<Self>>) {
        let mut tracks: Vec<(i64, Option<CatalogPreview>)> = Vec::new();
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        let mut anchored = false;
        let catalog = self.analysis_catalog();
        if presented
            && self.context != ContextKind::Release
            && self.layout().has(Field::Analysis)
            && catalog.is_some()
        {
            for i in self
                .visible
                .clone()
                .take(analysis_core::TRACK_OBSERVATION_WINDOW)
            {
                if let Some(row) = self.catalog_row(i) {
                    if seen.insert(row.id) {
                        tracks.push((row.id, row.catalog_preview()));
                    }
                    if let Some((key, inspector)) = &self.analysis.inspector {
                        anchored |= self.rows.key(i).as_ref() == Some(key)
                            && Some(inspector.read(cx).key) == self.track_analysis_key(i);
                    }
                } else if self.folder_lookup_done(i)
                    && let Some(track) = self.rows.track(i)
                {
                    files.push((track.source.clone(), track.analysis_span()));
                }
            }
        }
        if !anchored {
            self.analysis.inspector.take();
        }
        let query = catalog
            .filter(|_| !tracks.is_empty() || !files.is_empty())
            .map(|catalog| Query::Summary {
                catalog,
                tracks,
                files,
            });
        if self.analysis.query == query {
            return;
        }
        self.analysis.query = query.clone();
        let Some(query) = query else {
            self.analysis.watch.take();
            return;
        };
        if let Some((watch, _)) = &self.analysis.watch {
            watch.update(cx, |o, cx| o.replace(query, cx));
        } else {
            let watch = Observer::open(query, cx);
            let sub = cx.observe(&watch, |_, _, cx| cx.notify());
            self.analysis.watch = Some((watch, sub));
        }
    }

    fn analysis_summary<'a>(&'a self, row: usize, cx: &'a App) -> Option<&'a TrackSummary> {
        let (observer, _) = self.analysis.watch.as_ref()?;
        summary(observer.read(cx), self.track_analysis_key(row)?)
    }

    fn file_activity<'a>(
        &'a self,
        track: &Track,
        cx: &'a App,
    ) -> Option<&'a analysis_core::FileActivity> {
        let observer = self.analysis.watch.as_ref()?.0.read(cx);
        let Query::Summary { files, .. } = observer.query()? else {
            return None;
        };
        let index = files
            .iter()
            .position(|(path, span)| *path == track.source && *span == track.analysis_span())?;
        let State::Ready(snapshot) = observer.state() else {
            return None;
        };
        let Snapshot::Summary { files, .. } = &snapshot.data else {
            return None;
        };
        files.get(index)
    }

    pub(super) fn preview_interests(
        &self,
        row: usize,
        track: &Track,
        cx: &App,
    ) -> Vec<analysis_core::PreviewLeaseId> {
        let mut interests = self
            .file_activity(track, cx)
            .map_or_else(Vec::new, |f| f.previews.clone());
        if let Some(Preview::Preparing(id)) = self.thumbnails.preview(track, self.catalog_row(row))
            && !interests.contains(id)
        {
            interests.push(*id);
        }
        interests
    }

    fn analysis_state(&self, row: usize, cx: &App) -> Result<TrackState, &'static str> {
        if self
            .analysis
            .watch
            .as_ref()
            .is_some_and(|(o, _)| matches!(o.read(cx).state(), State::Unavailable(_)))
        {
            return Err("Status unavailable");
        }
        if self.track_analysis_key(row).is_none() {
            if self.folder_lookup_failed() {
                return Err("Status unavailable");
            }
            if !self.folder_lookup_done(row) {
                return Err(READING);
            }
            let track = self.rows.track(row).ok_or("Status unavailable")?;
            if let Some(activity) = self.file_activity(track, cx) {
                if activity.paused {
                    return Err("Waveform preview paused");
                }
                if !activity.previews.is_empty() {
                    return Err("Preparing waveform preview");
                }
                if activity.playback {
                    return Err("Preparing playback waveform");
                }
            }
            return match self.thumbnails.preview(track, None) {
                Some(Preview::Unanalyzed) => Err("No waveform preview"),
                Some(_) => Err(self.thumbnails.label(track, None, true, cx)),
                None if self.unreadable.contains(&track.source) => Err("Status unavailable"),
                None => Err(READING),
            };
        }
        self.analysis_summary(row, cx)
            .map(TrackState::of)
            .ok_or(READING)
    }

    pub(super) fn analysis_label(&self, row: usize, cx: &App) -> String {
        self.analysis_state(row, cx)
            .map_or_else(str::to_owned, TrackState::label)
    }

    pub(super) fn analysis_cell(
        &self,
        row: usize,
        t: &Arc<Track>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let m = *materials(cx);
        let state = self.analysis_state(row, cx);
        let label = self.analysis_label(row, cx);
        let muted = div()
            .text_size(px(crate::theme::size::text_small()))
            .text_color(m.text_faint);
        let Some(key) = self.track_analysis_key(row) else {
            let interests = self.preview_interests(row, t, cx);
            if !interests.is_empty() {
                let track = t.clone();
                return action(
                    ("stop-row-preview", self.cell_id(row)),
                    "Stop preview",
                    format!("Stop preparing waveform preview for {}", t.title),
                    false,
                    move |_, cx| super::thumbnails::stop_previews(&track, &interests, cx),
                )
                .into_any_element();
            }
            return state_mark(state, &label, &m, ("analysis-state", self.cell_id(row)))
                .into_any_element();
        };
        let Some(anchor) = self.rows.key(row) else {
            return muted.into_any_element();
        };
        let id = self.cell_id(row);
        let open = self
            .analysis
            .inspector
            .as_ref()
            .is_some_and(|(a, _)| *a == anchor);
        let title = t.title.clone();
        let desc = format!("Analysis for {title}");
        let weak = cx.weak_entity();
        let open_anchor = anchor.clone();
        let change = move |opening: bool, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |table, cx| {
                let d = table.delegate_mut();
                if !opening {
                    if d.analysis
                        .inspector
                        .as_ref()
                        .is_some_and(|(a, _)| a == &open_anchor)
                    {
                        d.analysis.inspector.take();
                    }
                } else if let Some((watch, _)) = &d.analysis.watch
                    && d.rows
                        .position(&open_anchor)
                        .and_then(|i| d.track_analysis_key(i))
                        == Some(key)
                {
                    let watch = watch.clone();
                    let router = d.browser.upgrade().and_then(|b| b.read(cx).router.clone());
                    let inspector =
                        cx.new(|cx| Inspector::new(key, title.clone(), watch, router, cx));
                    d.analysis.inspector = Some((open_anchor.clone(), inspector));
                }
                cx.notify();
            });
        };
        let inspector = self
            .analysis
            .inspector
            .as_ref()
            .filter(|(a, _)| *a == anchor)
            .map(|(_, i)| i.clone());
        let focus = window
            .use_keyed_state(("analysis-trigger-focus", id), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let click = change.clone();
        Popover::new(("track-analysis-popup", id))
            .w_full()
            // Center the trigger on the row's text line.
            .h_full()
            .flex()
            .items_center()
            .offset(px(3.))
            .open(open)
            .on_open_change(move |open, w, cx| change(*open, w, cx))
            .trigger_with(move |expanded, _, _| {
                let target = focus.clone();
                let a11y = click.clone();
                v_flex()
                    .id(("track-analysis", id))
                    .role(Role::Button)
                    .track_focus(&focus)
                    .key_context("PanelIconButton")
                    .aria_label(desc.clone())
                    .aria_description(label.clone())
                    .aria_expanded(expanded)
                    .min_w_0()
                    .w_full()
                    .justify_center()
                    .h(px(26.))
                    .px(px(4.))
                    .text_size(px(crate::theme::size::text_small()))
                    .cursor_pointer()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(transparent_black())
                    .hover(|d| d.bg(m.hover))
                    .focus_visible(|d| d.border_color(m.focus_line()))
                    .on_mouse_down(MouseButton::Left, move |_, w, cx| target.focus(w, cx))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_a11y_action(AccessibleAction::Click, move |_, w, cx| {
                        a11y(!expanded, w, cx)
                    })
                    .child(state_mark(state, &label, &m, ("analysis-state", id)))
                    .into_any_element()
            })
            .content(move |_, _, _| div().children(inspector.clone()).into_any_element())
            .into_any_element()
    }
}

/// The resting cell stays quiet: a dash for nothing yet, a check for a
/// fully analyzed track, words only while something is happening or wrong.
fn state_mark(
    state: Result<TrackState, &'static str>,
    label: &str,
    m: &Materials,
    id: impl Into<ElementId>,
) -> Div {
    let line = || h_flex().min_w_0().gap(px(5.)).items_center();
    let words = |text: &str, color: Hsla| {
        line().child(div().truncate().text_color(color).child(text.to_owned()))
    };
    let icon = |name: IconName, color: Hsla| {
        Icon::new(name)
            .size(px(crate::theme::size::ICON_SMALL))
            .text_color(color)
    };
    match state {
        Err(text @ (READING | "Preparing waveform preview" | "Preparing playback waveform")) => {
            line().child(crate::activity::Activity::running(
                id,
                text.trim_end_matches('…'),
            ))
        }
        Err(text) => words(text, m.text_faint),
        Ok(TrackState::NotAnalyzed) => words("–", m.text_faint),
        Ok(TrackState::Analyzed) => line().child(icon(IconName::Check, m.text_faint)),
        Ok(TrackState::Partial | TrackState::Paused) => words(label, m.text_faint),
        Ok(TrackState::Waiting) => words(label, m.text_muted),
        Ok(TrackState::Problem(reason)) => line()
            .child(icon(IconName::TriangleAlert, m.warning))
            .child(div().truncate().text_color(m.text_muted).child(reason)),
        Ok(TrackState::Analyzing(fraction)) => v_flex()
            .min_w_0()
            .gap(px(3.))
            .child(div().truncate().text_color(m.text).child(label.to_owned()))
            .children(fraction.map(|f| {
                div()
                    .h(px(2.))
                    .w_full()
                    .rounded(px(1.))
                    .bg(m.control)
                    .child(div().h_full().w(relative(f.clamp(0., 1.))).bg(m.accent))
            })),
    }
}

impl Inspector {
    fn new(
        key: TrackKey,
        title: String,
        summary: Entity<Observer>,
        router: Option<Entity<crate::panels::Router>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let products = Observer::open(
            Query::Tracks {
                catalog: key.catalog,
                tracks: vec![key.track],
                before: None,
                page_size: 1,
            },
            cx,
        );
        let subs = [
            cx.observe(&products, |_, _, cx| cx.notify()),
            cx.observe(&summary, |_, _, cx| cx.notify()),
        ];
        Self {
            key,
            title,
            products,
            summary,
            _subscriptions: subs,
            router,
            notice: None,
        }
    }

    fn show_workload(&self, id: RequestId, cx: &mut App) {
        if let Some(router) = &self.router {
            router.update(cx, |_, cx| {
                cx.emit(RouterEvent::Analysis(Some((self.key.catalog, id))))
            });
        }
    }

    fn retry(&mut self, id: RequestId, cx: &mut Context<Self>) {
        let task = crate::analysis_observation::control_request(
            self.key.catalog,
            id,
            RequestAction::Retry,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = result.err().map(|e| format!("{e:#}"));
                cx.notify();
            });
        })
        .detach();
    }
}

/// One product's state for the inspector, with the stored diagnostic.
fn product_state(
    lead: Option<&TrackRequest>,
    retained: bool,
    paused: bool,
) -> (String, Option<String>) {
    if retained {
        return ("Ready".into(), None);
    }
    let Some(lead) = lead else {
        return ("Not analyzed".into(), None);
    };
    let detail = lead
        .resolution_error
        .clone()
        .or_else(|| lead.member.as_ref()?.activity.detail.clone());
    let text = match presentation::request_state(lead) {
        "running" | "queued" | "resolving" if paused => "Paused".into(),
        "running" => match presentation::fraction(lead) {
            Some(f) => format!("Analyzing {}%", (f * 100.).floor() as u32),
            None => "Analyzing".into(),
        },
        "queued" | "resolving" => "Waiting".into(),
        "paused" => "Paused".into(),
        "fulfilled" => "Not retained".into(),
        state @ ("unavailable" | "failed" | "outdated" | "canceled") => {
            return (
                presentation::problem(state, detail.as_deref()).into(),
                detail,
            );
        }
        _ => "Not analyzed".into(),
    };
    (text, None)
}

impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let weak = cx.weak_entity();
        let summary = summary(self.summary.read(cx), self.key);
        let paused = summary.is_some_and(|s| s.paused);
        let state = summary.map(TrackState::of);
        let target = Preparation::catalog(
            self.key.catalog,
            analysis_core::Scope::Track(self.key.track),
            self.title.clone(),
            "Track",
        );
        let mut body = v_flex()
            .id("track-analysis-inspector")
            .role(Role::Group)
            .aria_label(format!("Analysis for {}", self.title))
            .w(px(300.).min(w.viewport_size().width - px(16.)))
            .max_h(w.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .p(px(size::INSET))
            .gap(px(size::GAP))
            .bg(m.overlay)
            .rounded(px(size::radius()))
            .border_1()
            .border_color(m.control_line)
            .text_color(m.text_muted)
            .text_size(px(size::text_small()))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(size::text()))
                            .text_color(m.text)
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.title.clone()),
                    )
                    .child(match state {
                        Some(state) => div().child(state.label()),
                        None => div().child(crate::activity::Activity::running(
                            "inspector-reading",
                            "Reading",
                        )),
                    }),
            );
        let observed = match self.products.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Tracks(rows) => rows.first(),
                _ => None,
            },
            State::Unavailable(detail) => {
                body = body.child(detail.clone());
                None
            }
            _ => None,
        };
        let mut rows = v_flex()
            .gap(px(2.))
            .py(px(4.))
            .border_t_1()
            .border_color(m.line);
        for output in analysis_core::TRACK_PRODUCTS {
            let lead = observed.and_then(|row| row.products.iter().find(|r| r.output == output));
            let retained = summary.is_some_and(|s| s.retained.contains(&output));
            let (status, detail) = if observed.is_some() && summary.is_some() {
                product_state(lead, retained, paused)
            } else {
                (READING.into(), None)
            };
            // Marks match the Analysis column, so a quiet track reads quietly;
            // the accessible label keeps the words.
            let mark = if retained {
                div().child(
                    Icon::new(IconName::Check)
                        .size(px(size::ICON_SMALL))
                        .text_color(m.text_faint),
                )
            } else if status == "Not analyzed" {
                div().text_color(m.text_faint).child("–")
            } else if status == READING {
                div().child(crate::activity::Activity::running(
                    ("product-reading", output as usize),
                    "Reading",
                ))
            } else {
                div().text_color(m.text_muted).child(status.clone())
            };
            rows = rows.child(
                h_flex()
                    .id(("product-status", output as usize))
                    .role(Role::Label)
                    // AccessKit exposes a Label's value as its Windows UIA name.
                    .aria_value(format!("{} · {status}", product(output)))
                    .when_some(detail.clone(), |d, detail| d.aria_description(detail))
                    .h(px(24.))
                    .gap(px(size::GAP))
                    .child(div().flex_1().min_w_0().truncate().child(product(output)))
                    .child(mark.flex_shrink_0()),
            );
        }
        // The workload that owns the track's current activity, if any.
        let lead = summary.and_then(|s| s.lead.as_ref());
        let active = lead.filter(|r| {
            matches!(
                presentation::request_state(r),
                "running" | "queued" | "resolving" | "paused"
            )
        });
        let failed = lead.filter(|_| matches!(state, Some(TrackState::Problem(_))));
        let mut actions = h_flex().flex_wrap().gap(px(4.));
        // A finished track offers nothing, so the list ends without a rule.
        let mut any = true;
        match state {
            Some(TrackState::Problem(_)) => {
                if let Some(r) = failed {
                    let id = r.request;
                    let this = weak.clone();
                    actions = actions.child(action(
                        "retry-track",
                        "Retry",
                        format!("Retry analysis for {}", self.title),
                        false,
                        move |_, cx| {
                            let _ = this.update(cx, |i, cx| i.retry(id, cx));
                        },
                    ));
                } else {
                    any = false;
                }
            }
            Some(s) if s.can_analyze() => {
                let (now, next) = (target.clone(), target.clone());
                actions = actions
                    .child(action(
                        "analyze-track",
                        "Analyze",
                        format!("Analyze {}", self.title),
                        false,
                        move |w, cx| now.analyze(false, w, cx),
                    ))
                    .child(action(
                        "analyze-track-next",
                        "Analyze Next",
                        format!("Analyze {} next", self.title),
                        false,
                        move |w, cx| next.analyze(true, w, cx),
                    ));
            }
            Some(TrackState::Waiting | TrackState::Paused) => {
                actions = actions.child(action(
                    "analyze-track-next",
                    "Analyze Next",
                    format!("Analyze {} next", self.title),
                    false,
                    move |w, cx| target.analyze(true, w, cx),
                ));
            }
            _ => any = false,
        }
        if let Some(r) = active.or(failed) {
            any = true;
            let id = r.request;
            let this = weak.clone();
            actions = actions.child(action(
                "show-analysis-workload",
                "Show in Analysis",
                "Show this work in the Analysis panel",
                self.router.is_none(),
                move |_, cx| {
                    let _ = this.update(cx, |i, cx| i.show_workload(id, cx));
                },
            ));
        }
        body.child(rows.when(any, |rows| rows.border_b_1()))
            .when(any, |body| body.child(actions))
            .children(
                self.notice
                    .clone()
                    .map(|n| div().text_color(m.warning).child(n)),
            )
    }
}
