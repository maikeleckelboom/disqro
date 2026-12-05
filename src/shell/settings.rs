//! The Settings destination. It takes the workspace's place beneath the
//! window's top row while the player stays, and leaving it returns to the
//! workspace exactly as it was. Its pages are the preferences the domains
//! register; the shell adds those it owns itself.
use super::{output::AudioOutput, *};
use crate::settings::{Registry, Section, switch};
use gpui_kit::component::{
    kbd::Kbd,
    setting::{SelectIndex, SettingField, SettingItem, Settings},
};

gpui_kit::actions!(settings, [CloseSettings]);

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CloseSettings,
        Some("SettingsDestination"),
    )]);
}

/// A shortcut's title and the action it performs.
type Shortcut = (&'static str, fn() -> Box<dyn Action>);

/// The shortcuts the Keyboard page lists, by group.
const SHORTCUTS: &[(&str, &[Shortcut])] = &[
    (
        "Playback",
        &[
            ("Play or Pause", || Box::new(PlayPause)),
            ("Next Track", || Box::new(NextTrack)),
            ("Previous Track", || Box::new(PreviousTrack)),
            ("Track or Full CD Timeline", || {
                Box::new(TogglePlaybackScope)
            }),
        ],
    ),
    (
        "Library",
        &[
            ("Search Library", || Box::new(SearchLibrary)),
            ("Find in List", || Box::new(FindTrack)),
            ("Go to Folder or File", || Box::new(FocusLocation)),
            ("Open Folder", || Box::new(OpenFolder)),
            ("Back", || Box::new(GoBack)),
            ("Forward", || Box::new(GoForward)),
            ("Up One Level", || Box::new(GoUp)),
        ],
    ),
    (
        "Workspace",
        &[
            ("Settings", || Box::new(OpenSettings)),
            ("Show Queue", || Box::new(ShowQueue)),
            ("Show or Hide Left Dock", || Box::new(ToggleLeftDock)),
            ("Show or Hide Right Dock", || Box::new(ToggleRightDock)),
            ("New Music Browser Tab", || Box::new(NewBrowserTab)),
            ("Close Tab", || Box::new(CloseTab)),
            ("Split Right", || Box::new(SplitRight)),
            ("Split Down", || Box::new(SplitDown)),
        ],
    ),
];

impl Shell {
    /// Shows Settings in the workspace's place, at `section` or its first
    /// page. The workspace stays as it is beneath, and playback goes on.
    pub(super) fn open_settings(
        &mut self,
        section: Option<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_open {
            self.search_open = false;
            self.hide_suggestions(cx);
        }
        let view = match &self.settings {
            Some(view) => view.clone(),
            None => {
                // Focus returns to the pane that held it. A menu that opened
                // Settings, or a control drawn only for one frame, is gone
                // by the time it closes.
                self.settings_return = self
                    .focused_pane(window, cx)
                    .map(|pane| pane.read(cx).focus_handle(cx));
                let (shell, player) = (cx.weak_entity(), self.services.player.clone());
                let view = cx.new(|cx| SettingsView::new(shell, player, cx));
                self.settings = Some(view.clone());
                view
            }
        };
        view.update(cx, |v, cx| v.show(section, window, cx));
        cx.notify();
    }

    /// Returns to the workspace, and focus to where it was.
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.take().is_none() {
            return;
        }
        match self.settings_return.take() {
            Some(focus) => focus.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }
}

pub(super) struct SettingsView {
    shell: WeakEntity<Shell>,
    player: Entity<Player>,
    output: Entity<AudioOutput>,
    focus: FocusHandle,
    /// Each opening shows Settings afresh, at the page it was opened for.
    opening: usize,
    section: Section,
}

impl SettingsView {
    pub(super) fn new(
        shell: WeakEntity<Shell>,
        player: Entity<Player>,
        cx: &mut Context<Self>,
    ) -> Self {
        let output = AudioOutput::new(shell.clone(), player.clone(), cx);
        Self {
            shell,
            player,
            output,
            focus: cx.focus_handle(),
            opening: 0,
            section: Section::Appearance,
        }
    }

    /// Shows `section`, or the first page, and takes focus.
    pub(super) fn show(
        &mut self,
        section: Option<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.opening += 1;
        self.section = section.unwrap_or(Section::Appearance);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .shell
            .update(cx, |shell, cx| shell.close_settings(window, cx));
    }

    /// Every preference, the domains' and the shell's own.
    fn registry(&self, cx: &App) -> Registry {
        let mut registry = Registry::default();
        let shell = self.shell.clone();
        crate::theme::preferences(&mut registry, cx, move |cx| {
            let _ = shell.update(cx, |s, cx| s.schedule_save(cx));
        });
        crate::player::preferences(&self.player, &mut registry);

        let output = self.output.clone();
        registry.add(
            Section::Audio,
            "Output",
            SettingItem::render(move |_, _, _| output.clone()).keywords([
                "audio output",
                "device",
                "speakers",
                "headphones",
                "system default",
                "sound",
                "buffer",
                "latency",
            ]),
        );

        let reset = self.shell.clone();
        registry.add(
            Section::Workspace,
            "Layout",
            SettingItem::new(
                "Default Layout",
                SettingField::render(move |_, _, _| {
                    let reset = reset.clone();
                    Button::new("restore-default-layout")
                        .outline()
                        .small()
                        .label("Restore")
                        .accessibility_label("Restore Default Layout")
                        .on_click(move |_, w, cx| {
                            let _ = reset.update(cx, |s, cx| {
                                s.reset(None, w, cx);
                                s.close_settings(w, cx);
                            });
                        })
                }),
            )
            .description(
                "Returns every panel to where Dekzer first places it. Undo Layout Change in the Dekzer menu brings yours back.",
            )
            .keywords(["reset", "panels", "docks", "arrangement"]),
        );

        let tray = self
            .shell
            .upgrade()
            .is_some_and(|s| s.read(cx).tray_available());
        let (read, write) = (self.shell.clone(), self.shell.clone());
        registry.add(
            Section::Window,
            "Closing",
            switch(
                "Close to Tray",
                false,
                move |cx| {
                    read.upgrade()
                        .is_some_and(|s| s.read(cx).prefs.close_to_tray)
                },
                move |close_to_tray, cx| {
                    let _ = write.update(cx, |s, cx| {
                        s.prefs.close_to_tray = close_to_tray;
                        s.schedule_save(cx);
                        cx.notify();
                    });
                },
            )
            .description(if tray {
                "Closing the window keeps Dekzer playing from the notification area."
            } else {
                "The notification area is not available, so closing the window quits Dekzer."
            })
            .keywords(["tray", "notification area", "background", "quit", "close"])
            .disabled(!tray),
        );

        for (group, shortcuts) in SHORTCUTS {
            for (title, action) in *shortcuts {
                registry.add(Section::Keyboard, group, shortcut(title, *action));
            }
        }
        registry
    }
}

/// A shortcut and the keys that perform it.
fn shortcut(title: &'static str, action: fn() -> Box<dyn Action>) -> SettingItem {
    SettingItem::new(
        title,
        SettingField::render(move |_, window, _| {
            match Kbd::binding_for_action(action().as_ref(), Some("Dekzer"), window) {
                Some(keys) => keys.into_any_element(),
                None => div().into_any_element(),
            }
        }),
    )
    .keywords(["shortcut", "key", "keyboard"])
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let metrics = crate::theme::metrics();
        let registry = self.registry(cx);
        let page = registry
            .sections()
            .iter()
            .position(|s| *s == self.section)
            .unwrap_or_default();
        v_flex()
            .id("settings-destination")
            .key_context("SettingsDestination")
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label("Settings")
            .size_full()
            .bg(m.canvas)
            .on_action(cx.listener(|s, _: &CloseSettings, w, cx| s.close(w, cx)))
            // The search field passes on an Escape it has no use for.
            .on_action(
                cx.listener(|s, _: &gpui_kit::component::input::Escape, w, cx| s.close(w, cx)),
            )
            .child(
                // The destination's top row is the caption, as the panes'
                // headers are, between the shell's corner clusters.
                h_flex()
                    .w_full()
                    .h(px(metrics.header))
                    .flex_shrink_0()
                    .pl(px(chrome::destination_leading_width()))
                    .pr(px(chrome::destination_trailing_width()))
                    .gap(px(crate::theme::size::GAP))
                    .items_center()
                    // The caption and the page list beneath it are one frame
                    // around the page; no rule divides them.
                    .bg(m.chrome)
                    .window_control_area(WindowControlArea::Drag)
                    // Windows asks which caption area lies under the pointer
                    // before any click arrives, and any Drag area beneath it
                    // answers. A control in a caption row occludes the row,
                    // so its press reaches the control instead of moving
                    // the window.
                    .child(
                        div().occlude().child(
                            Button::new("close-settings")
                                .ghost()
                                .size(px(metrics.icon_button))
                                .icon(
                                    Icon::new(IconName::ArrowLeft)
                                        .size(px(crate::theme::size::ICON))
                                        .text_color(m.text_muted),
                                )
                                .accessibility_label("Back to Workspace")
                                .tooltip("Back to Workspace · Esc")
                                .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::size::title()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new(("settings", self.opening))
                        .sidebar_width(px(220.))
                        .default_selected_index(SelectIndex {
                            page_ix: page,
                            group_ix: None,
                        })
                        .pages(registry.pages()),
                ),
            )
    }
}
