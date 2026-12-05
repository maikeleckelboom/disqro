//! Drawing the reader: its header, the stage with the sequence of images,
//! the filmstrip beside it, and the full-window view.
use super::{
    ArtworkViewer, Association, Chrome, Status, ViewerEvent,
    menu::{image_actions, reader_menu},
};
use crate::{
    artwork::CoverThumbnail,
    panels::{
        artwork::carousel::Axis,
        header::{self, icon_button, panel_header},
    },
    theme::{materials, size},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, ElementExt, Icon, h_flex,
        menu::{ContextMenuExt, DropdownMenu},
        v_flex,
    },
    prelude::*,
    *,
};

const STRIP: f32 = 76.;
const THUMB: f32 = 56.;
/// The full-window view sits above the workspace and below menus,
/// tooltips and dialogs, which open over it.
const FULL_WINDOW_PRIORITY: usize = 5;

/// The reader's controls that fit its header. The menu holds every action,
/// so it always stays; the others give way from the least needed.
struct Shown {
    title: bool,
    detail: bool,
    association: bool,
    zoom: bool,
    slideshow: bool,
    full_window: bool,
}

impl Shown {
    /// `available` is the width a pane's header leaves the controls; without
    /// it the reader's own `width` decides, as in a Music Browser.
    fn fit(available: Option<f32>, width: f32, chrome: Chrome, association: usize) -> Self {
        let Some(available) = available else {
            return Self {
                title: true,
                detail: chrome == Chrome::Browser || width >= 520.,
                association: true,
                zoom: width >= 360.,
                slideshow: width >= 320.,
                full_window: width >= 320.,
            };
        };
        let icon = crate::theme::metrics().icon_button + 3.;
        let mut left = available - icon;
        let mut take = |need: f32| {
            let fits = left >= need;
            if fits {
                left -= need;
            }
            fits
        };
        Self {
            association: take(association as f32 * 7.5 + 2. * header::SCOPE_PADDING + 3.),
            full_window: width >= 320. && take(icon),
            title: take(56.),
            slideshow: width >= 320. && take(icon),
            zoom: take(60.),
            detail: take(180.),
        }
    }
}

impl ArtworkViewer {
    /// The reader's controls in its pane's header, which names the panel.
    /// The arrangement view brings its own controls.
    pub(crate) fn pane_header(
        &self,
        context: header::HeaderContext,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let width = self.frame.get().map_or(800., |b| f32::from(b.size.width));
        self.arrangement
            .is_none()
            .then(|| self.header(width, Some(context), cx))
    }

    /// The reader's controls: in a pane's header for the Artwork panel, or
    /// in a row of their own above the reader a Music Browser embeds.
    fn header(
        &self,
        width: f32,
        context: Option<header::HeaderContext>,
        cx: &mut Context<Self>,
    ) -> Div {
        let m = *materials(cx);
        let viewer = cx.entity();
        let edition = self.edition.clone();
        let item = edition.as_ref().and_then(|e| e.items.get(self.current));
        let count = self.count();
        let mut row = match context {
            Some(_) => header::controls(),
            None => panel_header().border_b_1().border_color(m.line),
        };
        let association = self.association.map(|association| match association {
            // A state names what pressing it does; the name read out begins
            // with the words shown.
            Association::Following => (
                "Following",
                "Following, keep this release",
                "Keep this release",
                Association::Pinned,
                false,
            ),
            Association::Exploring => (
                "Return to Playing",
                "Return to Playing",
                "Show the playing release again",
                Association::Following,
                false,
            ),
            Association::Pinned => (
                "Pinned",
                "Pinned, follow playback",
                "Follow playback",
                Association::Following,
                true,
            ),
        });
        let shown = Shown::fit(
            context.as_ref().and_then(|c| c.available),
            width,
            self.chrome,
            association.map_or(0, |(label, ..)| label.len()),
        );
        if self.chrome == Chrome::Panel && shown.title {
            let title = self.title.clone();
            row = row
                .gap(px(3.))
                .child(
                    header::summary(self.title.clone(), &m)
                        .min_w_0()
                        .truncate()
                        .id("artwork-panel-title")
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(w, cx)
                        }),
                )
                .child(
                    context
                        .as_ref()
                        .map_or_else(|| div().flex_1(), |c| c.space()),
                );
        }
        let sections = edition
            .as_ref()
            .filter(|e| self.chrome == Chrome::Browser && e.sections.len() > 1 && width >= 560.)
            .map(|e| {
                let current = item.map(|i| i.section);
                h_flex()
                    .id("artwork-sections")
                    .flex_shrink_0()
                    .ml(px(-header::SCOPE_PADDING))
                    .role(Role::Group)
                    .aria_label("Artwork sections")
                    .children(e.sections.iter().enumerate().map(|(i, (section, first))| {
                        let first = *first;
                        let viewer = viewer.clone();
                        header::scope_choice(
                            ("artwork-section", i),
                            section.label(),
                            current == Some(*section),
                            &m,
                        )
                        .tab_stop(true)
                        .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.select(first, cx)))
                    }))
            });
        row = row.children(sections);
        let detail = item.map(|item| {
            if count > 1 {
                format!("{}  \u{b7}  {} of {count}", item.caption, self.current + 1)
            } else {
                item.caption.clone()
            }
        });
        if self.chrome == Chrome::Panel && !shown.title {
            row = row.child(
                context
                    .as_ref()
                    .map_or_else(|| div().flex_1(), |c| c.space()),
            );
        }
        if shown.detail {
            let detail = detail.unwrap_or_default();
            // The caption and position are read out as one label, whose
            // text assistive technology takes from its value.
            let label = detail.replace("  \u{b7}  ", ", ");
            row = row.child(
                header::detail(detail, &m)
                    .font_features(crate::theme::number_features())
                    .id("artwork-position")
                    .role(Role::Label)
                    .aria_value(label),
            );
        }
        if let Some((label, name, action, target, selected)) =
            association.filter(|_| shown.association)
        {
            let viewer = viewer.downgrade();
            row = row.child(
                header::scope_choice("artwork-association", label, selected, &m)
                    .accessibility_label(name)
                    .tooltip(action)
                    .disabled(target == Association::Pinned && self.subject.is_none())
                    .tab_stop(true)
                    .on_click(move |_, _, cx| {
                        let _ = viewer.update(cx, |_, cx| cx.emit(ViewerEvent::Associate(target)));
                    }),
            );
        }
        let frame = self.stage.track.as_ref().map(|t| t.frame);
        if let (Some(dims), Some(frame)) = (self.current_dims(), frame)
            && shown.zoom
        {
            let percent = (!self.stage.view.is_fit()).then(|| {
                (self.stage.view.device_edge(dims, &frame) / dims.0.max(dims.1) * 100.).round()
            });
            let label = percent.map_or_else(|| "Fit".to_owned(), |p| format!("{p}%"));
            let viewer = viewer.clone();
            row = row.child(
                header::scope_choice("artwork-zoom", label, false, &m)
                    .font_features(crate::theme::number_features())
                    .tooltip(if percent.is_some() {
                        "Fit to View (0)"
                    } else {
                        "Actual Size (1)"
                    })
                    .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.toggle_zoom(None, cx))),
            );
        }
        if count > 1 && shown.slideshow {
            let playing = self.slideshow();
            let viewer = viewer.clone();
            let label = if playing {
                "Stop Slideshow"
            } else {
                "Start Slideshow"
            };
            row = row.child(
                icon_button("artwork-slideshow")
                    .icon(
                        Icon::new(if playing {
                            IconName::Pause
                        } else {
                            IconName::Play
                        })
                        .size(px(size::ICON_SMALL))
                        .text_color(if playing {
                            m.text
                        } else {
                            m.text_muted
                        }),
                    )
                    .accessibility_label(label)
                    .tooltip(label)
                    .tab_stop(true)
                    .on_click(move |_, _, cx| {
                        viewer.update(cx, |v, cx| v.set_slideshow(!playing, cx))
                    }),
            );
        }
        if self.edition.is_some() && shown.full_window {
            let viewer = viewer.downgrade();
            row = row.child(
                icon_button("artwork-full-window")
                    .icon(
                        Icon::new(IconName::Maximize2)
                            .size(px(size::ICON_SMALL))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label("Full Window")
                    .tooltip("Full Window (F)")
                    .tab_stop(true)
                    .on_click(move |_, window, cx| {
                        let _ = viewer.update(cx, |v, cx| v.toggle_immersive(window, cx));
                    }),
            );
        }
        let menu = viewer.clone();
        row = row.child(
            icon_button("artwork-menu")
                .icon(
                    Icon::new(IconName::Ellipsis)
                        .size(px(size::ICON))
                        .text_color(m.text_muted),
                )
                .accessibility_label("Artwork menu")
                .tooltip("Artwork menu")
                .tab_stop(true)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu_, w, cx| {
                    reader_menu(&menu, menu_, !shown.full_window, !shown.slideshow, w, cx)
                }),
        );
        if self.chrome == Chrome::Browser {
            row = row.child(
                icon_button("artwork-close")
                    .icon(
                        Icon::new(IconName::X)
                            .size(px(size::ICON))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label("Close Artwork")
                    .tooltip("Close Artwork (Esc)")
                    .tab_stop(true)
                    .on_click(move |_, _, cx| {
                        viewer.update(cx, |_, cx| cx.emit(ViewerEvent::Close))
                    }),
            );
        }
        row
    }

    fn message(&self) -> Option<SharedString> {
        match &self.status {
            Status::Idle(reason) => Some(reason.clone()),
            Status::Opening(at) => {
                (at.elapsed() >= super::OPENING_NOTICE).then(|| "Opening artwork\u{2026}".into())
            }
            Status::Failed(error) => Some(error.clone().into()),
            Status::Ready => {
                let edition = self.edition.as_ref()?;
                if edition.items.is_empty() {
                    return Some(
                        "No artwork beside this release. Dekzer looks for images next to the \
                         music and in Artwork, Covers, Scans and Booklet folders."
                            .into(),
                    );
                }
                let item = edition.items.get(self.current)?;
                if let Some((index, error)) = &self.stage.error
                    && *index == self.current
                {
                    return Some(error.clone().into());
                }
                (!item.image).then(|| {
                    format!(
                        "{} opens in another app. Use the menu to open it.",
                        item.caption
                    )
                    .into()
                })
            }
        }
    }

    /// One image at its place on the stage: its delivered pixels, its
    /// thumbnail until they arrive, or a card. Every stand-in fills the
    /// place the image will, so detail arrives without moving anything.
    #[allow(clippy::too_many_arguments)]
    fn layer(
        &self,
        index: isize,
        item: usize,
        origin: (f32, f32),
        extent: (f32, f32),
        opacity: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let m = *materials(cx);
        let entry = self.edition.as_ref()?.items.get(item)?;
        let raster = self
            .slot(item)
            .and_then(|s| s.raster.as_ref())
            .map(|r| r.image.clone());
        let image = raster.or_else(|| {
            self.dims_of(item)?;
            entry
                .thumbnail
                .as_ref()
                .and_then(|source| CoverThumbnail::get(source, THUMB * 2., window, cx))
                .flatten()
        });
        let neighbor = item != self.current;
        // The image shown says where it is in the release.
        let count = self.count();
        let name = if neighbor || count < 2 {
            entry.caption.clone()
        } else {
            format!("{}, {} of {count}", entry.caption, item + 1)
        };
        let layer = div()
            .id(ElementId::NamedInteger(
                "artwork-image".into(),
                index as u64,
            ))
            .absolute()
            .left(px(origin.0))
            .top(px(origin.1))
            .w(px(extent.0))
            .h(px(extent.1))
            .opacity(opacity)
            .role(Role::Image)
            .aria_label(name);
        let layer = match image {
            Some(image) => layer.child(img(image).size_full().object_fit(ObjectFit::Contain)),
            None => layer
                .rounded(px(4.))
                .bg(m.control)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(size::GAP))
                .p(px(size::GAP))
                .child(
                    Icon::new(if entry.image {
                        IconName::Image
                    } else {
                        IconName::File
                    })
                    .size(px(size::ICON))
                    .text_color(m.text_faint),
                )
                .when(!entry.image, |d| {
                    d.child(
                        div()
                            .max_w_full()
                            .text_center()
                            .text_size(px(size::text_small()))
                            .text_color(m.text_muted)
                            .child(entry.caption.clone()),
                    )
                }),
        };
        Some(
            layer
                .when(neighbor, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.opacity((opacity + 0.25).min(1.)))
                })
                .into_any_element(),
        )
    }

    /// The images on a stage of the given bounds, placed along the track at
    /// the travel position, or the current one alone while it is zoomed.
    fn stage_images(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let device = window.scale_factor();
        self.stage.bounds.set(Some((bounds, device)));
        let stage = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let mut layers: Vec<AnyElement> = Vec::new();
        let n = self.count();
        if n > 0 && stage.0 > 0. && stage.1 > 0. {
            let track = self.layout_track(stage, device);
            let position = self.travel_position(n, window, cx);
            if self.stage.view.is_fit() {
                for placed in track.placed(position) {
                    layers.extend(self.layer(
                        placed.index,
                        placed.item(n),
                        placed.origin,
                        placed.size,
                        placed.opacity,
                        window,
                        cx,
                    ));
                }
            } else if let Some(dims) = self.current_dims() {
                let placed = self.stage.view.place(dims, &track.frame);
                layers.extend(self.layer(
                    self.stage.travel.index,
                    self.current,
                    placed.origin,
                    placed.size,
                    1.,
                    window,
                    cx,
                ));
            }
            self.sync_stage(&track, position, window, cx);
        }
        div()
            .relative()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .children(layers)
            .into_any_element()
    }

    pub(super) fn stage_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let viewer = cx.entity();
        let painter = viewer.downgrade();
        // The images are laid out while the stage is prepainted, for the
        // bounds it has in this frame: a stage that changes size, such as
        // when the filmstrip arrives or the full-window view opens, never
        // draws a frame for its earlier size.
        let images = canvas(
            move |bounds, window, cx| {
                let start = crate::diagnostics::begin_stage();
                let mut images = painter
                    .update(cx, |v, cx| v.stage_images(bounds, window, cx))
                    .ok()?;
                images.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                crate::diagnostics::stage(start, "artwork_prepaint", 0, 0);
                Some(images)
            },
            |_, images, window, cx| {
                if let Some(mut images) = images {
                    images.paint(window, cx);
                }
            },
        )
        .absolute()
        .size_full();
        let zoomed = !self.stage.view.is_fit();
        let dragging = self.dragging();
        let pressing = self.gesture_active();
        let listener = viewer.downgrade();
        let menu = viewer.clone();
        let current = self.current;
        let target = self.edition.clone();
        div()
            .id("artwork-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(zoomed && !dragging, |d| d.cursor_grab())
            .when(dragging, |d| d.cursor_grabbing())
            .child(images)
            .when(pressing, |d| {
                // The press follows the pointer beyond the stage.
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| Self::listen_for_press(&listener, window),
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .when_some(self.message(), |d, message| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(crate::theme::metrics().section))
                        .child(
                            div()
                                .max_w(px(420.))
                                .text_center()
                                .text_size(px(size::text_small()))
                                .text_color(m.text_muted)
                                .child(message),
                        ),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, window, cx| v.press(e, window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _: &MouseUpEvent, window, cx| v.release(window, cx)),
            )
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| v.wheel(e, cx)))
            .context_menu(move |m, w, cx| image_actions(&menu, target.clone(), current, m, w, cx))
            .into_any_element()
    }

    pub(super) fn strip_element(
        &self,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let edition = self.edition.clone()?;
        if edition.items.len() < 2 || !self.preferences.filmstrip {
            return None;
        }
        let m = *materials(cx);
        let viewer = cx.entity();
        let vertical = axis == Axis::Vertical;
        let along = move |p: Point<Pixels>| f32::from(if vertical { p.y } else { p.x });
        let offset = along(self.strip.offset());
        let viewport = self.frame.get().map_or(0., |b| {
            f32::from(if vertical {
                b.size.height
            } else {
                b.size.width
            })
        });
        let mut at = offset + size::INSET;
        let cells: Vec<_> = edition
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let opens_section = i > 0 && edition.items[i - 1].section != item.section;
                let gap = if i == 0 {
                    0.
                } else if opens_section {
                    16.
                } else {
                    6.
                };
                at += gap;
                // Each cell keeps the shape of its image from the start.
                let aspect = self
                    .dims_of(i)
                    .map_or(1., |(w, h)| w / h.max(1.))
                    .clamp(0.45, 2.2);
                let (width, height) = if vertical {
                    (
                        THUMB,
                        (THUMB / aspect).clamp(THUMB * 0.6, THUMB * 2.2).round(),
                    )
                } else {
                    (
                        (THUMB * aspect).clamp(THUMB * 0.6, THUMB * 2.2).round(),
                        THUMB,
                    )
                };
                let extent = if vertical { height } else { width };
                // Prepare thumbnails only within a small overscan of the strip.
                let visible = at >= -THUMB * 3. && at <= viewport + THUMB;
                at += extent;
                let thumb = (self.strip_ready && visible)
                    .then_some(item.thumbnail.as_ref())
                    .flatten()
                    .and_then(|source| CoverThumbnail::get(source, THUMB * 2., window, cx))
                    .flatten();
                let selected = i == self.current;
                let select = viewer.clone();
                let menu = viewer.clone();
                let target = edition.clone();
                div()
                    .id(("artwork-thumb", i))
                    .flex_shrink_0()
                    .when(vertical, |d| d.mt(px(gap)))
                    .when(!vertical, |d| d.ml(px(gap)))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(3.))
                    .overflow_hidden()
                    .bg(m.control)
                    .border_2()
                    .border_color(if selected {
                        m.text
                    } else {
                        transparent_black()
                    })
                    .when(!selected, |d| d.opacity(0.7).hover(|d| d.opacity(1.)))
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(format!("{}, {}", item.section.label(), item.caption))
                    .aria_selected(selected)
                    .tooltip({
                        let caption = SharedString::from(item.caption.clone());
                        move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(caption.clone()).build(w, cx)
                        }
                    })
                    .map(|d| match thumb {
                        Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                        None => d.flex().items_center().justify_center().child(
                            Icon::new(if item.image {
                                IconName::Image
                            } else {
                                IconName::File
                            })
                            .size(px(size::ICON))
                            .text_color(m.text_faint),
                        ),
                    })
                    .on_click(move |_, window, cx| {
                        select.update(cx, |v, cx| {
                            v.focus.focus(window, cx);
                            v.select(i, cx);
                        })
                    })
                    .context_menu(move |m, w, cx| {
                        image_actions(&menu, Some(target.clone()), i, m, w, cx)
                    })
            })
            .collect();
        let strip = self.strip.clone();
        let measured = strip.clone();
        let reader = viewer.downgrade();
        let cells = div()
            .id("artwork-strip-cells")
            .size_full()
            .flex()
            .items_center()
            .map(|d| {
                if vertical {
                    d.flex_col().py(px(size::INSET)).overflow_y_scroll()
                } else {
                    d.px(px(size::INSET)).overflow_x_scroll()
                }
            })
            .track_scroll(&self.strip)
            .on_prepaint(move |_, w, _| {
                if offset != along(measured.offset()) {
                    w.on_next_frame(move |_, cx| {
                        let _ = reader.update(cx, |_, cx| cx.notify());
                    });
                }
            })
            .on_scroll(move |e: &ScrollEvent, _, cx| {
                // A wheel turns a horizontal strip sideways.
                if !vertical
                    && let ScrollDelta::Lines(lines) = e.delta
                    && lines.x == 0.
                {
                    let offset = strip.offset();
                    let limit = strip.max_offset();
                    let x = (offset.x + px(lines.y * 48.)).clamp(-limit.x, px(0.));
                    strip.set_offset(point(x, offset.y));
                    cx.stop_propagation();
                }
            })
            .children(cells);
        Some(
            div()
                .id("artwork-strip")
                .flex_shrink_0()
                .border_color(m.line)
                .map(|d| {
                    if vertical {
                        d.w(px(STRIP + 12.)).h_full().border_l_1()
                    } else {
                        d.h(px(STRIP)).w_full().border_t_1()
                    }
                })
                .child(cells)
                .into_any_element(),
        )
    }

    /// The stage and filmstrip over the whole window. A click on the
    /// backdrop, Escape or the exit button returns to the reader.
    fn full_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let viewport = window.viewport_size();
        let axis = self.orient((f32::from(viewport.width), f32::from(viewport.height)));
        let stage = self.stage_element(cx);
        let strip = self.strip_element(axis, window, cx);
        let viewer = cx.entity().downgrade();
        let count = self.count();
        let caption = self
            .edition
            .as_ref()
            .and_then(|e| e.items.get(self.current))
            .map(|item| {
                if count > 1 {
                    format!("{}  \u{b7}  {} of {count}", item.caption, self.current + 1)
                } else {
                    item.caption.clone()
                }
            })
            .unwrap_or_default();
        let exit = icon_button("artwork-exit-full-window")
            .icon(
                Icon::new(IconName::Minimize2)
                    .size(px(size::ICON))
                    .text_color(m.text_muted),
            )
            .accessibility_label("Exit Full Window")
            .tooltip("Exit Full Window (Esc)")
            .tab_stop(true)
            .on_click(move |_, window, cx| {
                let _ = viewer.update(cx, |v, cx| v.exit_immersive(window, cx));
            });
        deferred(
            anchored()
                .position(point(px(0.), px(0.)))
                .position_mode(AnchoredPositionMode::Window)
                .child(
                    div()
                        .id("artwork-full-window")
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(m.canvas)
                        .role(Role::Group)
                        .aria_label("Artwork, full window")
                        .flex()
                        .map(|d| {
                            if axis == Axis::Vertical {
                                d.flex_row()
                            } else {
                                d.flex_col()
                            }
                        })
                        .child(stage)
                        .children(strip)
                        .child(
                            h_flex()
                                .absolute()
                                .top(px(size::GAP))
                                .right(px(size::GAP))
                                .gap(px(size::GAP))
                                .pl(px(size::GAP))
                                .rounded(px(6.))
                                .bg(m.overlay.opacity(0.72))
                                .child(
                                    header::detail(caption.clone(), &m)
                                        .font_features(crate::theme::number_features())
                                        .id("artwork-full-window-position")
                                        .role(Role::Label)
                                        .aria_value(caption.replace("  \u{b7}  ", ", ")),
                                )
                                .child(exit),
                        ),
                ),
        )
        .with_priority(FULL_WINDOW_PRIORITY)
        .into_any_element()
    }
}

impl Render for ArtworkViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let measured = self
            .frame
            .get()
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)));
        let (width, height) = measured.unwrap_or((800., 600.));
        let frame = self.frame.clone();
        let weak = cx.entity().downgrade();
        // The Artwork panel's controls are in its pane's header.
        let header = (self.arrangement.is_none() && self.chrome == Chrome::Browser)
            .then(|| self.header(width, None, cx));
        // The stage and filmstrip are arranged for the reader's measured
        // area, which the first frame does not know yet.
        let body = if !self.presented || measured.is_none() {
            div().flex_1().into_any_element()
        } else if self.arrangement.is_some() {
            self.arrangement_element(cx)
        } else if self.immersive.is_some() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(size::text_small()))
                .text_color(m.text_muted)
                .child("Shown in full window")
                .into_any_element()
        } else {
            let axis = self.orient((width, height));
            let stage = self.stage_element(cx);
            let vertical = axis == Axis::Vertical;
            let (main, cross) = if vertical {
                (width, height)
            } else {
                (height, width)
            };
            let fits = match self.chrome {
                Chrome::Browser => main >= 260.,
                Chrome::Panel => main >= 320. && cross >= 240.,
            };
            let strip = fits.then(|| self.strip_element(axis, window, cx)).flatten();
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .map(|d| if vertical { d.flex_row() } else { d.flex_col() })
                .child(stage)
                .children(strip)
                .into_any_element()
        };
        let full_window =
            (self.presented && self.immersive.is_some()).then(|| self.full_window(window, cx));
        v_flex()
            .id("artwork-reader")
            .size_full()
            .bg(m.canvas)
            .track_focus(&self.focus)
            .key_context("ArtworkViewer")
            .role(Role::Group)
            .aria_label("Artwork")
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| v.key(e, w, cx)))
            .on_prepaint(move |bounds, window, _| {
                if frame.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    });
                }
            })
            .children(header)
            .child(body)
            .children(full_window)
    }
}
