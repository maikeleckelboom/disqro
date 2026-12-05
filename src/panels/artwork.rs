//! The Artwork panel: a release's artwork beside other work. It follows the
//! playing release, changing only when playback reaches another release so
//! a booklet being read stays put. Turning to an image of one's own stops
//! following until asked to return to the playing release, and a release
//! the listener chose is kept until they ask to follow playback again.
pub(crate) mod carousel;
pub(crate) mod viewer;

use super::{Home, Instances, PanelContent, PanelType, Services};
use crate::{
    artwork::subject::{Request, Subject},
    player::{Player, PlayerEvent},
};
use gpui_kit::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::rc::Rc;
pub(crate) use viewer::{ArtworkViewer, Association, Chrome, Pin, Preferences, Start, ViewerEvent};

pub static TYPE: PanelType = PanelType {
    key: "dekzer.artwork",
    title: "Artwork",
    instances: Instances::Multiple,
    home: Home::Trailing,
    minimum_content: |_| size(200., 160.),
    build: |services, record, window, cx| {
        Rc::new(cx.new(|cx| ArtworkPanel::new(services, record.state(), window, cx)))
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// A release kept instead of following playback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<Pin>,
    /// A release being examined instead of the playing one.
    #[serde(skip_serializing_if = "Option::is_none")]
    exploring: Option<Pin>,
    #[serde(flatten)]
    reader: Preferences,
}

pub(crate) struct ArtworkPanel {
    player: Entity<Player>,
    pub(crate) viewer: Entity<ArtworkViewer>,
    association: Association,
    _subscriptions: Vec<Subscription>,
}

impl ArtworkPanel {
    fn new(
        services: &Services,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let viewer = cx.new(|cx| {
            let mut viewer = ArtworkViewer::new(Chrome::Panel, &services.catalog, cx);
            viewer.set_preferences(settings.reader, cx);
            viewer
        });
        let router = services.router.clone();
        let subscriptions = vec![
            cx.subscribe(&services.player, |panel: &mut Self, _, e, cx| {
                if matches!(e, PlayerEvent::TrackChanged | PlayerEvent::StateChanged) {
                    panel.follow_playback(cx);
                }
            }),
            cx.subscribe_in(
                &viewer,
                window,
                move |panel: &mut Self, _, e: &ViewerEvent, w, cx| match e {
                    ViewerEvent::Browse(location) => super::Router::open(
                        &router,
                        super::Destination::View(location.clone()),
                        false,
                        w,
                        cx,
                    ),
                    ViewerEvent::Associate(association) => panel.associate(*association, cx),
                    ViewerEvent::Examined => {
                        if panel.association == Association::Following {
                            panel.associate(Association::Exploring, cx);
                        }
                    }
                    ViewerEvent::Changed => cx.notify(),
                    ViewerEvent::Close | ViewerEvent::ShowInPanel(_) => {}
                },
            ),
        ];
        let mut panel = Self {
            player: services.player.clone(),
            viewer,
            association: Association::Following,
            _subscriptions: subscriptions,
        };
        match (settings.pinned, settings.exploring) {
            (Some(pin), _) => panel.keep(pin, Association::Pinned, cx),
            (None, Some(pin)) => panel.keep(pin, Association::Exploring, cx),
            (None, None) => panel.associate(Association::Following, cx),
        }
        panel
    }

    /// Keep a release the listener chose, starting at an image. A release
    /// already shown keeps its pixels and turns to that image.
    pub(crate) fn pin(&mut self, pin: Pin, cx: &mut Context<Self>) {
        if self.shows(&pin.subject, cx) {
            self.associate(Association::Pinned, cx);
            if let Some(path) = &pin.path {
                self.viewer.update(cx, |v, cx| v.reveal_path(path, cx));
            }
            return;
        }
        self.keep(pin, Association::Pinned, cx);
    }

    fn keep(&mut self, pin: Pin, association: Association, cx: &mut Context<Self>) {
        self.association = association;
        self.viewer.update(cx, |v, cx| {
            v.set_association(Some(association), cx);
            let start = pin.path.clone().map_or(Start::Front, Start::Path);
            v.open(Request::Subject(pin.subject), pin.title, start, cx);
        });
        cx.notify();
    }

    fn associate(&mut self, association: Association, cx: &mut Context<Self>) {
        if association != Association::Following && self.viewer.read(cx).pin().is_none() {
            return;
        }
        let returning =
            association == Association::Following && self.association != Association::Following;
        self.association = association;
        self.viewer
            .update(cx, |v, cx| v.set_association(Some(association), cx));
        if returning {
            self.return_to_playing(cx);
        } else if association == Association::Following {
            self.follow_playback(cx);
        }
        cx.notify();
    }

    pub(crate) fn association(&self) -> Association {
        self.association
    }

    pub(crate) fn shows(&self, subject: &Subject, cx: &App) -> bool {
        self.viewer.read(cx).subject() == Some(subject)
    }

    /// Show the playing release. Another track of the same release keeps the
    /// image shown, so reading the booklet survives the next track.
    fn follow_playback(&mut self, cx: &mut Context<Self>) {
        if self.association != Association::Following {
            return;
        }
        let track = self.player.read(cx).status.track.clone();
        self.viewer.update(cx, |v, cx| {
            let Some(track) = track else {
                if v.has_release() || !v.is_idle() {
                    v.clear("Play a release to see its artwork.", cx);
                }
                return;
            };
            v.follow_track(track, cx);
        });
    }

    /// Asked to follow playback again, show the playing release from its
    /// first image rather than the one examined.
    fn return_to_playing(&mut self, cx: &mut Context<Self>) {
        let track = self.player.read(cx).status.track.clone();
        self.viewer.update(cx, |v, cx| match track {
            Some(track) => v.return_to_playing(track, cx),
            None => v.clear("Play a release to see its artwork.", cx),
        });
    }

    fn settings(&self, cx: &App) -> Settings {
        let viewer = self.viewer.read(cx);
        let kept = viewer.pin();
        Settings {
            pinned: kept
                .clone()
                .filter(|_| self.association == Association::Pinned),
            exploring: kept.filter(|_| self.association == Association::Exploring),
            reader: viewer.preferences(),
        }
    }
}

impl Render for ArtworkPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.viewer.clone())
    }
}

impl PanelContent for Entity<ArtworkPanel> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).viewer.read(cx).focus_handle()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
    }
    fn header(
        &self,
        context: super::header::HeaderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let viewer = self.read(cx).viewer.clone();
        viewer
            .update(cx, |v, cx| v.pane_header(context, cx))
            .map(IntoElement::into_any_element)
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).settings(cx)).unwrap_or_default()
    }
    fn set_presented(&self, presented: bool, cx: &mut App) {
        let viewer = self.read(cx).viewer.clone();
        viewer.update(cx, |v, cx| v.set_presented(presented, cx));
    }
    fn watch(&self, cx: &mut Context<super::Panel>) -> Vec<Subscription> {
        let viewer = self.read(cx).viewer.clone();
        vec![cx.subscribe(&viewer, |_, _, e: &ViewerEvent, cx| {
            if matches!(
                e,
                ViewerEvent::Changed | ViewerEvent::Associate(_) | ViewerEvent::Examined
            ) {
                cx.emit(super::PanelRequest::Changed);
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::{Pin, Preferences, Settings};
    use crate::artwork::subject::Subject;

    fn pin() -> Pin {
        Pin {
            subject: Subject::Catalog(7),
            title: "Thunderdome VI".into(),
            path: Some("Covers/Inlay page 3-4.jpg".into()),
        }
    }

    #[test]
    fn a_kept_release_and_reader_choices_round_trip_and_defaults_stay_unwritten() {
        let fresh = Settings::default();
        assert_eq!(serde_json::to_string(&fresh).unwrap(), "{}");
        let kept = Settings {
            exploring: Some(pin()),
            reader: Preferences {
                slideshow: true,
                interval: 20,
                filmstrip: false,
                ..Preferences::default()
            },
            ..Settings::default()
        };
        let value = serde_json::to_value(&kept).unwrap();
        assert_eq!(serde_json::from_value::<Settings>(value).unwrap(), kept);
        // Damaged state falls back to following playback.
        assert_eq!(
            serde_json::from_str::<Settings>(r#"{"pinned": 3}"#).unwrap_or_default(),
            fresh
        );
    }

    /// Panels saved before the reader had preferences keep their release,
    /// slideshow and interval.
    #[test]
    fn earlier_panel_state_reads_into_the_same_choices() {
        let earlier = serde_json::json!({
            "pinned": {"subject": {"Catalog": 7}, "title": "Thunderdome VI",
                       "path": "Covers/Inlay page 3-4.jpg"},
            "slideshow": true,
            "interval": 20,
        });
        let settings: Settings = serde_json::from_value(earlier).unwrap();
        assert_eq!(settings.pinned, Some(pin()));
        assert!(settings.reader.slideshow);
        assert_eq!(settings.reader.interval, 20);
        assert!(settings.reader.filmstrip && settings.reader.looping);
    }
}
