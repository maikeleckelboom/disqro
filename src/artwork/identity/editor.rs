//! The dialog that changes a playlist's or collection's identity. Each
//! choice applies as it is made.
use super::{Identities, Identity, Subject, Symbol, Tint, tile};
use crate::theme::{Materials, materials};
use gpui_kit::{
    component::{
        Icon, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};

gpui_kit::actions!(identity, [ChooseFocused]);

/// The dialog confirms on Enter. Inside the editor, Enter instead chooses the
/// focused symbol, tint or command, as Space does.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        ChooseFocused,
        Some("IdentityChoice"),
    )]);
}

/// Wraps one of the editor's controls so Enter activates it.
fn on_enter(
    control: impl IntoElement,
    choose: impl Fn(&ChooseFocused, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .key_context("IdentityChoice")
        .on_action(choose)
        .child(control)
}

/// How the editor's choices are grouped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    ReleaseCovers,
    Symbol,
    Image,
}
impl Kind {
    fn of(identity: &Identity) -> Self {
        match identity {
            Identity::ReleaseCovers => Self::ReleaseCovers,
            Identity::Symbol { .. } => Self::Symbol,
            Identity::Image { .. } => Self::Image,
        }
    }
}

/// Changes a subject's identity, applying each choice as it is made.
pub struct Editor {
    identities: Entity<Identities>,
    subject: Subject,
    name: SharedString,
    /// The group of choices on show. Image shows its button before any
    /// image is chosen.
    kind: Kind,
    _observe: Subscription,
}
impl Editor {
    /// Opens the editor for `subject`, which is called `name`.
    pub fn open(subject: Subject, name: SharedString, window: &mut Window, cx: &mut App) {
        let Some(identities) = super::authority(cx) else {
            return;
        };
        let kind = Kind::of(&identities.read(cx).identity(subject));
        let editor = cx.new(|cx| Self {
            _observe: cx.observe(&identities, |_, _, cx| cx.notify()),
            identities,
            subject,
            name,
            kind,
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let m = *materials(cx);
            let reset = editor.clone();
            dialog
                .w(px(424.))
                .title("Appearance")
                .child(editor.clone())
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child({
                            let (click, enter) = (reset.clone(), reset.clone());
                            on_enter(
                                Button::new("identity-reset")
                                    .ghost()
                                    .small()
                                    .label("Reset to Default")
                                    .text_color(m.text_muted)
                                    .on_click(move |_, _, cx| {
                                        click.update(cx, |e, cx| e.reset(cx));
                                    }),
                                move |_, _, cx| enter.update(cx, |e, cx| e.reset(cx)),
                            )
                        })
                        .child(
                            Button::new("identity-done")
                                .primary()
                                .small()
                                .label("Done")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        ),
                )
        });
    }
    fn set(&mut self, identity: Identity, cx: &mut Context<Self>) {
        self.kind = Kind::of(&identity);
        let subject = self.subject;
        self.identities
            .update(cx, |i, cx| i.set(subject, Some(identity), cx));
    }
    fn reset(&mut self, cx: &mut Context<Self>) {
        let subject = self.subject;
        self.kind = Kind::of(&subject.default_identity());
        self.identities.update(cx, |i, cx| i.set(subject, None, cx));
    }
    fn choose(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let subject = self.subject;
        let current = self.identities.read(cx).identity(subject);
        self.kind = kind;
        match kind {
            Kind::ReleaseCovers => self.set(Identity::ReleaseCovers, cx),
            Kind::Symbol if Kind::of(&current) != Kind::Symbol => self.set(
                Identity::Symbol {
                    symbol: subject.fallback(),
                    tint: None,
                },
                cx,
            ),
            _ => cx.notify(),
        }
    }
    fn describe(&self, identity: &Identity, cx: &App) -> String {
        let noun = self.subject.noun();
        match identity {
            Identity::ReleaseCovers => {
                let found = self
                    .identities
                    .read(cx)
                    .catalog
                    .read(cx)
                    .artwork(self.subject)
                    .len();
                if found == 0 {
                    format!("This {noun} has no release covers yet.")
                } else {
                    match self.subject {
                        Subject::Playlist(_) => "Covers of the first releases, in playlist order. \
                             Reorder the playlist to change them."
                            .into(),
                        Subject::Collection(_) => {
                            "Covers of the first releases, in folder order.".into()
                        }
                    }
                }
            }
            Identity::Symbol { symbol, tint } => match tint {
                Some(tint) => format!("{} symbol in {}.", symbol.label(), tint.label()),
                None => format!("{} symbol.", symbol.label()),
            },
            Identity::Image { .. } => format!("An image chosen for this {noun}."),
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let identity = self.identities.read(cx).identity(self.subject);
        let preview = tile(self.subject, 72., window, cx);
        let choice = |id: &'static str, label: &'static str, kind: Kind, cx: &mut Context<Self>| {
            on_enter(
                crate::panels::header::scope_choice(id, label, self.kind == kind, &m)
                    .toggled(self.kind == kind)
                    .on_click(cx.listener(move |e, _, _, cx| e.choose(kind, cx))),
                cx.listener(move |e, _, _, cx| e.choose(kind, cx)),
            )
        };
        let choices = h_flex()
            .gap(px(4.))
            .child(choice(
                "identity-artwork",
                "Release Covers",
                Kind::ReleaseCovers,
                cx,
            ))
            .child(choice("identity-symbol", "Symbol", Kind::Symbol, cx))
            .child(choice("identity-image", "Image", Kind::Image, cx));
        let body = match self.kind {
            Kind::ReleaseCovers => div(),
            Kind::Symbol => {
                let (current, tint) = match identity {
                    Identity::Symbol { symbol, tint } => (Some(symbol), tint),
                    _ => (None, None),
                };
                v_flex()
                    .gap(px(12.))
                    .child(self.symbols(current, tint, &m, cx))
                    .child(self.tints(tint, &m, cx))
            }
            Kind::Image => {
                let choose = |e: &mut Self, cx: &mut Context<Self>| {
                    let subject = e.subject;
                    e.identities.update(cx, |i, cx| i.choose_image(subject, cx));
                };
                let importing = self.identities.read(cx).importing(self.subject);
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(on_enter(
                        Button::new("identity-choose-image")
                            .small()
                            .label(if matches!(identity, Identity::Image { .. }) {
                                "Choose Another Image…"
                            } else {
                                "Choose Image…"
                            })
                            .on_click(cx.listener(move |e, _, _, cx| choose(e, cx))),
                        cx.listener(move |e, _, _, cx| choose(e, cx)),
                    ))
                    .when(importing, |row| {
                        row.child(
                            div()
                                .text_size(px(crate::theme::size::text_small()))
                                .text_color(m.text_muted)
                                .child("Preparing image…"),
                        )
                    })
            }
        };
        v_flex()
            .gap(px(16.))
            .text_size(px(crate::theme::size::text()))
            .child(
                h_flex().gap(px(16.)).items_center().child(preview).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(m.text)
                                .child(self.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(crate::theme::size::text_small()))
                                .text_color(m.text_muted)
                                .child(self.describe(&identity, cx)),
                        ),
                ),
            )
            .child(choices)
            .child(body)
    }
}

impl Editor {
    fn requested_symbol(&self, cx: &App) -> (Symbol, Option<Tint>) {
        match self.identities.read(cx).requested(self.subject) {
            Identity::Symbol { symbol, tint } => (symbol, tint),
            _ => (self.subject.fallback(), None),
        }
    }

    fn symbols(
        &self,
        current: Option<Symbol>,
        tint: Option<Tint>,
        m: &Materials,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = tint.map_or(m.text_muted, Tint::color);
        let mut grid = div().flex().flex_wrap().gap(px(4.));
        for (ix, &symbol) in Symbol::ALL.iter().enumerate() {
            let selected = current == Some(symbol);
            let choose = move |e: &mut Self, cx: &mut Context<Self>| {
                let (_, tint) = e.requested_symbol(cx);
                e.set(Identity::Symbol { symbol, tint }, cx)
            };
            grid = grid.child(on_enter(
                Button::new(("identity-symbol", ix))
                    .ghost()
                    .size(px(40.))
                    .icon(
                        Icon::new(symbol.icon())
                            .size(px(18.))
                            .text_color(if selected { ink } else { m.text_muted }),
                    )
                    .selected(selected)
                    .toggled(selected)
                    .accessibility_label(symbol.label())
                    .tooltip(symbol.label())
                    .on_click(cx.listener(move |e, _, _, cx| choose(e, cx))),
                cx.listener(move |e, _, _, cx| choose(e, cx)),
            ));
        }
        grid
    }
    fn tints(&self, tint: Option<Tint>, m: &Materials, cx: &mut Context<Self>) -> Div {
        let swatch = |id: (&'static str, usize), color: Option<Tint>, cx: &mut Context<Self>| {
            let selected = tint == color;
            let label = color.map_or("Neutral", Tint::label);
            let choose = move |e: &mut Self, cx: &mut Context<Self>| {
                let (symbol, _) = e.requested_symbol(cx);
                e.set(
                    Identity::Symbol {
                        symbol,
                        tint: color,
                    },
                    cx,
                )
            };
            let button = Button::new(id)
                .ghost()
                .size(px(32.))
                .p_0()
                .selected(selected)
                .toggled(selected)
                .accessibility_label(label)
                .tooltip(label)
                .child(
                    div()
                        .size(px(16.))
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .bg(color.map_or(m.text_faint, Tint::color)),
                )
                .on_click(cx.listener(move |e, _, _, cx| choose(e, cx)));
            on_enter(button, cx.listener(move |e, _, _, cx| choose(e, cx)))
        };
        let mut row = h_flex()
            .gap(px(2.))
            .child(swatch(("identity-tint", 0), None, cx));
        for (ix, &color) in Tint::ALL.iter().enumerate() {
            row = row.child(swatch(("identity-tint", ix + 1), Some(color), cx));
        }
        row
    }
}
