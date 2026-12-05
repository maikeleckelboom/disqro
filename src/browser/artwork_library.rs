//! The Music Browser's visual collection. Keep only release identities in the
//! directory. The visible rows borrow the reader's edition inventory and shared
//! thumbnails, with one inventory worker per browser.
use super::{Browser, Location};
use crate::{
    artwork::{
        CoverThumbnail,
        edition::{Edition, Item, Section},
        subject,
    },
    catalog::Catalog,
    store::{AlbumId, RootId, Ticket},
    theme::{materials, size},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{DropdownMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use hashlink::LinkedHashMap;
use serde::{Deserialize, Serialize};
use std::{ops::Range, path::PathBuf, sync::Arc};

const RELEASE_HEIGHT: f32 = 182.;
const ASSET_ROW_HEIGHT: f32 = 150.;
const IMAGE_HEIGHT: f32 = 108.;
// Retain recent metadata independently of frame-owned pixels. Edition
// discovery is bounded itself, but a booklet may have hundreds of pages.
const RECENT_RELEASES: usize = 24;
const RECENT_ITEMS: usize = 1024;

fn tile_edge(width: f32, dimensions: Option<(u32, u32)>) -> f32 {
    let width = (width - 2.).max(1.); // both tile borders
    match dimensions {
        Some((w, h)) if w > 0 && h > 0 => {
            (width / w as f32).min(IMAGE_HEIGHT / h as f32) * w.max(h) as f32
        }
        _ => width.max(IMAGE_HEIGHT),
    }
}

#[derive(Clone)]
struct Release {
    id: AlbumId,
    root: Option<RootId>,
    title: String,
}
impl Release {
    fn music(&self) -> Location {
        Location::Release {
            id: self.id,
            root: self.root,
            title: self.title.clone(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Position {
    release: Option<AlbumId>,
    path: Option<PathBuf>,
    section: Option<Section>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture_file: Option<i64>,
}

pub(crate) struct ArtworkLibrary {
    browser: WeakEntity<Browser>,
    catalog: Entity<Catalog>,
    pub(super) focus: FocusHandle,
    root: Option<RootId>,
    single: bool,
    query: String,
    releases: Vec<Release>,
    previews: LinkedHashMap<AlbumId, Result<Arc<Edition>, String>>,
    loading: Option<(AlbumId, Task<()>)>,
    ticket: Ticket,
    directory: Ticket,
    directory_loading: bool,
    notice: Option<String>,
    presented: bool,
    scroll: UniformListScrollHandle,
    position: Position,
    restore: bool,
    filtered: Vec<usize>,
}

impl Browser {
    pub(super) fn open_visual_library(&mut self, cx: &mut Context<Self>) {
        let Location::Artwork { root, release } = self.location.clone() else {
            return;
        };
        if let Some(library) = &self.visual_library
            && release.is_some()
            && library.read(cx).query != self.query
        {
            library.update(cx, |l, cx| {
                l.query.clone_from(&self.query);
                l.filter_items();
                l.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
            return;
        }
        let position = self
            .visual_library
            .as_ref()
            .map(|l| l.read(cx).position.clone())
            .unwrap_or_default();
        let browser = cx.weak_entity();
        let catalog = self.catalog.clone();
        let query = self.query.clone();
        let presented = self.presented;
        let library = cx.new(|cx| {
            let mut l = ArtworkLibrary {
                browser,
                catalog,
                root,
                single: release.is_some(),
                query,
                presented,
                focus: cx.focus_handle(),
                releases: Vec::new(),
                previews: LinkedHashMap::new(),
                loading: None,
                ticket: Ticket::default(),
                directory: Ticket::default(),
                directory_loading: release.is_none(),
                notice: None,
                scroll: UniformListScrollHandle::new(),
                position,
                restore: true,
                filtered: Vec::new(),
            };
            cx.on_release(|l: &mut ArtworkLibrary, _| {
                l.ticket.next();
                l.directory.next();
            })
            .detach();
            if let Some((id, title)) = release {
                l.releases.push(Release { id, title, root });
            } else if presented {
                l.list_releases(cx);
            }
            l
        });
        self.visual_library = Some(library);
        self.busy = false;
        self.finish_listing(cx);
        cx.notify();
    }
}

impl ArtworkLibrary {
    pub(super) fn position(&self) -> Position {
        self.position.clone()
    }
    pub(super) fn restore(&mut self, position: Position) {
        self.position = position;
        self.restore = true;
    }

    fn list_releases(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.catalog.read(cx).handle() else {
            self.directory_loading = false;
            self.notice = Some("The Library is unavailable.".into());
            return;
        };
        let root = self.root;
        let query = self.query.clone();
        let ticket = self.directory.clone();
        let generation = ticket.next();
        let watch = ticket.clone();
        let reader = handle.query(&ticket, generation, move |s| s.reader(watch, generation));
        self.directory_loading = true;
        cx.spawn(async move |this, cx| {
            let result = match reader.await {
                Ok(reader) => {
                    cx.background_spawn(async move {
                        let mut releases = Vec::new();
                        reader.visit_releases(&query, |disc| {
                            anyhow::ensure!(ticket.is_current(generation), crate::store::Canceled);
                            if root.is_some() && disc.root != root {
                                return Ok(());
                            }
                            let (id, title) = disc
                                .release
                                .map_or((disc.id, disc.title), |r| (r.first, r.title));
                            if releases.last().is_none_or(|r: &Release| r.id != id) {
                                releases.push(Release {
                                    id,
                                    title,
                                    root: disc.root,
                                });
                            }
                            Ok(())
                        })?;
                        anyhow::Ok(releases)
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |l, cx| {
                if !l.directory.is_current(generation) {
                    return;
                }
                l.directory_loading = false;
                match result {
                    Ok(rows) => l.releases = rows,
                    Err(e) => l.notice = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_presented(&mut self, presented: bool, cx: &mut Context<Self>) {
        if self.presented != presented {
            self.presented = presented;
            if !presented {
                self.directory.next();
                self.ticket.next();
                self.loading = None;
                self.previews.clear();
                self.filtered.clear();
            } else if self.directory_loading {
                self.list_releases(cx);
            }
            cx.notify();
        }
    }

    fn prepare(&mut self, visible: Range<usize>, cx: &mut Context<Self>) {
        if !self.presented {
            return;
        }
        let wanted = visible.start.saturating_sub(1)..(visible.end + 1).min(self.releases.len());
        let rows = &self.releases[wanted];
        for r in rows {
            self.previews.to_back(&r.id);
        }
        // The visible range and one neighbor on either side are at the
        // back. Bound only the offscreen inventory, even on a tall display.
        let recent = self
            .previews
            .iter()
            .take_while(|(id, _)| !rows.iter().any(|r| r.id == **id));
        let (mut count, mut items) = recent.fold((0, 0), |(n, items), (_, e)| {
            (n + 1, items + e.as_ref().map_or(0, |e| e.items.len()))
        });
        while count > RECENT_RELEASES || items > RECENT_ITEMS {
            let (_, e) = self.previews.pop_front().unwrap();
            count -= 1;
            items -= e.as_ref().map_or(0, |e| e.items.len());
        }
        let visible = &self.releases[visible];
        if let Some((id, _)) = &self.loading {
            if visible.iter().any(|r| r.id == *id)
                || (rows.iter().any(|r| r.id == *id)
                    && visible.iter().all(|r| self.previews.contains_key(&r.id)))
            {
                return;
            }
            self.ticket.next();
            self.loading = None;
        }
        let Some(id) = visible
            .iter()
            .chain(rows.iter())
            .map(|r| r.id)
            .find(|id| !self.previews.contains_key(id))
        else {
            return;
        };
        let ticket = self.ticket.clone();
        let generation = ticket.next();
        let file = self.position.picture_file.filter(|_| self.single);
        self.loading = Some((
            id,
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        if let Some(d) = crate::diagnostics::get() {
                            d.artwork_inventories
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        subject::catalog_edition(id, None, file, &|| ticket.is_current(generation))
                            .map(Arc::new)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await;
                let _ = this.update(cx, |l, cx| {
                    if l.ticket.is_current(generation) {
                        l.previews.insert(id, result);
                        l.loading = None;
                        if l.single {
                            l.filter_items()
                        }
                        cx.notify();
                    }
                });
            }),
        ));
    }

    fn choose_picture_file(&mut self, file: Option<i64>, cx: &mut Context<Self>) {
        self.ticket.next();
        self.loading = None;
        self.previews.clear();
        self.filtered.clear();
        self.position.picture_file = file;
        self.position.path = None;
        self.position.section = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn filter_items(&mut self) {
        self.filtered.clear();
        let Some(Ok(edition)) = self.releases.first().and_then(|r| self.previews.get(&r.id)) else {
            return;
        };
        if self
            .position
            .section
            .is_some_and(|s| !edition.sections.iter().any(|(section, _)| *section == s))
        {
            self.position.section = None;
        }
        self.filtered.extend(
            edition
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    self.position.section.is_none_or(|s| s == i.section)
                        && (self.query.is_empty()
                            || i.caption.to_lowercase().contains(&self.query)
                            || i.path
                                .to_string_lossy()
                                .to_lowercase()
                                .contains(&self.query))
                })
                .map(|(i, _)| i),
        );
    }

    fn tile(
        &self,
        release: &Release,
        item: &Item,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = *materials(cx);
        let source = item
            .thumbnail
            .as_ref()
            .and_then(|s| CoverThumbnail::get(s, tile_edge(width, item.dims), window, cx))
            .flatten();
        let name = format!("{} · {}", release.title, item.caption);
        let target = release.music();
        let path = item.path.clone();
        let browser = self.browser.clone();
        let id = ElementId::Name(item.path.to_string_lossy().into_owned().into());
        v_flex()
            .id(id)
            .w(px(width))
            .h(px(134.))
            .flex_shrink_0()
            .gap_1()
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .key_context("PanelIconButton")
            .role(Role::Button)
            .aria_label(name)
            .rounded(px(3.))
            .border_1()
            .border_color(transparent_black())
            .hover(|s| s.bg(m.control))
            .focus_visible(|s| s.border_color(m.focus_line()))
            .child(
                div()
                    .w_full()
                    .h(px(IMAGE_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|d| {
                        if let Some(image) = source {
                            d.child(img(image).size_full().object_fit(ObjectFit::Contain))
                        } else {
                            d.child(
                                Icon::new(if item.image {
                                    IconName::Image
                                } else {
                                    IconName::File
                                })
                                .text_color(m.text_faint),
                            )
                        }
                    }),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_center()
                    .text_color(m.text_muted)
                    .text_size(px(size::text_small()))
                    .child(item.caption.clone()),
            )
            .on_click(move |_, w, cx| {
                let _ = browser.update(cx, |b, cx| {
                    b.read_visual_asset(target.clone(), path.clone(), w, cx)
                });
            })
            .into_any_element()
    }

    fn release_row(
        &self,
        row: usize,
        columns: usize,
        width: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = *materials(cx);
        let release = &self.releases[row];
        let id = release.id;
        let target = Location::Artwork {
            root: self.root,
            release: Some((id, release.title.clone())),
        };
        let browser = self.browser.clone();
        let header = Button::new(("release-artwork", id as u64))
            .ghost()
            .small()
            .key_context("PanelIconButton")
            .label(release.title.clone())
            .accessibility_label(format!("Browse artwork of {}", release.title))
            .on_click(move |_, w, cx| {
                let _ = browser.update(cx, |b, cx| b.show(target.clone(), w, cx));
            });
        let mut strip = h_flex().w_full().gap(px(8.)).overflow_hidden();
        match self.previews.get(&id) {
            Some(Ok(edition)) if !edition.items.is_empty() => {
                let mut sample: Vec<_> = edition
                    .sections
                    .iter()
                    .map(|(_, i)| *i)
                    .take(columns)
                    .collect();
                for i in 0..edition.items.len() {
                    if sample.len() >= columns {
                        break;
                    }
                    if !sample.contains(&i) {
                        sample.push(i)
                    }
                }
                sample.sort_unstable();
                strip = strip.children(
                    sample
                        .into_iter()
                        .map(|i| self.tile(release, &edition.items[i], width, w, cx)),
                );
            }
            preview => {
                let label = match preview {
                    Some(Err(_)) => "Artwork unavailable",
                    Some(Ok(_)) => "No artwork",
                    None => "Opening artwork…",
                };
                strip = strip.child(
                    div()
                        .px_2()
                        .text_color(m.text_faint)
                        .text_size(px(size::text_small()))
                        .child(label),
                );
            }
        }
        v_flex()
            .id(("visual-release", id as u64))
            .w_full()
            .h(px(RELEASE_HEIGHT))
            .px_3()
            .py_1()
            .gap_1()
            .items_start()
            .border_b_1()
            .border_color(m.line)
            .child(header)
            .child(strip)
            .into_any_element()
    }

    fn content(&mut self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let room = (f32::from(viewport.width) - 24.).max(40.);
        let columns = (((room + 8.) / 142.).floor() as usize).max(1);
        let tile_width = ((room + 8.) / columns as f32 - 8.).min(220.);
        let view = cx.entity();
        if self.releases.is_empty() {
            return div()
                .p_3()
                .text_color(m.text_muted)
                .child(self.notice.clone().unwrap_or_else(|| {
                    if self.directory_loading {
                        "Opening artwork…"
                    } else {
                        "No matching releases"
                    }
                    .into()
                }))
                .into_any_element();
        }
        let scroll = self.scroll.0.borrow().base_handle.clone();
        if !self.single {
            if self.restore {
                if let Some(index) = self
                    .releases
                    .iter()
                    .position(|r| Some(r.id) == self.position.release)
                {
                    self.scroll.scroll_to_item(index, ScrollStrategy::Top);
                }
                self.restore = false;
            }
            return uniform_list(
                "visual-releases",
                self.releases.len(),
                move |range, w, cx| {
                    view.update(cx, |l, cx| {
                        // GPUI also asks for a measurement row outside the viewport.
                        let first = ((-f32::from(scroll.offset().y) / RELEASE_HEIGHT) as usize)
                            .min(l.releases.len() - 1);
                        let count =
                            (f32::from(viewport.height) / RELEASE_HEIGHT).ceil() as usize + 1;
                        let visible = first..(first + count).min(l.releases.len());
                        l.prepare(visible.clone(), cx);
                        if let Some(r) = l.releases.get(first) {
                            l.position.release = Some(r.id)
                        }
                        range
                            .map(|i| {
                                if visible.contains(&i) {
                                    l.release_row(i, columns, tile_width, w, cx)
                                } else {
                                    div().h(px(RELEASE_HEIGHT)).into_any_element()
                                }
                            })
                            .collect()
                    })
                },
            )
            .size_full()
            .track_scroll(&self.scroll)
            .into_any_element();
        }
        self.prepare(0..1, cx);
        let release = &self.releases[0];
        let edition = match self.previews.get(&release.id) {
            Some(Ok(e)) => e.clone(),
            state => {
                let failed = state.is_some_and(Result::is_err);
                return div()
                    .p_3()
                    .child(
                        state
                            .and_then(|r| r.as_ref().err())
                            .cloned()
                            .unwrap_or_else(|| "Opening artwork…".into()),
                    )
                    .when(failed && self.position.picture_file.is_some(), |d| {
                        d.child(
                            Button::new("return-release-artwork")
                                .ghost()
                                .label("Back to Release Artwork")
                                .on_click(
                                    cx.listener(|l, _, _, cx| l.choose_picture_file(None, cx)),
                                ),
                        )
                    })
                    .into_any_element();
            }
        };
        let mut bar = h_flex().w_full().flex_wrap().px_2().py_1().gap_1();
        for (i, (section, label)) in std::iter::once((None, "All".to_owned()))
            .chain(edition.sections.iter().map(|(s, _)| (Some(*s), s.label())))
            .enumerate()
        {
            bar = bar.child(
                crate::panels::header::scope_choice(
                    ("visual-section", i),
                    label,
                    self.position.section == section,
                    &m,
                )
                .on_click(cx.listener(move |l, _, _, cx| {
                    l.position.section = section;
                    l.filter_items();
                    l.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                })),
            );
        }
        if edition.gallery.picture_files().next().is_some() {
            let source_edition = edition.clone();
            let library = cx.weak_entity();
            let selected_file = self.position.picture_file;
            bar = bar.child(
                Button::new("visual-embedded")
                    .ghost()
                    .small()
                    .label("Embedded Artwork")
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        let choices = std::iter::once((None, "Release Artwork".to_owned())).chain(
                            source_edition.gallery.picture_files().filter_map(|s| {
                                Some((
                                    Some(s.id?),
                                    s.path
                                        .strip_prefix(&source_edition.gallery.folder)
                                        .unwrap_or(&s.path)
                                        .display()
                                        .to_string(),
                                ))
                            }),
                        );
                        for (id, name) in choices {
                            let library = library.clone();
                            menu = menu.item(
                                PopupMenuItem::new(name)
                                    .checked(selected_file == id)
                                    .on_click(move |_, _, cx| {
                                        let _ = library
                                            .update(cx, |l, cx| l.choose_picture_file(id, cx));
                                    }),
                            );
                        }
                        menu.scrollable(true)
                    }),
            );
        }
        if self.restore {
            let index = self
                .position
                .path
                .as_deref()
                .and_then(|p| edition.position(p))
                .and_then(|i| self.filtered.iter().position(|j| *j == i));
            if let Some(i) = index {
                self.scroll.scroll_to_item(i / columns, ScrollStrategy::Top)
            }
            self.restore = false;
        }
        let grid = uniform_list(
            "visual-assets",
            self.filtered.len().div_ceil(columns),
            move |range, w, cx| {
                view.update(cx, |l, cx| {
                    let mut rows = Vec::new();
                    let first = (-f32::from(scroll.offset().y) / ASSET_ROW_HEIGHT) as usize;
                    if let Some(&i) = l.filtered.get(first * columns) {
                        l.position.path = Some(edition.items[i].path.clone());
                    }
                    for row in range {
                        if row < first {
                            rows.push(div().h(px(ASSET_ROW_HEIGHT)).into_any_element());
                            continue;
                        }
                        let indices = &l.filtered
                            [(row * columns)..((row + 1) * columns).min(l.filtered.len())];
                        rows.push(
                            h_flex()
                                .px_3()
                                .gap(px(8.))
                                .h(px(ASSET_ROW_HEIGHT))
                                .children(indices.iter().map(|&i| {
                                    l.tile(&l.releases[0], &edition.items[i], tile_width, w, cx)
                                }))
                                .into_any_element(),
                        );
                    }
                    rows
                })
            },
        )
        .flex_1()
        .track_scroll(&self.scroll);
        v_flex()
            .size_full()
            .child(bar)
            .when(self.filtered.is_empty(), |d| {
                d.child(
                    div()
                        .p_3()
                        .text_color(m.text_muted)
                        .child("No matching artwork"),
                )
            })
            .child(grid)
            .into_any_element()
    }
}

impl Render for ArtworkLibrary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let mut pane = v_flex().size_full().track_focus(&self.focus);
        if !self.presented {
            return pane;
        }
        if !self.single {
            let catalog = self.catalog.read(cx);
            let name = self
                .root
                .and_then(|r| catalog.collection(r))
                .map_or("All collections", |c| c.root.name.as_str());
            let browser = self.browser.clone();
            let choices = std::iter::once((None, "All collections".to_string()))
                .chain(
                    catalog
                        .collections
                        .iter()
                        .map(|c| (Some(c.root.id), c.root.name.clone())),
                )
                .collect::<Vec<_>>();
            let root = self.root;
            pane = pane.child(
                h_flex().px_2().child(
                    Button::new("artwork-collection")
                        .small()
                        .ghost()
                        .label(name.to_owned())
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            for (id, name) in &choices {
                                let browser = browser.clone();
                                let id = *id;
                                menu = menu.item(
                                    PopupMenuItem::new(name.clone())
                                        .checked(id == root)
                                        .on_click(move |_, w, cx| {
                                            let _ = browser.update(cx, |b, cx| {
                                                b.show(
                                                    Location::Artwork {
                                                        root: id,
                                                        release: None,
                                                    },
                                                    w,
                                                    cx,
                                                )
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                ),
            );
        }
        pane.child(
            container_query(move |viewport, _, cx| {
                view.update(cx, |l, cx| l.content(viewport, cx))
            })
            .flex_1()
            .min_h_0()
            .w_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::tile_edge;
    #[test]
    fn tile_requests_the_longest_edge_of_the_contained_scan() {
        assert_eq!(tile_edge(148., Some((2000, 2000))), 108.);
        assert!((tile_edge(148., Some((600, 1200))) - 108.).abs() < 0.001);
        assert_eq!(tile_edge(148., Some((3000, 1000))), 146.);
    }
}
