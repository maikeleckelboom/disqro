//! Cue Points: pads for playing cues and a chronological list for preparing
//! them, over the player's Track or Full CD snapshot. A cue starts on press.
//! Edits open in a sheet below the cues, so every cue stays playable while
//! one is edited.
use super::{
    editor::{Form, action_button, timestamp},
    *,
};
use crate::store::markers::automatic_name;
use crate::{
    panels::{Home, Instances, Panel, PanelContent, PanelRequest, PanelType, header},
    theme::{Materials, materials, size},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    menu::ContextMenuExt,
    v_flex,
};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

pub(crate) static TYPE: PanelType = PanelType {
    key: "dekzer.cue-points",
    title: "Cue Points",
    instances: Instances::Single,
    home: Home::Trailing,
    minimum_content: |_| size(244., 156.),
    build: |services, record, _, cx| {
        Rc::new(cx.new(|cx| CuePoints::new(&services.player, record.state(), cx)))
    },
};

/// A bank is two rows of four pads, as on a performance pad controller.
const BANK_COLUMNS: usize = 4;
const BANK_PADS: usize = 2 * BANK_COLUMNS;
const PAD_HEIGHT: f32 = 50.;
/// A pad narrower than this shows its number and time without its name.
const NARROW_PAD: f32 = 84.;
const NARROW_PAD_HEIGHT: f32 = 44.;
const PAD_GAP: f32 = 6.;
/// The inset of a pad's content from its edges.
const PAD_INSET: f32 = 8.;
/// The space between a cue's number and its name.
const NUMERAL_GAP: f32 = 6.;
/// The list's number column, wide enough for three digits.
const NUMBER_COLUMN: f32 = 22.;
/// A list row's width around its name and time: the row insets and gap, the
/// edit button, the row button's padding, the number column and two gaps.
const ROW_CHROME: f32 = 8. + 4. + 24. + 20. + NUMBER_COLUMN + 16.;
const STATUS_HEIGHT: f32 = 28.;
/// Below this content height an open editor takes the space of the status
/// line and the cues, so its fields stay usable at the dock minimum.
const COMPACT_EDIT_HEIGHT: f32 = 280.;

pub(crate) fn edit_in_panel(
    pane: &Entity<Panel>,
    at: MarkerContext,
    row: ProjectedMarker,
    window: &mut Window,
    cx: &mut App,
) {
    let panel = pane
        .read(cx)
        .content
        .as_any()
        .downcast_ref::<Entity<CuePoints>>()
        .cloned();
    if let Some(panel) = panel {
        panel.update(cx, |p, cx| p.edit(row, at, window, cx));
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    /// Show the chronological list instead of pads.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    list: bool,
}

struct SettingsChanged;
impl EventEmitter<SettingsChanged> for CuePoints {}

struct CuePoints {
    settings: Settings,
    player: Entity<Player>,
    focus: FocusHandle,
    form: Option<Entity<Form>>,
    edit_focus: Rc<crate::disclosure::VirtualFocus<i64>>,
    /// The panel's width, for what a pad or row has room to show.
    width: Rc<Cell<f32>>,
    /// The bank of pads in view and the scope it pages through.
    bank: usize,
    bank_scope: Option<(PathBuf, Range<usize>)>,
    /// Set once the view has moved to an accepted create's bank.
    followed_create: bool,
    /// A cue whose bank the next render brings into view.
    reveal: Option<i64>,
    /// The panel's content height, for the compact editor.
    height: Rc<Cell<f32>>,
    /// Redraws the current section when playback reaches the next cue.
    crossing: Option<(u64, Task<()>)>,
}

/// How a cue stands relative to the published snapshot and the transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Ready,
    /// A press is verifying and preparing a cold destination.
    Arming,
    /// An accepted update shows its provisional values.
    Saving,
    Removing,
    /// An accepted create waits for its allocated name and color.
    Adding,
}

/// One cue as the panel shows it.
#[derive(Clone)]
struct Entry {
    /// The published row a press plays and a menu edits.
    row: Option<ProjectedMarker>,
    segment: usize,
    key: u64,
    number: Option<usize>,
    name: SharedString,
    /// The listener named this cue. An automatic name restates its number.
    authored: bool,
    color: Option<u32>,
    /// Program time in nanoseconds.
    time: u64,
    status: Status,
}

impl Entry {
    fn id(&self) -> Option<i64> {
        self.row.as_ref().map(|row| row.marker.id)
    }

    fn playable(&self) -> bool {
        self.row.is_some() && matches!(self.status, Status::Ready | Status::Arming)
    }
}

/// The published cues in `scope` with accepted writes applied provisionally,
/// in program order. `at` maps a segment's source frame to program time.
fn entries<'a>(
    snapshot: &ProgramMarkers,
    scope: &Range<usize>,
    arming: Option<(usize, i64)>,
    pending: impl Iterator<Item = (usize, &'a PendingChange)>,
    at: impl Fn(usize, usize) -> u64,
) -> Vec<Entry> {
    let mut list: Vec<Entry> = row_range(snapshot, scope.clone())
        .map(|i| {
            let row = &snapshot.markers[i];
            Entry {
                row: Some(row.clone()),
                segment: row.segment,
                key: row.marker.id as u64,
                number: Some(row.number),
                name: row.name().into_owned().into(),
                authored: row.authored(),
                color: Some(row.marker.color),
                time: row.time,
                status: if arming == Some((row.segment, row.marker.id)) {
                    Status::Arming
                } else {
                    Status::Ready
                },
            }
        })
        .collect();
    let mut created = 0;
    for (segment, change) in pending {
        if !scope.contains(&segment) {
            continue;
        }
        let at = |frame: usize| at(segment, frame);
        fn find(list: &mut [Entry], id: i64) -> Option<&mut Entry> {
            list.iter_mut().find(|e| e.id() == Some(id))
        }
        match change {
            PendingChange::Create { frame } => {
                created += 1;
                list.push(Entry {
                    row: None,
                    segment,
                    key: u64::MAX - created,
                    number: None,
                    name: "Adding…".into(),
                    authored: false,
                    color: None,
                    time: at(*frame),
                    status: Status::Adding,
                });
            }
            PendingChange::Update {
                id,
                frame,
                name,
                color,
            } => {
                if let Some(entry) = find(&mut list, *id) {
                    entry.authored = !automatic_name(name);
                    entry.name = match entry.number {
                        Some(n) if !entry.authored => format!("Cue {n}").into(),
                        _ => name.clone().into(),
                    };
                    entry.color = Some(*color);
                    entry.time = at(*frame);
                    entry.status = Status::Saving;
                }
            }
            PendingChange::Remove { id } => {
                if let Some(entry) = find(&mut list, *id) {
                    entry.status = Status::Removing;
                }
            }
        }
    }
    list.sort_by_key(|e| (e.segment, e.time));
    list
}

fn mix(base: Hsla, ink: Hsla, amount: f32) -> Hsla {
    let (a, b) = (Rgba::from(base), Rgba::from(ink));
    Rgba {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: 1.,
    }
    .into()
}

/// The cue's number set in its color, the number and color its waveform
/// flag carries, lifted slightly to read on the pad's tint. A cue still
/// being added has no number yet.
fn numeral(entry: &Entry, m: &Materials) -> Div {
    let text = entry.number.map_or("·".into(), |n| n.to_string());
    div()
        .flex_shrink_0()
        .text_color(
            entry
                .color
                .map_or(m.text_faint, |c| mix(rgb(c).into(), m.text, 0.15)),
        )
        .text_size(px(size::text_small()))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(crate::theme::number_features())
        .child(text)
}

/// Whether `text` overflows `room` logical pixels and so is cut short.
fn cut_short(
    text: &SharedString,
    text_size: f32,
    weight: FontWeight,
    room: f32,
    w: &Window,
) -> bool {
    f32::from(crate::theme::label_width_weighted(
        text.clone(),
        px(text_size),
        weight,
        w,
    )) > room
}

/// Banks page through the cues eight at a time in time order. The last bank
/// always has an empty pad, so a full bank is followed by an empty one.
fn bank_count(pads: usize) -> usize {
    pads / BANK_PADS + 1
}

/// A, B, … Z, AA, AB, …
fn bank_label(bank: usize) -> String {
    let mut n = bank + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    letters.iter().rev().collect()
}

/// Pads show whole seconds. The list, tooltips and editor keep milliseconds.
fn pad_time(nanos: u64) -> String {
    let s = nanos / 1_000_000_000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl CuePoints {
    fn new(player: &Entity<Player>, settings: Settings, cx: &mut Context<Self>) -> Self {
        cx.subscribe(player, |_, _, e, cx| {
            if matches!(
                e,
                PlayerEvent::WaveChanged
                    | PlayerEvent::TrackChanged
                    | PlayerEvent::MarkersChanged
                    | PlayerEvent::CueActivity
                    | PlayerEvent::StateChanged
            ) {
                cx.notify();
            }
        })
        .detach();
        Self {
            settings,
            player: player.clone(),
            focus: cx.focus_handle(),
            form: None,
            edit_focus: Default::default(),
            width: Rc::new(Cell::new(f32::INFINITY)),
            bank: 0,
            bank_scope: None,
            followed_create: false,
            reveal: None,
            height: Rc::new(Cell::new(f32::INFINITY)),
            crossing: None,
        }
    }

    fn edit(
        &mut self,
        row: ProjectedMarker,
        at: MarkerContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !at.current() {
            return;
        }
        if let Some(form) = &self.form {
            if form.read(cx).editing(row.marker.id) {
                form.update(cx, |form, cx| form.focus_name(window, cx));
                return;
            }
            if form.read(cx).writing() {
                self.player.update(cx, |_, cx| {
                    cx.emit(PlayerEvent::Notice(
                        "Wait for the cue point to finish saving.".into(),
                    ))
                });
                return;
            }
        }
        self.reveal = Some(row.marker.id);
        let restore = self.edit_focus.handle(row.marker.id, cx);
        let form = Form::open(&self.player, at, row, window, cx);
        cx.subscribe_in(
            &form,
            window,
            move |p, form, closed: &editor::Closed, w, cx| {
                if p.form.as_ref() != Some(form) {
                    return;
                }
                p.form = None;
                // A save can finish after the listener moves to another panel.
                if p.focus.contains_focused(w, cx) {
                    if closed.removed {
                        p.focus.focus(w, cx);
                    } else {
                        restore.focus(w, cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn set_list(&mut self, list: bool, cx: &mut Context<Self>) {
        if self.settings.list != list {
            self.settings.list = list;
            cx.emit(SettingsChanged);
            cx.notify();
        }
    }

    /// Redraw when playback reaches the next cue, so the current section
    /// follows. `next` is that cue's key and its distance in nanoseconds. A
    /// seek or pause redraws first and replaces or drops the timer.
    fn follow_crossing(&mut self, next: Option<(u64, u64)>, cx: &mut Context<Self>) {
        let Some((target, delay)) = next.filter(|&(_, delay)| delay > 0) else {
            self.crossing = None;
            return;
        };
        if self.crossing.as_ref().is_some_and(|(t, _)| *t == target) {
            return;
        }
        let task = cx.spawn(async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_nanos(delay) + Duration::from_millis(4))
                .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.crossing = None;
                cx.notify();
            });
        });
        self.crossing = Some((target, task));
    }

    fn view_choice(&self, cx: &mut Context<Self>) -> Div {
        let m = *materials(cx);
        let mut choice = h_flex().flex_shrink_0();
        for (list, id, icon, label) in [
            (false, "cue-view-pads", IconName::LayoutGrid, "Pads"),
            (true, "cue-view-list", IconName::List, "List"),
        ] {
            let selected = self.settings.list == list;
            let panel = cx.weak_entity();
            choice = choice.child(action_button(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .w(px(26.))
                    .h(px(24.))
                    .icon(icon)
                    .text_color(if selected { m.text } else { m.text_faint })
                    .selected(selected)
                    .when(selected, |b| b.bg(m.selected))
                    .when(!selected, |b| b.bg(transparent_black()))
                    .tooltip(label)
                    .accessibility_label(format!("Show cue {}", label.to_lowercase())),
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| p.set_list(list, cx));
                },
            ));
        }
        choice
    }
}

/// A press plays the cue at once. Enter and Space do the same from the keyboard.
fn on_press(
    player: &WeakEntity<Player>,
    at: &Option<MarkerContext>,
    row: &ProjectedMarker,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let (player, at, row) = (player.clone(), at.clone(), row.clone());
    move |_, cx| {
        if let Some(at) = &at {
            let _ = player.update(cx, |p, cx| p.go_to_marker(at.clone(), &row, cx));
        }
    }
}

/// A shared control action.
type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// A cue control that plays on press rather than on release.
fn pressable(
    button: Button,
    enabled: bool,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let press = Rc::new(press);
    let key = press.clone();
    div()
        .key_context("CuePointControl")
        .on_action(move |_: &editor::ActivateCuePointControl, window, cx| {
            cx.stop_propagation();
            if enabled {
                key(window, cx);
            }
        })
        .child(
            button
                .disabled(!enabled)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if enabled {
                        press(window, cx);
                    }
                }),
        )
}

/// F2 on a focused cue opens its editor, the keyboard path to the pad menu's
/// Edit Cue Point.
fn editable(
    control: Div,
    panel: &WeakEntity<CuePoints>,
    at: &Option<MarkerContext>,
    row: &ProjectedMarker,
) -> Div {
    let (panel, at, row) = (panel.clone(), at.clone(), row.clone());
    control.on_action(move |_: &editor::EditCuePointControl, w, cx| {
        cx.stop_propagation();
        if let Some(at) = &at {
            let _ = panel.update(cx, |p, cx| p.edit(row.clone(), at.clone(), w, cx));
        }
    })
}

struct Shown<'a> {
    m: &'a Materials,
    window: &'a Window,
    full: bool,
    program: &'a crate::timeline::Program,
    lit: Option<u64>,
    editing: Option<i64>,
    at: &'a Option<MarkerContext>,
    player: &'a WeakEntity<Player>,
    strong: &'a Entity<Player>,
}

impl Shown<'_> {
    /// Disc time in Full CD, otherwise time from the track start.
    fn elapsed(&self, entry: &Entry) -> u64 {
        if self.full {
            entry.time
        } else {
            entry.time - self.program.segments[entry.segment].time.start
        }
    }

    fn time(&self, entry: &Entry) -> String {
        timestamp(self.elapsed(entry))
    }

    fn description(&self, entry: &Entry) -> String {
        let time = self.time(entry);
        match entry.status {
            Status::Adding => format!("Adding cue point at {time}"),
            Status::Removing => format!("Removing {} · {time}", entry.name),
            Status::Saving => format!("Saving {} · {time}", entry.name),
            _ => format!("{} · {time}", entry.name),
        }
    }

    /// A write in flight is the exceptional state a tooltip explains.
    fn exceptional(entry: &Entry) -> bool {
        matches!(
            entry.status,
            Status::Adding | Status::Saving | Status::Removing
        )
    }

    /// An occupied pad. Its content is anchored to the upper left: the
    /// number in the cue's color with an authored name beside it, and the
    /// time beneath. An automatic name restates the number, so the pad shows
    /// the number alone. `width` is the pad's width in logical pixels.
    fn pad(
        &self,
        entry: &Entry,
        focus: Option<FocusHandle>,
        width: f32,
        panel: &WeakEntity<CuePoints>,
        cx: &App,
    ) -> AnyElement {
        let m = self.m;
        let narrow = width < NARROW_PAD;
        let tint = entry.color.map_or(m.text_faint, |c| rgb(c).into());
        let lit = self.lit == Some(entry.key);
        let editing = entry.id().is_some() && entry.id() == self.editing;
        let pressed = mix(m.canvas, tint, 0.5);
        let variant = ButtonCustomVariant::new(cx)
            .color(tint)
            .foreground(m.text)
            .hover(mix(m.canvas, tint, 0.3))
            .active(pressed);
        // A pad at rest is its color alone. The current section and the cue
        // being edited take an outline.
        let border = if editing {
            m.text
        } else if lit {
            tint
        } else {
            transparent_black()
        };
        let segment = &self.program.segments[entry.segment];
        let chapter = self.full.then(|| segment.track.display_number()).flatten();
        let named = (entry.authored && !narrow) || entry.status == Status::Adding;
        let truncated = named && {
            let number = entry.number.map_or(0., |n| {
                let n = SharedString::from(n.to_string());
                f32::from(crate::theme::label_width_weighted(
                    n,
                    px(size::text_small()),
                    FontWeight::SEMIBOLD,
                    self.window,
                )) + NUMERAL_GAP
            });
            cut_short(
                &entry.name,
                size::text_small(),
                FontWeight::MEDIUM,
                width - 2. * PAD_INSET - 2. - number,
                self.window,
            )
        };
        let content = v_flex()
            .size_full()
            .min_w_0()
            .items_start()
            .justify_between()
            .py(px(if narrow { 5. } else { 6. }))
            .px(px(if narrow { PAD_INSET - 1. } else { PAD_INSET }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(NUMERAL_GAP))
                    .when(entry.number.is_some(), |line| line.child(numeral(entry, m)))
                    .when(named, |line| {
                        line.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(size::text_small()))
                                .font_weight(FontWeight::MEDIUM)
                                .when(entry.status == Status::Adding, |name| {
                                    name.text_color(m.text_muted)
                                })
                                .child(entry.name.clone()),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .text_size(px(size::label()))
                    .font_features(crate::theme::number_features())
                    .child(
                        div()
                            .text_color(m.text_muted)
                            .child(pad_time(self.elapsed(entry))),
                    )
                    // Full CD numbers cues by chapter, so the pad names it.
                    .when_some(chapter.filter(|_| !narrow), |row, n| {
                        row.child(
                            div()
                                .ml_auto()
                                .text_color(m.text_faint)
                                .child(format!("{n:02}")),
                        )
                    }),
            );
        // The pad shows its number, name and time. A tooltip carries only what
        // it cannot: a name it hides or cuts short, or a write in flight.
        let tooltip = if Self::exceptional(entry) {
            Some(self.description(entry))
        } else if entry.authored && (narrow || truncated) {
            Some(entry.name.to_string())
        } else {
            None
        };
        let label = match &entry.row {
            Some(_) if entry.playable() => format!("Play {}", entry.name),
            _ => self.description(entry),
        };
        let button = Button::new(("cue-pad", entry.key))
            .custom(variant)
            .w_full()
            .h(px(if narrow {
                NARROW_PAD_HEIGHT
            } else {
                PAD_HEIGHT
            }))
            .p_0()
            .rounded(px(size::radius()))
            .border_1()
            .border_color(border)
            .when(lit, |b| b.bg(mix(m.canvas, tint, 0.27)))
            .when(entry.status == Status::Arming, |b| b.bg(pressed))
            .when(
                matches!(entry.status, Status::Saving | Status::Adding),
                |b| b.opacity(0.7),
            )
            .when(entry.status == Status::Removing, |b| b.opacity(0.38))
            .when_some(focus, |b, focus| b.track_focus(&focus))
            .accessibility_label(label)
            .when_some(tooltip, |b, tooltip| b.tooltip(tooltip))
            .child(content);
        let Some(row) = entry.row.clone().filter(|_| entry.playable()) else {
            return pressable(button, false, |_, _| {}).into_any_element();
        };
        let press = on_press(self.player, self.at, &row);
        let player = self.strong.clone();
        editable(
            pressable(button, self.at.is_some(), press),
            panel,
            self.at,
            &row,
        )
        .id(("cue-pad-menu", entry.key))
        .context_menu(move |menu, window, cx| {
            Player::cue_context_menu(&player, menu, &row, window, cx)
        })
        .into_any_element()
    }

    /// An unoccupied pad. A press adds a cue at the playhead, where the
    /// listener's hand already is, and the cue takes its place in time order.
    fn empty_pad(&self, index: usize, narrow: bool, add: Option<Action>, cx: &App) -> AnyElement {
        let m = self.m;
        let enabled = add.is_some();
        let variant = ButtonCustomVariant::new(cx)
            .color(m.canvas)
            .foreground(m.text_faint)
            .hover(m.hover)
            .active(m.selected);
        pressable(
            Button::new(("cue-pad-empty", index as u64))
                .custom(variant)
                .w_full()
                .h(px(if narrow {
                    NARROW_PAD_HEIGHT
                } else {
                    PAD_HEIGHT
                }))
                .rounded(px(size::radius()))
                .border_1()
                .border_color(m.line)
                .icon(IconName::Plus)
                .when(enabled, |b| b.tooltip("Add a cue point at the playhead"))
                .accessibility_label(if enabled {
                    "Add cue at playhead"
                } else {
                    "Empty cue pad"
                }),
            enabled,
            move |w, cx| {
                if let Some(add) = &add {
                    add(w, cx);
                }
            },
        )
        .into_any_element()
    }

    /// A list row: the number in a column of its own, the name, and the time
    /// in milliseconds. An automatic name is set quieter than an authored one.
    /// `width` is the list's width in logical pixels.
    fn row(
        &self,
        entry: &Entry,
        height: f32,
        width: f32,
        edit: Option<FocusHandle>,
        panel: &WeakEntity<CuePoints>,
    ) -> AnyElement {
        let m = self.m;
        let lit = self.lit == Some(entry.key);
        let editing = entry.id().is_some() && entry.id() == self.editing;
        let segment = &self.program.segments[entry.segment];
        let time = SharedString::from(self.time(entry));
        // The row's insets, the edit button, the button padding, the number
        // column and the gaps around the name.
        let room = width
            - ROW_CHROME
            - f32::from(crate::theme::label_width(
                time.clone(),
                px(size::text_small()),
                self.window,
            ));
        let title = SharedString::from(segment.track.title.clone());
        let truncated = cut_short(
            &entry.name,
            size::text(),
            FontWeight::NORMAL,
            room,
            self.window,
        ) || (self.full
            && cut_short(&title, size::label(), FontWeight::NORMAL, room, self.window));
        let content = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .w(px(NUMBER_COLUMN))
                    .child(numeral(entry, m)),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(size::text()))
                            .when(!entry.authored, |name| name.text_color(m.text_muted))
                            .child(entry.name.clone()),
                    )
                    .when(self.full, |v| {
                        v.child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(size::label()))
                                .text_color(m.text_muted)
                                .child(title.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(size::text_small()))
                    .text_color(m.text_muted)
                    .font_features(crate::theme::number_features())
                    .child(time),
            );
        let tooltip = if Self::exceptional(entry) {
            Some(self.description(entry))
        } else if truncated && self.full {
            Some(format!("{} · {}", entry.name, title))
        } else if truncated {
            Some(entry.name.to_string())
        } else {
            None
        };
        let name = &entry.name;
        let go = Button::new(("go-cue-point", entry.key))
            .ghost()
            .w_full()
            .h(px(height - 2.))
            .selected(lit || editing)
            .when(entry.status == Status::Arming, |b| b.bg(m.selected))
            .when(
                matches!(entry.status, Status::Saving | Status::Adding),
                |b| b.opacity(0.7),
            )
            .when(entry.status == Status::Removing, |b| b.opacity(0.38))
            .accessibility_label(if entry.playable() {
                format!("Go to {name}")
            } else {
                self.description(entry)
            })
            .when_some(tooltip, |b, tooltip| b.tooltip(tooltip))
            .child(content);
        let go = match entry.row.clone().filter(|_| entry.playable()) {
            Some(row) => editable(
                pressable(go, self.at.is_some(), on_press(self.player, self.at, &row)),
                panel,
                self.at,
                &row,
            ),
            None => pressable(go, false, |_, _| {}),
        };
        let mut line = h_flex()
            .id(("cue-row", entry.key))
            .w_full()
            .h(px(height))
            .px_1()
            .gap_1()
            .border_b_1()
            .border_color(m.line)
            .child(go.flex_1().min_w_0());
        if let Some(row) = entry.row.clone() {
            let (at, panel, edit_row) = (self.at.clone(), panel.clone(), row.clone());
            line = line.child(action_button(
                Button::new(("edit-cue-point", entry.key))
                    .when_some(edit, |b, focus| b.track_focus(&focus))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("Edit cue point")
                    .accessibility_label(format!("Edit {name}")),
                at.is_none() || !entry.playable(),
                move |w, cx| {
                    if let Some(at) = &at {
                        let _ =
                            panel.update(cx, |p, cx| p.edit(edit_row.clone(), at.clone(), w, cx));
                    }
                },
            ));
            if entry.playable() {
                let player = self.strong.clone();
                return line
                    .context_menu(move |menu, window, cx| {
                        Player::cue_context_menu(&player, menu, &row, window, cx)
                    })
                    .into_any_element();
            }
        }
        line.into_any_element()
    }
}

impl Render for CuePoints {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let (measured, measured_width) = (self.height.clone(), self.width.clone());
        let panel = cx.weak_entity();
        let root = v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(m.canvas)
            .track_focus(&self.focus)
            .child(
                canvas(
                    move |bounds, window, _| {
                        let height = f32::from(bounds.size.height);
                        let was = measured.replace(height) < COMPACT_EDIT_HEIGHT;
                        // What a pad or row has room to show follows the width.
                        let width = f32::from(bounds.size.width);
                        let resized = measured_width.replace(width) != width;
                        if resized || was != (height < COMPACT_EDIT_HEIGHT) {
                            window.on_next_frame(move |_, cx| {
                                let _ = panel.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        let p = self.player.read(cx);
        let note = |message: String| {
            div()
                .px(px(size::INSET))
                .py_2()
                .text_size(px(size::text_small()))
                .text_color(m.text_muted)
                .child(message)
        };
        let Some(_) = p.status.track.as_ref() else {
            self.crossing = None;
            return root.child(note("Play a track to see or add cue points.".into()));
        };
        let full = p.disc_view();
        let scope_label = if full {
            p.overview().map_or("Full CD", |o| o.label)
        } else {
            "Track"
        };
        let scope = p.marker_scope();
        let at = p.marker_context();
        let snapshot = p.program_markers().cloned();
        let here = p.marker_playhead();
        let playable = here.is_some_and(|point| {
            snapshot
                .as_ref()
                .and_then(|s| s.segments.get(point.segment))
                .is_some_and(Option::is_some)
        });
        let player = self.player.downgrade();
        let captured = at.clone();
        let add_cue: Action = Rc::new(move |_, cx| {
            let _ = player.update(cx, |p, cx| {
                if let Some(at) = captured.as_ref().filter(|at| at.current())
                    && let Some(point) = p.marker_playhead()
                {
                    p.add_cue_point(at.clone(), point, cx);
                }
            });
        });
        let p = self.player.read(cx);
        let (Some(program), Some(scope), Some(snapshot)) = (p.program.clone(), scope, snapshot)
        else {
            self.crossing = None;
            let message = if p.markers.store.is_none() {
                Some("Cue point storage unavailable.".into())
            } else {
                p.markers.error.clone().or_else(|| p.unavailable.clone())
            };
            return match message {
                Some(message) => root.child(note(message)),
                None => root.child(div().p(px(size::INSET)).child(
                    crate::activity::Activity::running("cues-loading", "Loading cue points"),
                )),
            };
        };
        let list = entries(
            &snapshot,
            &scope,
            p.arming_cue(),
            p.pending_cues(),
            |segment, frame| program.segments[segment].at(frame),
        );
        let count = list.iter().filter(|e| e.row.is_some()).count();
        // The section playback is in: the last cue at or before the playhead.
        let now = here.map(|point| {
            (
                point.segment,
                program.segments[point.segment].at(point.frame),
            )
        });
        let lit = now.and_then(|now| {
            list.iter()
                .rfind(|e| e.row.is_some() && (e.segment, e.time) <= now)
                .map(|e| e.key)
        });
        let crossing = now
            .filter(|_| p.status.playing)
            .and_then(|(segment, time)| {
                list.iter()
                    .find(|e| e.row.is_some() && (e.segment, e.time) > (segment, time))
                    .filter(|e| e.segment == segment)
                    .map(|e| (e.key, e.time - time))
            });
        let unit = if count == 1 { "cue" } else { "cues" };
        let summary = format!("{scope_label} · {count} {unit}");
        let mut nav = h_flex().flex_shrink_0();
        for (next, label, icon) in [
            (false, "Previous cue", IconName::ChevronLeft),
            (true, "Next cue", IconName::ChevronRight),
        ] {
            let weak = self.player.downgrade();
            let enabled = at.is_some()
                && count > 0
                && (p.status.playing || p.adjacent_marker(scope.clone(), next).is_some());
            nav = nav.child(pressable(
                Button::new(label)
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip(label)
                    .accessibility_label(label),
                enabled,
                move |_, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        if let Some((at, row)) = p.marker_context().zip(
                            p.marker_scope()
                                .and_then(|scope| p.adjacent_marker(scope, next).cloned()),
                        ) {
                            p.go_to_marker(at, &row, cx);
                        }
                    });
                },
            ));
        }
        let compact = self.form.is_some() && self.height.get() < COMPACT_EDIT_HEIGHT;
        let mut root = root.when(!compact, |root| {
            root.child(
                h_flex()
                    .id("cue-scope-summary")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .flex_shrink_0()
                    .pl(px(size::INSET))
                    .pr(px(size::INSET - 6.))
                    .h(px(STATUS_HEIGHT))
                    .justify_between()
                    .text_size(px(size::label()))
                    .text_color(m.text_muted)
                    .border_b_1()
                    .border_color(m.line)
                    .child(summary)
                    .child(nav),
            )
        });
        if let Some((_, reason)) = snapshot.unavailable.iter().find(|(i, _)| scope.contains(i)) {
            root = root.child(note(format!("Cue points unavailable · {reason}")));
        }
        let editing = self.form.as_ref().map(|form| form.read(cx).cue());
        let strong = self.player.clone();
        let weak = self.player.downgrade();
        let shown = Shown {
            m: &m,
            window,
            full,
            program: &program,
            lit,
            editing,
            at: &at,
            player: &weak,
            strong: &strong,
        };
        let adding = (playable && at.is_some()).then(|| add_cue.clone());
        let hint = if playable {
            "Add a cue at the playhead to mark a moment to return to. Alt-click a waveform to add one where you point."
        } else {
            "This track has no cue points."
        };
        // Banks page through the cues in time order. A new cue's bank comes
        // into view when the cue is accepted, and so does the bank of a cue
        // opened for editing. Otherwise only the listener changes banks, so
        // the pads stay under the hand while playback moves on.
        let banks = bank_count(list.len());
        let bank_scope = (
            program.segments[scope.start].track.source.clone(),
            scope.clone(),
        );
        if self.bank_scope.as_ref() != Some(&bank_scope) {
            self.bank_scope = Some(bank_scope);
            self.bank = lit
                .and_then(|key| list.iter().position(|e| e.key == key))
                .map_or(0, |i| i / BANK_PADS);
        }
        match list.iter().position(|e| e.status == Status::Adding) {
            Some(i) if !self.followed_create => {
                self.bank = i / BANK_PADS;
                self.followed_create = true;
            }
            Some(_) => {}
            None => self.followed_create = false,
        }
        if let Some(i) = self
            .reveal
            .take()
            .and_then(|id| list.iter().position(|e| e.id() == Some(id)))
        {
            self.bank = i / BANK_PADS;
        }
        self.bank = self.bank.min(banks - 1);
        let content = if self.settings.list {
            if list.is_empty() {
                div()
                    .id("cue-points-empty")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(note(hint.into()))
                    .into_any_element()
            } else {
                let panel = cx.weak_entity();
                let height = if full {
                    crate::theme::metrics().row + crate::theme::metrics().section
                } else {
                    crate::theme::metrics().row + 6.
                };
                let rows: Vec<AnyElement> = list
                    .iter()
                    .map(|entry| {
                        let edit = entry.id().map(|id| self.edit_focus.handle(id, cx));
                        shown.row(entry, height, self.width.get(), edit, &panel)
                    })
                    .collect();
                div()
                    .id("cue-point-list")
                    .flex_1()
                    .min_h(px(if editing.is_some() { 0. } else { height }))
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            }
        } else {
            let pad_width =
                (self.width.get() - 2. * size::INSET - (BANK_COLUMNS - 1) as f32 * PAD_GAP)
                    / BANK_COLUMNS as f32;
            let narrow = pad_width < NARROW_PAD;
            let first = self.bank * BANK_PADS;
            let panel = cx.weak_entity();
            let mut pads: Vec<AnyElement> = list
                .iter()
                .skip(first)
                .take(BANK_PADS)
                .map(|entry| {
                    let focus = entry.id().map(|id| self.edit_focus.handle(id, cx));
                    shown.pad(entry, focus, pad_width, &panel, cx)
                })
                .collect();
            for index in first + pads.len()..first + BANK_PADS {
                pads.push(shown.empty_pad(index, narrow, adding.clone(), cx));
            }
            let label = bank_label(self.bank);
            let page = |forward: bool| {
                let (id, name, icon) = if forward {
                    ("cue-bank-next", "Next cue bank", IconName::ChevronRight)
                } else {
                    (
                        "cue-bank-previous",
                        "Previous cue bank",
                        IconName::ChevronLeft,
                    )
                };
                let target = if forward {
                    self.bank + 1
                } else {
                    self.bank.wrapping_sub(1)
                };
                let panel = panel.clone();
                action_button(
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip(name)
                        .accessibility_label(name),
                    target >= banks,
                    move |_, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.bank = target;
                            cx.notify();
                        });
                    },
                )
            };
            let paging = h_flex()
                .flex_shrink_0()
                .justify_end()
                .pt(px(PAD_GAP))
                .child(page(false))
                .child(
                    h_flex()
                        .id("cue-bank")
                        .role(Role::Status)
                        .aria_label(format!("Bank {label} of {banks}"))
                        .justify_center()
                        .min_w(px(52.))
                        .text_size(px(size::label()))
                        .text_color(m.text_muted)
                        .child(format!("Bank {label}")),
                )
                .child(page(true));
            div()
                .id("cue-pads")
                .flex_1()
                .min_h(px(if editing.is_some() {
                    0.
                } else {
                    PAD_HEIGHT + 2. * PAD_GAP
                }))
                .overflow_y_scroll()
                .px(px(size::INSET))
                .py(px(PAD_GAP + 2.))
                .child(
                    div()
                        .grid()
                        .grid_cols(BANK_COLUMNS as u16)
                        .gap(px(PAD_GAP))
                        .children(pads),
                )
                .child(paging)
                .when(list.is_empty(), |d| {
                    d.child(
                        div()
                            .pt_2()
                            .text_size(px(size::text_small()))
                            .text_color(m.text_muted)
                            .child(hint),
                    )
                })
                .into_any_element()
        };
        self.follow_crossing(crossing, cx);
        root.when(!compact, |root| root.child(content)).when_some(
            self.form.clone(),
            |root, form| {
                root.child(
                    div()
                        // The sheet keeps its fields in a short panel. The cues
                        // above take the remaining height.
                        .flex_shrink_1()
                        .min_h_0()
                        .max_h_full()
                        .flex()
                        .flex_col()
                        .border_t_1()
                        .border_color(m.control_line)
                        .bg(m.raised)
                        .child(form),
                )
            },
        )
    }
}

impl CuePoints {
    /// What the cue points belong to, the view choice and Add cue.
    fn header(&mut self, context: header::HeaderContext, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.player.read(cx);
        let track = p.status.track.clone()?;
        let full = p.disc_view();
        let scope_label = if full {
            p.overview().map_or("Full CD", |o| o.label)
        } else {
            "Track"
        };
        let at = p.marker_context();
        let snapshot = p.program_markers();
        let playable = p.marker_playhead().is_some_and(|point| {
            snapshot
                .and_then(|s| s.segments.get(point.segment))
                .is_some_and(Option::is_some)
        });
        let title = if full && !track.album.is_empty() {
            track.album.clone()
        } else if full {
            p.program
                .as_ref()
                .and_then(|program| program.sheet.as_ref()?.0.file_stem()?.to_str())
                .unwrap_or(scope_label)
                .to_owned()
        } else {
            track.title.clone()
        };
        let player = self.player.downgrade();
        let enabled = playable && at.is_some();
        let add = pressable(
            Button::new("add-cue-at-playhead")
                .small()
                .icon(IconName::Plus)
                .label("Add cue")
                .tooltip("Add a cue point at the playhead")
                .accessibility_label("Add cue point at playhead"),
            enabled,
            move |_, cx| {
                let _ = player.update(cx, |p, cx| {
                    if let Some(at) = at.as_ref().filter(|at| at.current())
                        && let Some(point) = p.marker_playhead()
                    {
                        p.add_cue_point(at.clone(), point, cx);
                    }
                });
            },
        );
        let m = *crate::theme::materials(cx);
        Some(
            header::controls()
                .child(
                    context
                        .detail(title, &m)
                        .text_color(m.text)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(self.view_choice(cx))
                .child(add),
        )
    }
}

impl PanelContent for Entity<CuePoints> {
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
}

#[cfg(test)]
mod tests {
    use super::{
        PendingChange, ProgramMarkers, ProjectedMarker, Settings, Status, automatic_name,
        bank_count, bank_label, entries, pad_time,
    };
    use crate::store::markers::SavedMarker;

    fn row(segment: usize, id: i64, frame: usize, number: usize) -> ProjectedMarker {
        ProjectedMarker {
            segment,
            time: frame as u64,
            marker: SavedMarker::fixture(id, frame),
            number,
        }
    }

    /// Accepted writes show provisionally in place, never as playable cues,
    /// and published numbers stay with their cues until the snapshot changes.
    #[test]
    fn pending_writes_show_in_program_order_without_becoming_playable() {
        let snapshot = ProgramMarkers {
            segments: vec![None, None],
            markers: vec![
                row(0, 1, 100, 1),
                row(0, 2, 200, 2),
                row(0, 3, 300, 3),
                row(1, 4, 50, 1),
            ],
            unavailable: Vec::new(),
        };
        let pending = [
            (0, PendingChange::Create { frame: 150 }),
            (
                0,
                PendingChange::Update {
                    id: 1,
                    frame: 250,
                    name: "Drop".into(),
                    color: 0x54c5be,
                },
            ),
            (0, PendingChange::Remove { id: 3 }),
            (1, PendingChange::Create { frame: 10 }),
        ];
        let list = entries(
            &snapshot,
            &(0..1),
            Some((0, 2)),
            pending.iter().map(|(s, c)| (*s, c)),
            |_, frame| frame as u64,
        );
        let shown: Vec<_> = list
            .iter()
            .map(|e| (e.time, e.number, e.name.as_ref(), e.status, e.playable()))
            .collect();
        assert_eq!(
            shown,
            [
                (150, None, "Adding…", Status::Adding, false),
                (200, Some(2), "Cue 2", Status::Arming, true),
                (250, Some(1), "Drop", Status::Saving, false),
                (300, Some(3), "Cue 3", Status::Removing, false),
            ]
        );
        // The other chapter numbers its cues from one.
        let chapter = entries(&snapshot, &(1..2), None, std::iter::empty(), |_, f| {
            f as u64
        });
        assert_eq!(
            (chapter[0].number, chapter[0].name.as_ref()),
            (Some(1), "Cue 1")
        );
    }

    /// A cue added between others takes its chronological number, and an
    /// automatic name follows it. An authored name is left as written, also
    /// while a write that keeps it automatic is pending.
    #[test]
    fn automatic_names_follow_position_and_authored_names_stay() {
        let mut authored = row(0, 2, 300, 3);
        authored.marker.name = "Cue 12 outro".into();
        let mut renamed = row(0, 4, 400, 4);
        renamed.marker.name = "Drop".into();
        let snapshot = ProgramMarkers {
            segments: vec![None],
            // Cue 3 was added last, between the two earlier cues.
            markers: vec![row(0, 1, 100, 1), row(0, 3, 200, 2), authored, renamed],
            unavailable: Vec::new(),
        };
        // Renaming "Drop" back to the automatic form shows its number at once.
        let pending = [(
            0,
            PendingChange::Update {
                id: 4,
                frame: 400,
                name: "Cue 9".into(),
                color: 0x54c5be,
            },
        )];
        let list = entries(
            &snapshot,
            &(0..1),
            None,
            pending.iter().map(|(s, c)| (*s, c)),
            |_, frame| frame as u64,
        );
        let shown: Vec<_> = list
            .iter()
            .map(|e| (e.number, e.name.as_ref(), e.authored))
            .collect();
        assert_eq!(
            shown,
            [
                (Some(1), "Cue 1", false),
                (Some(2), "Cue 2", false),
                (Some(3), "Cue 12 outro", true),
                (Some(4), "Cue 4", false),
            ]
        );
        assert!(automatic_name("Cue 7") && automatic_name("Cue 128"));
        for name in ["Cue", "Cue ", "Cue 07", "cue 7", "Cue 7 ", "Cue 7b", "Drop"] {
            assert!(!automatic_name(name), "{name}");
        }
    }

    /// Banks hold eight pads and always end with an empty one, as far as the
    /// labels need to go.
    #[test]
    fn banks_page_eight_pads_and_end_with_an_empty_pad() {
        assert_eq!([0, 7, 8, 15, 16, 256].map(bank_count), [1, 1, 2, 2, 3, 33]);
        assert_eq!(
            [0, 1, 25, 26, 27, 32].map(bank_label),
            ["A", "B", "Z", "AA", "AB", "AG"]
        );
        assert_eq!(pad_time(13_999_999_999), "0:13");
        assert_eq!(pad_time(3_725_000_000_000), "1:02:05");
    }

    #[test]
    fn pads_are_the_default_and_the_list_choice_is_saved() {
        let fresh: Settings = serde_json::from_value(serde_json::Value::Null).unwrap_or_default();
        assert!(!fresh.list);
        assert_eq!(serde_json::to_value(fresh).unwrap(), serde_json::json!({}));
        let list = Settings { list: true };
        let saved = serde_json::to_value(list).unwrap();
        assert_eq!(saved, serde_json::json!({ "list": true }));
        assert!(serde_json::from_value::<Settings>(saved).unwrap().list);
    }
}
