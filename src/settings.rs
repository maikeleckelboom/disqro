//! Settings: every preference in one searchable destination. Each domain
//! owns its preferences: their values, defaults and how a change applies.
//! Settings only presents them, through one registry, so search finds a
//! preference by its title, description and keywords wherever it lives.
use gpui_kit::{
    assets::IconName,
    component::{
        group_box::GroupBoxVariant,
        setting::{SettingField, SettingGroup, SettingItem, SettingPage},
    },
    *,
};
use std::rc::Rc;

/// The widest a preference's row grows, so its control stays within reach
/// of its title in a wide window.
const MEASURE: f32 = 760.;

/// The pages of Settings, in the order the sidebar lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Playback,
    Audio,
    Workspace,
    Window,
    Keyboard,
}

impl Section {
    pub const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Playback,
        Self::Audio,
        Self::Workspace,
        Self::Window,
        Self::Keyboard,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Playback => "Playback",
            Self::Audio => "Audio",
            Self::Workspace => "Workspace",
            Self::Window => "Window",
            Self::Keyboard => "Keyboard",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Playback => IconName::Play,
            Self::Audio => IconName::Volume2,
            Self::Workspace => IconName::LayoutDashboard,
            Self::Window => IconName::AppWindow,
            Self::Keyboard => IconName::Keyboard,
        }
    }
}

struct Preference {
    section: Section,
    group: &'static str,
    item: SettingItem,
}

/// A page's group: its title and its items.
type Group = (&'static str, Vec<SettingItem>);

/// The preferences the domains offer, gathered for one presentation.
#[derive(Default)]
pub struct Registry {
    preferences: Vec<Preference>,
}

impl Registry {
    /// Adds a preference to `group` on the `section` page.
    pub fn add(&mut self, section: Section, group: &'static str, item: SettingItem) -> &mut Self {
        self.preferences.push(Preference {
            section,
            group,
            item,
        });
        self
    }

    /// The sections that hold anything, in sidebar order.
    pub fn sections(&self) -> Vec<Section> {
        Section::ALL
            .into_iter()
            .filter(|s| self.preferences.iter().any(|p| p.section == *s))
            .collect()
    }

    /// One page per section, its groups in the order they were first added.
    pub fn pages(self) -> Vec<SettingPage> {
        let sections = self.sections();
        let mut pages: Vec<(Section, Vec<Group>)> =
            sections.into_iter().map(|s| (s, Vec::new())).collect();
        for preference in self.preferences {
            let Some((_, groups)) = pages.iter_mut().find(|(s, _)| *s == preference.section) else {
                continue;
            };
            match groups.iter_mut().find(|(g, _)| *g == preference.group) {
                Some((_, items)) => items.push(preference.item),
                None => groups.push((preference.group, vec![preference.item])),
            }
        }
        pages
            .into_iter()
            .map(|(section, groups)| {
                SettingPage::new(section.title())
                    .icon(section.icon())
                    .default_open(false)
                    // The page names itself as a heading, set apart from its
                    // groups by space rather than a rule.
                    .header_style(
                        &StyleRefinement::default()
                            .text_size(px(crate::theme::size::page_title()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .pt(px(28.))
                            .pb(px(6.))
                            .border_0(),
                    )
                    .groups(groups.into_iter().map(|(title, items)| {
                        let group = SettingGroup::new()
                            .max_w(px(MEASURE))
                            // Each group sits on a raised sheet, so related
                            // preferences read as one unit.
                            .variant(GroupBoxVariant::Fill)
                            .items(items);
                        // An untitled group continues the page without a heading.
                        if title.is_empty() {
                            group
                        } else {
                            group.title(title)
                        }
                    }))
            })
            .collect()
    }
}

/// A choice among a domain's own values, presented as a dropdown.
pub fn choice<T: Copy + PartialEq + 'static>(
    title: &'static str,
    options: impl IntoIterator<Item = (T, &'static str)>,
    default: T,
    value: impl Fn(&App) -> T + 'static,
    set: impl Fn(T, &mut App) + 'static,
) -> SettingItem {
    let options: Rc<[(T, &'static str)]> = options.into_iter().collect();
    let key = {
        let options = options.clone();
        move |value: T| -> SharedString {
            options
                .iter()
                .position(|(v, _)| *v == value)
                .unwrap_or_default()
                .to_string()
                .into()
        }
    };
    let list = options
        .iter()
        .enumerate()
        .map(|(i, (_, label))| (i.to_string().into(), SharedString::from(*label)))
        .collect();
    let read = key.clone();
    let field = SettingField::dropdown(
        list,
        move |cx| read(value(cx)),
        move |chosen: SharedString, cx| {
            if let Some((v, _)) = chosen.parse::<usize>().ok().and_then(|i| options.get(i)) {
                set(*v, cx);
            }
        },
    )
    .default_value(key(default));
    SettingItem::new(title, field)
}

/// An on or off preference, presented as a switch.
pub fn switch(
    title: &'static str,
    default: bool,
    value: impl Fn(&App) -> bool + 'static,
    set: impl Fn(bool, &mut App) + 'static,
) -> SettingItem {
    SettingItem::new(
        title,
        SettingField::switch(value, set).default_value(default),
    )
}

#[cfg(test)]
mod tests {
    use super::{Registry, Section, SettingItem};
    use gpui_kit::div;

    #[test]
    fn pages_follow_section_order_and_skip_empty_sections() {
        let mut registry = Registry::default();
        let item = || SettingItem::render(|_, _, _| div());
        registry
            .add(Section::Window, "Closing", item())
            .add(Section::Appearance, "Layout", item())
            .add(Section::Window, "Closing", item());
        assert_eq!(registry.sections(), [Section::Appearance, Section::Window]);
        assert_eq!(registry.pages().len(), 2);
    }
}
