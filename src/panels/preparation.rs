//! The Analysis panel: what is being analyzed now, what needs the listener,
//! and the one whole-library command. Finished work is history and leaves
//! the panel; each track row keeps its own result. Closing the pane drops
//! only its observation.
use super::{Home, Instances, Panel, PanelContent, PanelType, Router, Services, header};
use crate::{
    analysis_observation::{
        self as observe, Observer, Query, RequestAction, Snapshot, State, WorkloadAction,
    },
    catalog::{Catalog, CatalogEvent},
    musical_analysis::presentation::{self, Preparation},
    theme::{Materials, materials, size},
};
use analysis_core::{
    FocusedWorkload, ProblemTrack, RequestId, Scope, WorkloadObservation, WorkloadPage,
    WorkloadProgress, WorkloadQuery, WorkloadsObservation,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use std::{
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) static TYPE: PanelType = PanelType {
    key: "dekzer.analysis",
    title: "Analysis",
    home: Home::Trailing,
    instances: Instances::Single,
    minimum_content: |_| size(252., 130.),
    build: |services, _, _, cx| Rc::new(cx.new(|cx| AnalysisPanel::new(services, cx))),
};

gpui_kit::actions!(analysis_panel, [ActivateAnalysisControl]);
pub(crate) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateAnalysisControl,
            Some("AnalysisControl"),
        )]);
    }
}

/// A text command that Enter and Space activate even while global
/// shortcuts are bound.
pub(crate) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    leading_action(id, None, label, description, disabled, run)
}

/// [`action`] with a leading icon.
fn leading_action(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let run = Rc::new(run);
    let click = run.clone();
    h_flex()
        .min_w_0()
        .key_context("AnalysisControl")
        .on_action(move |_: &ActivateAnalysisControl, w, cx| {
            cx.stop_propagation();
            if !disabled {
                run(w, cx);
            }
        })
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .key_context("PanelIconButton")
                .when_some(icon, |b, icon| {
                    b.icon(Icon::new(icon).size(px(size::ICON_SMALL)))
                })
                .label(label)
                .accessibility_label(description)
                .disabled(disabled)
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    click(w, cx);
                }),
        )
}

pub(crate) fn show(pane: &Entity<Panel>, workload: Option<([u8; 16], RequestId)>, cx: &mut App) {
    let panel = pane
        .read(cx)
        .content
        .as_any()
        .downcast_ref::<Entity<AnalysisPanel>>()
        .cloned();
    if let Some(panel) = panel {
        panel.update(cx, |p, cx| p.focus_workload(workload, cx));
    }
}

/// Measured retained payload per analyzed track: a constant-size waveform
/// overview dominates. Used only for the Library estimate.
const BYTES_PER_TRACK: u64 = 448 << 10;
const STORAGE_CHOICES: [u64; 6] = [2, 5, 10, 25, 50, 100];
/// Rates average over this window so bursts of reuse or short files do not
/// swing the estimate.
const RATE_WINDOW: Duration = Duration::from_secs(120);
const RATE_SETTLE: Duration = Duration::from_secs(20);

/// Completed results of one running workload over time.
#[derive(Default)]
struct Rate {
    samples: VecDeque<(Instant, u64)>,
    /// When the result count last grew.
    advanced: Option<Instant>,
}

impl Rate {
    fn sample(&mut self, results: u64, now: Instant) {
        if self.samples.back().is_some_and(|(_, r)| results < *r) {
            self.samples.clear();
            self.advanced = None;
        }
        if self.samples.back().is_none_or(|(_, r)| results > *r) {
            self.advanced = Some(now);
        }
        self.samples.push_back((now, results));
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > RATE_WINDOW)
            && self.samples.len() > 2
        {
            self.samples.pop_front();
        }
    }

    /// Results per second, once enough time has passed to be credible and
    /// only while results keep arriving.
    fn per_second(&self, now: Instant) -> Option<f64> {
        let ((t0, r0), (t1, r1)) = (self.samples.front()?, self.samples.back()?);
        let elapsed = t1.duration_since(*t0);
        let stalled = now.saturating_duration_since(self.advanced?) >= RATE_SETTLE;
        (elapsed >= RATE_SETTLE && r1 > r0 && !stalled)
            .then(|| (r1 - r0) as f64 / elapsed.as_secs_f64())
    }
}

#[derive(Clone, Copy)]
enum WorkloadGroup {
    Open,
    Attention,
}

impl WorkloadGroup {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "work in progress",
            Self::Attention => "work needing attention",
        }
    }
}

struct AnalysisPanel {
    catalog: Entity<Catalog>,
    router: Entity<Router>,
    focus: FocusHandle,
    workloads: Option<(Entity<Observer>, Subscription)>,
    problems: Option<(Entity<Observer>, Subscription)>,
    /// Overview pages and the workload selected for detail.
    query: WorkloadQuery,
    problems_after: Option<i64>,
    pending: bool,
    notice: Option<String>,
    presented: bool,
    titles: HashMap<i64, String>,
    titled: Vec<i64>,
    lookup: Option<Task<()>>,
    library_tracks: Option<u64>,
    counting: Option<Task<()>>,
    /// Counts the library again when its tracks change.
    library_changes: Option<Subscription>,
    rates: HashMap<i64, Rate>,
    rate_expiry: Option<Task<()>>,
}

impl AnalysisPanel {
    fn new(services: &Services, cx: &mut Context<Self>) -> Self {
        Self {
            catalog: services.catalog.clone(),
            router: services.router.clone(),
            focus: cx.focus_handle(),
            workloads: None,
            problems: None,
            query: WorkloadQuery::default(),
            problems_after: None,
            pending: false,
            notice: None,
            presented: false,
            titles: HashMap::new(),
            titled: Vec::new(),
            lookup: None,
            library_tracks: None,
            counting: None,
            library_changes: None,
            rates: HashMap::new(),
            rate_expiry: None,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.presented {
            self.rate_expiry.take();
            self.rates.clear();
            self.workloads.take();
            self.problems.take();
            self.lookup.take();
            self.counting.take();
            self.library_changes.take();
            return;
        }
        let query = Query::Workloads(self.query);
        if let Some((o, _)) = &self.workloads {
            if o.read(cx).query() != Some(&query) {
                o.update(cx, |o, cx| o.replace(query, cx));
            }
        } else {
            let o = Observer::open(query, cx);
            let sub = cx.observe(&o, |panel, _, cx| {
                panel.observed(cx);
                cx.notify();
            });
            self.workloads = Some((o, sub));
            self.library_changes = Some(cx.subscribe(
                &self.catalog.clone(),
                |panel, _, event: &CatalogEvent, cx| {
                    if matches!(
                        event,
                        CatalogEvent::Content | CatalogEvent::Changed | CatalogEvent::Structure(_)
                    ) {
                        panel.count_library(cx);
                    }
                },
            ));
            self.count_library(cx);
        }
        match self.query.focused {
            Some((_, workload)) => {
                let query = Query::Problems {
                    workload,
                    after: self.problems_after,
                };
                if let Some((o, _)) = &self.problems {
                    o.update(cx, |o, cx| o.replace(query, cx));
                } else {
                    let o = Observer::open(query, cx);
                    let sub = cx.observe(&o, |panel, _, cx| {
                        panel.read_titles(cx);
                        cx.notify();
                    });
                    self.problems = Some((o, sub));
                }
            }
            None => {
                self.problems.take();
            }
        }
        cx.notify();
    }

    fn focus_workload(&mut self, workload: Option<([u8; 16], RequestId)>, cx: &mut Context<Self>) {
        self.query.focused = workload;
        self.problems_after = None;
        self.notice = None;
        self.refresh(cx);
    }

    fn snapshot<'a>(&'a self, cx: &'a App) -> Option<&'a WorkloadsObservation> {
        let (o, _) = self.workloads.as_ref()?;
        match o.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Workloads(w) => Some(w),
                _ => None,
            },
            _ => None,
        }
    }

    fn problem_page<'a>(&'a self, cx: &'a App) -> Option<(&'a [ProblemTrack], Option<i64>)> {
        let (o, _) = self.problems.as_ref()?;
        match o.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Problems(rows, next) => Some((rows, *next)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Sample throughput for running workloads and look up titles.
    fn observed(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut live = Vec::new();
        if let Some(s) = self.snapshot(cx) {
            let focused = match &s.focused {
                Some(FocusedWorkload::Open(w)) => Some(w),
                _ => None,
            };
            for w in s.open.iter().chain(s.library.as_ref()).chain(focused) {
                let r = &w.request;
                if r.sealed
                    && r.control == "active"
                    && !s.paused
                    && !s.foreground_busy
                    && !s.storage_blocked
                    && !r.retry_pending
                {
                    live.push((r.id.0, w.progress.results));
                }
            }
        }
        live.sort_unstable();
        live.dedup();
        if let Some(s) = self.snapshot(cx)
            && (self.query.open_page, self.query.attention_page)
                != (s.open_page.index, s.attention_page.index)
        {
            (self.query.open_page, self.query.attention_page) =
                (s.open_page.index, s.attention_page.index);
            self.refresh(cx);
        }
        self.rates.retain(|id, _| live.iter().any(|(l, _)| l == id));
        for (id, results) in live {
            self.rates.entry(id).or_default().sample(results, now);
        }
        self.expire_rates(cx);
        self.read_titles(cx);
    }

    fn expire_rates(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        // One deadline for the panel, including when worker events cease.
        self.rate_expiry = self
            .rates
            .values()
            .filter_map(|rate| {
                (rate.per_second(now).is_some()).then_some(rate.advanced? + RATE_SETTLE)
            })
            .min()
            .map(|deadline| {
                cx.spawn(async move |panel, cx| {
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = panel.update(cx, |panel, cx| {
                        panel.expire_rates(cx);
                        cx.notify();
                    });
                })
            });
    }

    fn read_titles(&mut self, cx: &mut Context<Self>) {
        let Some(catalog) = self.catalog.read(cx).instance else {
            return;
        };
        let mut ids: Vec<i64> = self
            .snapshot(cx)
            .map(|s| {
                s.running
                    .iter()
                    .filter(|r| r.key.catalog == catalog)
                    .map(|r| r.key.track)
                    .collect()
            })
            .unwrap_or_default();
        if let Some((rows, _)) = self.problem_page(cx) {
            ids.extend(rows.iter().map(|p| p.key.track));
        }
        ids.sort_unstable();
        ids.dedup();
        ids.truncate(analysis_core::REQUEST_OBSERVATION_PAGE);
        if ids == self.titled || ids.iter().all(|id| self.titles.contains_key(id)) {
            return;
        }
        let Some(store) = self.catalog.read(cx).handle() else {
            return;
        };
        self.titled = ids.clone();
        let names = store.call(move |s| s.analysis_titles(catalog, &ids));
        self.lookup = Some(cx.spawn(async move |panel, cx| {
            let result = names.await;
            let _ = panel.update(cx, |p, cx| {
                if let Ok(names) = result {
                    // Keep a small working set: running and shown tracks.
                    if p.titles.len() > 256 {
                        p.titles.clear();
                    }
                    p.titles.extend(names);
                    cx.notify();
                }
            });
        }));
    }

    fn count_library(&mut self, cx: &mut Context<Self>) {
        let (Some(catalog), Some(store)) = (
            self.catalog.read(cx).instance,
            self.catalog.read(cx).handle(),
        ) else {
            return;
        };
        let count = store.call(move |s| s.analysis_library_tracks(catalog));
        self.counting = Some(cx.spawn(async move |panel, cx| {
            let result = count.await;
            let _ = panel.update(cx, |p, cx| {
                p.library_tracks = result.ok();
                cx.notify();
            });
        }));
    }

    fn run(&mut self, task: Task<anyhow::Result<()>>, cx: &mut Context<Self>) {
        self.pending = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |p, cx| {
                p.pending = false;
                if let Err(error) = result {
                    p.notice = Some(format!("{error:#}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn workload_setting(&mut self, action: WorkloadAction, cx: &mut Context<Self>) {
        if !self.pending {
            let task = observe::workload(action, cx);
            self.run(task, cx);
        }
    }

    fn set_limit(&mut self, bytes: u64, cx: &mut Context<Self>) {
        self.workload_setting(WorkloadAction::StorageLimit(bytes), cx);
    }

    fn analyze_library(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(catalog) = self.catalog.read(cx).instance {
            Preparation::catalog(catalog, Scope::Library, "Library".into(), "Library")
                .analyze(false, w, cx);
        }
    }

    fn reveal(&self, track: i64, catalog: [u8; 16], w: &mut Window, cx: &mut App) {
        let router = self.router.clone();
        if let Some(browser) = router.read(cx).active() {
            browser.update(cx, |b, cx| {
                b.reveal_track(track, Some(catalog), &router, w, cx)
            });
        } else {
            w.push_notification("Open a Music Browser to show this track.", cx);
        }
    }
}

fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn tracks(n: u64) -> String {
    if n == 1 {
        "1 track".into()
    } else {
        format!("{} tracks", count(n))
    }
}

/// Sizes in the binary units Windows Explorer labels GB and MB.
fn gigabytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if gb >= 10. {
        format!("{gb:.0} GB")
    } else if gb >= 0.1 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64)
    }
}

fn remaining(seconds: f64) -> String {
    let minutes = (seconds / 60.).round() as u64;
    if seconds < 60. {
        "less than a minute left".into()
    } else if minutes < 60 {
        format!("about {minutes} min left")
    } else {
        let hours = seconds / 3600.;
        if hours < 10. {
            format!("about {hours:.1} h left")
        } else {
            format!("about {hours:.0} h left")
        }
    }
}

/// The workload's phase, in the listener's terms.
fn phase(w: &WorkloadObservation, s: &WorkloadsObservation) -> String {
    let p = &w.progress;
    let r = &w.request;
    let pause = if r.control == "paused" {
        Some("Workload paused")
    } else {
        s.paused.then_some("All analysis paused")
    };
    if !r.sealed {
        if let Some(reason) = pause {
            return format!("{reason} · {} found", count(p.bound));
        }
        return match p.discovered {
            Some(total) => format!("Finding tracks · {} of {}", count(p.bound), count(total)),
            None if p.bound > 0 => format!("Finding tracks · {} found", count(p.bound)),
            None => "Finding tracks…".into(),
        };
    }
    // Products finish in passes: waveforms first, summaries in pages behind
    // them. The share of finished products moves steadily; whole tracks
    // follow in the facts below.
    let done = format!(
        "{} · {}%",
        tracks(p.tracks),
        (fraction(p, true) * 100.).floor() as u32
    );
    if let Some(reason) = pause {
        format!("{reason} · {done}")
    } else if r.retry_pending {
        "Checking files again…".into()
    } else if p.running > 0 {
        format!("Analyzing {done}")
    } else if s.storage_blocked {
        format!("Waiting for storage · {done}")
    } else if s.foreground_busy {
        format!("Waiting for playback · {done}")
    } else if p.waiting > 0 {
        format!("Waiting · {done}")
    } else {
        done
    }
}

fn fraction(p: &WorkloadProgress, sealed: bool) -> f32 {
    if !sealed {
        return match p.discovered {
            Some(total) if total > 0 => p.bound as f32 / total as f32,
            _ => 0.,
        };
    }
    // Products that cannot be made are problems, not remaining work.
    let possible = p.results + p.results_pending;
    if possible == 0 {
        return 0.;
    }
    p.results as f32 / possible as f32
}

fn bar(f: f32, m: &Materials, tone: Hsla) -> Div {
    div()
        .h(px(3.))
        .w_full()
        .rounded(px(1.5))
        .bg(m.control)
        .child(
            div()
                .h_full()
                .rounded(px(1.5))
                .w(relative(f.clamp(0., 1.)))
                .bg(tone),
        )
}

/// Storage limits to offer; `above` keeps only those that add room.
fn limit_menu(
    panel: WeakEntity<AnalysisPanel>,
    budget: u64,
    above: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |mut menu, _, _| {
        let owner = panel.clone();
        menu = menu.item(
            PopupMenuItem::new("No limit")
                .checked(budget == analysis_core::UNLIMITED_STORAGE)
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |p, cx| {
                        p.set_limit(analysis_core::UNLIMITED_STORAGE, cx)
                    });
                }),
        );
        for gb in STORAGE_CHOICES {
            let bytes = gb << 30;
            if above && bytes <= budget {
                continue;
            }
            let panel = panel.clone();
            menu = menu.item(
                PopupMenuItem::new(format!("{gb} GB"))
                    .checked(budget == bytes)
                    .on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |p, cx| p.set_limit(bytes, cx));
                    }),
            );
        }
        menu
    }
}

/// Text that opens something, reachable by Tab and activated by click,
/// Enter or Space. The transparent border becomes the focus line without
/// shifting the text.
fn link(
    d: Stateful<Div>,
    label: String,
    m: &Materials,
    run: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    let run = Rc::new(run);
    let click = run.clone();
    let line = m.focus_line();
    d.role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .key_context("AnalysisControl")
        .on_action(move |_: &ActivateAnalysisControl, _, cx| {
            cx.stop_propagation();
            run(cx);
        })
        .on_click(move |_, _, cx| click(cx))
        .cursor_pointer()
        .mx(px(-3.))
        .px(px(2.))
        .rounded(px(4.))
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|d| d.border_color(line))
}

fn pause_icon(paused: bool) -> Icon {
    Icon::default().path(if paused {
        crate::assets::PLAYBACK_PLAY
    } else {
        crate::assets::PLAYBACK_PAUSE
    })
}

fn icon_action(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    disabled: bool,
    m: &Materials,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .size(px(26.))
        .key_context("PanelIconButton")
        .icon(
            Icon::new(icon)
                .size(px(size::ICON_SMALL))
                .text_color(m.text_muted),
        )
        .accessibility_label(label.clone())
        .tooltip(label)
        .disabled(disabled)
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            run(w, cx)
        })
}

impl AnalysisPanel {
    /// One unfinished workload: its name, phase, progress and controls.
    fn workload(
        &self,
        w: &WorkloadObservation,
        s: &WorkloadsObservation,
        expanded: bool,
        cx: &Context<Self>,
    ) -> Div {
        let m = *materials(cx);
        let p = &w.progress;
        let r = &w.request;
        let id = r.id.0 as u64;
        let name = presentation::workload_name(r, w.label.as_deref());
        let paused = r.control == "paused";
        let library = r.scope == Scope::Library;
        let panel = cx.weak_entity();
        let control = |action: RequestAction| {
            let panel = panel.clone();
            let (catalog, id) = (r.catalog, r.id);
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    if !p.pending {
                        let task = observe::control_request(catalog, id, action, cx);
                        p.run(task, cx);
                    }
                });
            }
        };
        let mut controls = h_flex().flex_shrink_0().gap(px(2.));
        if !library && !w.prioritized && !paused {
            controls = controls.child(icon_action(
                ("analysis-next", id),
                IconName::ArrowUpToLine,
                format!("Analyze {name} Next"),
                self.pending,
                &m,
                control(RequestAction::Prioritize),
            ));
        }
        // Global resume leaves individually paused requests on hold.
        if s.open_page.total > 1 || paused {
            let (verb, action) = if paused {
                ("Resume", RequestAction::Resume)
            } else {
                ("Pause", RequestAction::Pause)
            };
            controls = controls.child(icon_action(
                ("analysis-workload-pause", id),
                pause_icon(paused),
                format!("{verb} {name}"),
                self.pending,
                &m,
                control(action),
            ));
        }
        controls = controls.child(icon_action(
            ("analysis-cancel", id),
            IconName::X,
            format!("Stop analyzing {name}"),
            self.pending,
            &m,
            control(RequestAction::Cancel),
        ));
        let focus = (r.catalog, r.id);
        let open = panel.clone();
        let title = div()
            .id(("analysis-workload", id))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(size::text()))
            .text_color(m.text)
            .when(!expanded, |d| {
                link(d, format!("Show {name}"), &m, move |cx| {
                    let _ = open.update(cx, |p, cx| p.focus_workload(Some(focus), cx));
                })
                .hover(|d| d.text_color(m.accent))
            })
            .child(name.clone());
        let mut facts = Vec::new();
        // Whole tracks lag the products, so a leading zero would contradict
        // the moving percentage.
        if r.sealed && p.complete > 0 {
            facts.push(format!("{} ready", count(p.complete)));
        }
        if p.reused > 0 {
            facts.push(format!("{} reused", count(p.reused)));
        }
        if p.attention > 0 {
            facts.push(format!("{} need attention", count(p.attention)));
        }
        // Results that cannot be kept make any estimate meaningless.
        let full = s.storage_blocked;
        let rate = self
            .rates
            .get(&r.id.0)
            .and_then(|rate| rate.per_second(Instant::now()));
        if let Some(rate) = rate
            && !full
            && r.sealed
            && !paused
            && !s.paused
        {
            let per_track = w.products.len().max(1) as f64;
            let pending = p.results_pending;
            let per_minute = rate * 60. / per_track;
            facts.push(if per_minute >= 1. {
                format!("{per_minute:.0} tracks/min")
            } else {
                format!("{:.1} tracks/min", per_minute)
            });
            if pending > 0 && p.waiting + p.running > 0 {
                facts.push(remaining(pending as f64 / rate));
            }
        }
        let now: Vec<String> = s
            .running
            .iter()
            .filter(|t| t.workload == r.id)
            .filter_map(|t| self.titles.get(&t.key.track).cloned())
            .take(if expanded { 4 } else { 1 })
            .collect();
        let tone = if paused || s.paused {
            m.text_faint
        } else {
            m.accent
        };
        v_flex()
            .gap(px(5.))
            .py(px(size::GAP))
            .child(
                h_flex()
                    .gap(px(size::GAP))
                    .items_center()
                    .child(title)
                    .when(w.prioritized, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(size::label()))
                                .text_color(m.accent)
                                .child("Next"),
                        )
                    })
                    .child(controls),
            )
            .child(div().truncate().child(phase(w, s)))
            .child(bar(fraction(p, r.sealed), &m, tone))
            .when(!facts.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(size::label()))
                        .text_color(m.text_faint)
                        .child(facts.join(" · ")),
                )
            })
            .when(!now.is_empty() && !paused && !s.paused, |d| {
                d.child(
                    div()
                        .truncate()
                        .text_size(px(size::label()))
                        .text_color(m.text_faint)
                        .child(format!("Now: {}", now.join(", "))),
                )
            })
            .when_some(r.resolution_error.clone(), |d, reason| {
                d.child(
                    div()
                        .text_color(m.warning)
                        .child("The music could not be read.")
                        .id(("analysis-resolution", id))
                        .tooltip(move |w, cx| Tooltip::new(reason.clone()).build(w, cx)),
                )
            })
    }

    /// Shown on work that is losing results to the storage limit, with the
    /// command that fixes it.
    fn storage_warning(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let reason = if s.drive_space_low {
            "Free space on the analysis drive to resume."
        } else {
            "Storage is full"
        };
        h_flex()
            .gap(px(size::GAP))
            .items_center()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(size::ICON_SMALL))
                    .text_color(m.warning),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .id("analysis-storage-warning")
                    .role(Role::Status)
                    .aria_label(reason)
                    .when(!s.drive_space_low, |line| line.truncate())
                    .text_color(m.text)
                    .child(reason),
            )
            .when(!s.drive_space_low, |row| {
                row.child(
                    Button::new("analysis-raise-limit")
                        .ghost()
                        .xsmall()
                        .key_context("PanelIconButton")
                        .label("Raise Limit")
                        .accessibility_label("Raise the storage limit and retry")
                        .disabled(self.pending)
                        .dropdown_menu_with_anchor(
                            Anchor::TopRight,
                            limit_menu(cx.weak_entity(), s.storage_budget, true),
                        ),
                )
            })
    }

    /// A settled workload with tracks that could not be analyzed.
    fn attention(&self, w: &WorkloadObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let r = &w.request;
        let id = r.id.0 as u64;
        let name = presentation::workload_name(r, w.label.as_deref());
        let n = if r.resolution_error.is_some() {
            "The music could not be read".to_owned()
        } else {
            format!("{} could not be analyzed", tracks(w.progress.attention))
        };
        let (catalog, request) = (r.catalog, r.id);
        let panel = cx.weak_entity();
        let control = move |action: RequestAction| {
            let panel = panel.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    if !p.pending {
                        let task = observe::control_request(catalog, request, action, cx);
                        p.run(task, cx);
                    }
                });
            }
        };
        let open = cx.weak_entity();
        h_flex()
            .gap(px(size::GAP))
            .py(px(6.))
            .items_center()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(size::ICON_SMALL))
                    .text_color(m.warning),
            )
            .child(
                link(
                    v_flex().id(("analysis-problems", id)).flex_1().min_w_0(),
                    format!("Show problems in {name}"),
                    &m,
                    move |cx| {
                        let _ =
                            open.update(cx, |p, cx| p.focus_workload(Some((catalog, request)), cx));
                    },
                )
                .aria_description(n.clone())
                .child(div().truncate().text_color(m.text).child(name.clone()))
                .child(div().truncate().text_size(px(size::label())).child(n)),
            )
            .child(icon_action(
                ("analysis-retry", id),
                IconName::RotateCcw,
                format!("Retry {name}"),
                self.pending,
                &m,
                control(RequestAction::Retry),
            ))
            .child(icon_action(
                ("analysis-dismiss", id),
                IconName::X,
                format!("Dismiss problems in {name}"),
                self.pending,
                &m,
                control(RequestAction::Cancel),
            ))
    }

    /// The whole-library command, or the library workload while it runs.
    fn library(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        if let Some(w) = &s.library {
            return self.workload(w, s, false, cx);
        }
        let panel = cx.weak_entity();
        let estimate = self.library_tracks.map(|n| n * BYTES_PER_TRACK);
        let over = estimate.is_some_and(|e| e > s.storage_budget);
        let line = match self.library_tracks {
            Some(n) => format!("{} · already analyzed tracks are reused", tracks(n)),
            None => "Prepare every track in your collections.".into(),
        };
        v_flex()
            .gap(px(6.))
            .py(px(size::GAP))
            .child(
                div()
                    .text_size(px(size::text()))
                    .text_color(m.text)
                    .child("Library"),
            )
            .child(div().child(line))
            .when_some(estimate.filter(|_| over), |d, e| {
                d.child(div().text_color(m.warning).child(format!(
                    "Needs about {}; the storage limit is {}.",
                    gigabytes(e),
                    gigabytes(s.storage_budget)
                )))
            })
            .child(
                h_flex().child(
                    Button::new("analyze-library")
                        .small()
                        .key_context("PanelIconButton")
                        .icon(Icon::new(IconName::AudioWaveform).size(px(size::ICON_SMALL)))
                        .label("Analyze Library")
                        .disabled(self.pending || self.catalog.read(cx).instance.is_none())
                        .on_click(move |_, w, cx| {
                            let _ = panel.update(cx, |p, cx| p.analyze_library(w, cx));
                        }),
                ),
            )
    }

    fn storage(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let used = s.payload_bytes as f32 / s.storage_budget.max(1) as f32;
        let full = used >= 0.9;
        let panel = cx.weak_entity();
        let budget = s.storage_budget;
        let limited = budget != analysis_core::UNLIMITED_STORAGE;
        let label = if limited {
            format!(
                "Storage · {} of {}",
                gigabytes(s.payload_bytes),
                gigabytes(budget)
            )
        } else {
            format!("Analysis storage · {} used", gigabytes(s.payload_bytes))
        };
        v_flex()
            .gap(px(4.))
            .pt(px(size::GAP))
            .border_t_1()
            .border_color(m.line)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(size::GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if full { m.warning } else { m.text_faint })
                            .child(label),
                    )
                    .child(
                        Button::new("analysis-storage-limit")
                            .ghost()
                            .xsmall()
                            .key_context("PanelIconButton")
                            .label("Limit")
                            .accessibility_label("Change the storage limit")
                            .dropdown_menu_with_anchor(
                                Anchor::TopRight,
                                limit_menu(panel, budget, false),
                            ),
                    ),
            )
            .when(limited, |row| {
                row.child(bar(used, &m, if full { m.warning } else { m.text_faint }))
            })
    }

    fn header(
        &self,
        s: Option<&WorkloadsObservation>,
        context: header::HeaderContext,
        cx: &Context<Self>,
    ) -> Div {
        let m = *materials(cx);
        let (summary, detail) = match s {
            None => ("Analysis".to_owned(), String::new()),
            Some(s) if s.paused => ("All analysis paused".into(), String::new()),
            Some(s) if s.open_page.total == 0 => ("Nothing in progress".into(), String::new()),
            Some(s) => (
                {
                    let held = s.paused_total;
                    match (s.open_page.total - held, held) {
                        (active, 0) => format!("{active} in progress"),
                        (0, held) => format!("{held} paused"),
                        (active, held) => format!("{active} in progress · {held} paused"),
                    }
                },
                if s.foreground_busy {
                    "Waiting for playback".into()
                } else {
                    String::new()
                },
            ),
        };
        let paused = s.is_some_and(|s| s.paused);
        let parallel = s.map(|s| (s.parallel, s.lane_limit > 1));
        let panel = cx.weak_entity();
        let toggle = panel.clone();
        let pause_label = if paused {
            "Resume All Analysis"
        } else {
            "Pause All Analysis"
        };
        header::controls()
            .child(
                header::summary(summary.clone(), &m)
                    .id("analysis-summary")
                    .role(Role::Label)
                    .aria_value(summary),
            )
            .child(context.detail(detail, &m))
            .child(
                header::icon_button("analysis-pause-all")
                    .icon(
                        pause_icon(paused)
                            .size(px(size::ICON))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label(pause_label)
                    .tooltip(pause_label)
                    .selected(paused)
                    .disabled(s.is_none() || self.pending)
                    .on_click(move |_, _, cx| {
                        let _ = toggle.update(cx, |p, cx| {
                            p.workload_setting(WorkloadAction::Pause(!paused), cx)
                        });
                    }),
            )
            .when_some(parallel.filter(|(_, possible)| *possible), |d, (on, _)| {
                d.child(
                    header::icon_button("analysis-menu")
                        .icon(
                            Icon::new(IconName::Ellipsis)
                                .size(px(size::ICON))
                                .text_color(m.text_muted),
                        )
                        .accessibility_label("Analysis options")
                        .tooltip("Analysis options")
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                            let panel = panel.clone();
                            menu.item(
                                PopupMenuItem::new("Use More Processor Cores")
                                    .checked(on)
                                    .on_click(move |_, _, cx| {
                                        let _ = panel.update(cx, |p, cx| {
                                            p.workload_setting(WorkloadAction::Parallel(!on), cx)
                                        });
                                    }),
                            )
                        }),
                )
            })
    }

    fn page_controls(&self, page: WorkloadPage, group: WorkloadGroup, cx: &Context<Self>) -> Div {
        let label = group.label();
        let change = |index| {
            let panel = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    match group {
                        WorkloadGroup::Open => p.query.open_page = index,
                        WorkloadGroup::Attention => p.query.attention_page = index,
                    }
                    p.refresh(cx);
                });
            }
        };
        h_flex()
            .gap(px(size::GAP))
            .child(action(
                (label, 0usize),
                "Previous",
                format!("Previous page of {label}"),
                page.index == 0,
                change(page.index.saturating_sub(1)),
            ))
            .child(format!("{} / {}", page.index + 1, page.pages))
            .child(action(
                (label, 1usize),
                "Next",
                format!("Next page of {label}"),
                page.index + 1 >= page.pages,
                change(page.index + 1),
            ))
    }

    fn overview(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let others: Vec<_> = s
            .open
            .iter()
            .filter(|w| {
                s.library
                    .as_ref()
                    .is_none_or(|library| library.request.id != w.request.id)
            })
            .collect();
        let section = |id: &'static str, label: &str| {
            div()
                .id(id)
                .role(Role::Heading)
                .aria_label(label.to_owned())
                .pt(px(crate::theme::metrics().section - size::GAP))
                .text_size(px(size::label()))
                .text_color(m.text_faint)
                .child(label.to_owned())
        };
        let mut body = v_flex().child(self.library(s, cx));
        if s.storage_blocked {
            body = body.child(self.storage_warning(s, cx));
        }
        if !others.is_empty() || s.open_page.pages > 1 {
            body = body.child(section("analysis-in-progress", "In progress"));
            if s.open_page.pages > 1 {
                body = body.child(self.page_controls(s.open_page, WorkloadGroup::Open, cx));
            }
            for w in others {
                body = body.child(
                    div()
                        .border_t_1()
                        .border_color(m.line)
                        .child(self.workload(w, s, false, cx)),
                );
            }
        }
        if !s.attention.is_empty() {
            body = body.child(section(
                "analysis-needs-attention",
                &format!("Needs attention · {}", s.attention_page.total),
            ));
            if s.attention_page.pages > 1 {
                body =
                    body.child(self.page_controls(s.attention_page, WorkloadGroup::Attention, cx));
            }
            for w in &s.attention {
                body = body.child(self.attention(w, cx));
            }
        }
        body.child(div().h(px(crate::theme::metrics().section)))
            .child(self.storage(s, cx))
    }

    /// One workload on its own: its progress and the tracks that need the
    /// listener, with their reasons.
    fn detail(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let panel = cx.weak_entity();
        let back = leading_action(
            "analysis-back",
            Some(IconName::ChevronLeft),
            "All Analysis",
            "Show all analysis",
            false,
            move |_, cx| {
                let _ = panel.update(cx, |p, cx| p.focus_workload(None, cx));
            },
        );
        let mut body = v_flex().gap(px(4.)).child(h_flex().child(back));
        let w = match &s.focused {
            Some(FocusedWorkload::Open(w)) => {
                body = body.child(self.workload(w, s, true, cx));
                w
            }
            Some(FocusedWorkload::Attention(w)) => {
                body = body.child(self.attention(w, cx));
                w
            }
            state => {
                let message = if state.is_some() {
                    "This work is finished."
                } else {
                    "This workload is unavailable."
                };
                return body.child(
                    div()
                        .id("analysis-detail-status")
                        .role(Role::Status)
                        .aria_label(message)
                        .child(message),
                );
            }
        };
        // Products finish in passes, so a track count alone can stand still
        // while waveforms or summaries advance.
        if w.request.sealed {
            body = body.child(w.products.iter().fold(
                v_flex().gap(px(2.)).pb(px(size::GAP)),
                |list, p| {
                    list.child(
                        h_flex()
                            .gap(px(size::GAP))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(presentation::product(p.output)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(m.text_faint)
                                    .child(format!("{} of {}", count(p.ready), count(p.total))),
                            ),
                    )
                },
            ));
        }
        let Some((rows, next)) = self.problem_page(cx) else {
            return body;
        };
        if rows.is_empty() {
            return body;
        }
        body = body.child(
            div()
                .pt(px(size::GAP))
                .text_size(px(size::label()))
                .text_color(m.text_faint)
                .child("Could not be analyzed"),
        );
        let local = self.catalog.read(cx).instance == Some(w.request.catalog);
        for problem in rows {
            let track = problem.key.track;
            let catalog = problem.key.catalog;
            let name = self
                .titles
                .get(&track)
                .cloned()
                .unwrap_or_else(|| "Reading…".into());
            let reason = presentation::problem(&problem.state, problem.detail.as_deref());
            let detail = problem.detail.clone().unwrap_or_default();
            let panel = cx.weak_entity();
            body = body.child(
                h_flex()
                    .id(("analysis-problem", track as u64))
                    .gap(px(size::GAP))
                    .items_center()
                    .border_t_1()
                    .border_color(m.line)
                    .py(px(2.))
                    .child(div().flex_1().min_w_0().child(action(
                        ("reveal-analysis", track as u64),
                        name.clone(),
                        format!("Show {name} in the Music Browser"),
                        !local,
                        move |w, cx| {
                            let _ = panel.update(cx, |p, cx| p.reveal(track, catalog, w, cx));
                        },
                    )))
                    .child(
                        div()
                            .id(("analysis-reason", track as u64))
                            .flex_shrink_0()
                            .text_size(px(size::label()))
                            .text_color(m.text_faint)
                            .child(reason)
                            .when(!detail.is_empty(), |d| {
                                d.tooltip(move |w, cx| Tooltip::new(detail.clone()).build(w, cx))
                            }),
                    ),
            );
        }
        if let Some(after) = next {
            let panel = cx.weak_entity();
            body = body.child(h_flex().child(action(
                "analysis-more-problems",
                "More",
                "Show more tracks that could not be analyzed",
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| {
                        p.problems_after = Some(after);
                        p.refresh(cx);
                    });
                },
            )));
        }
        body
    }
}

impl Render for AnalysisPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let state = self.workloads.as_ref().map(|(o, _)| o.read(cx).state());
        let snapshot = self.snapshot(cx);
        let content = match (state, snapshot) {
            (_, Some(s)) => match self.query.focused {
                Some(_) => self.detail(s, cx),
                None => self.overview(s, cx),
            },
            (Some(State::Unavailable(error)), _) => {
                let panel = cx.weak_entity();
                let error = error.clone();
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("analysis-unavailable")
                            .child("Analysis is unavailable.")
                            .tooltip(move |w, cx| Tooltip::new(error.clone()).build(w, cx)),
                    )
                    .child(h_flex().child(action(
                        "refresh-analysis",
                        "Try Again",
                        "Read analysis status again",
                        false,
                        move |_, cx| {
                            let _ = panel.update(cx, |p, cx| {
                                p.workloads.take();
                                p.refresh(cx);
                            });
                        },
                    )))
            }
            _ => v_flex().child(
                crate::activity::Activity::running("preparation-loading", "Reading").large(),
            ),
        };
        v_flex()
            .id("analysis-panel")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(m.canvas)
            .text_size(px(size::text_small()))
            .text_color(m.text_muted)
            .child(
                v_flex()
                    .id("analysis-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(size::INSET))
                    .pb(px(size::INSET))
                    .child(
                        // A dedicated workspace keeps lines short enough to read.
                        v_flex()
                            .w_full()
                            .max_w(px(560.))
                            .children(
                                self.notice
                                    .clone()
                                    .map(|n| div().py(px(4.)).text_color(m.warning).child(n)),
                            )
                            .child(content),
                    ),
            )
    }
}

impl PanelContent for Entity<AnalysisPanel> {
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
        TYPE.title.into()
    }
    fn header(
        &self,
        context: header::HeaderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        Some(self.update(cx, |p, cx| {
            let snapshot = p.snapshot(cx);
            p.header(snapshot, context, cx).into_any_element()
        }))
    }
    fn set_presented(&self, value: bool, cx: &mut App) {
        self.update(cx, |p, cx| {
            if p.presented != value {
                p.presented = value;
                p.refresh(cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Rate, count, gigabytes, remaining, tracks};

    #[test]
    fn numbers_and_estimates_read_plainly() {
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(tracks(1), "1 track");
        assert_eq!(gigabytes(2 << 30), "2.0 GB");
        assert_eq!(gigabytes(22 << 30), "22 GB");
        assert_eq!(remaining(30.), "less than a minute left");
        assert_eq!(remaining(185.), "about 3 min left");
        assert_eq!(remaining(5400.), "about 1.5 h left");
        let mut rate = Rate::default();
        let start = Instant::now();
        rate.sample(0, start);
        assert_eq!(rate.per_second(start + Duration::from_secs(0)), None);
        rate.sample(60, start + Duration::from_secs(30));
        assert_eq!(rate.per_second(start + Duration::from_secs(30)), Some(2.));
        // Results that stop arriving withdraw the estimate.
        rate.sample(60, start + Duration::from_secs(55));
        assert_eq!(rate.per_second(start + Duration::from_secs(55)), None);
        // A restarted workload starts a new estimate.
        rate.sample(10, start + Duration::from_secs(56));
        assert_eq!(rate.per_second(start + Duration::from_secs(56)), None);
    }
}
