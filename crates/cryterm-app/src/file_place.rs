//! Whose files a File Pane shows, and the menu to choose it.

use cryterm_ui::{ProductionMark, tokens};
use cryterm_vault::{Host, HostId};
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription, Window,
    component::{
        searchable_list::{SearchableGroup, SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div,
    prelude::*,
};

use crate::{AreaContext, Hosts, groups::by_group};

pub(crate) const THIS_COMPUTER: &str = "This computer";

/// Whose files they are.
#[derive(Clone)]
pub(crate) enum Place {
    Device,
    Host(Box<Host>),
}

impl Place {
    /// `None` for this device.
    pub fn host(&self) -> Option<HostId> {
        match self {
            Self::Device => None,
            Self::Host(host) => Some(host.id),
        }
    }

    /// As the Host is called now.
    pub fn name(&self, hosts: &Entity<Hosts>, cx: &App) -> SharedString {
        match self {
            Self::Device => THIS_COMPUTER.into(),
            Self::Host(host) => SharedString::from(&hosts.read(cx).current(host, cx).name),
        }
    }

    pub fn is_production(&self, hosts: &Entity<Hosts>, cx: &App) -> bool {
        self.host()
            .is_some_and(|host| hosts.read(cx).is_production(host, cx))
    }

    /// The same within a sentence.
    pub fn name_in_text(&self, hosts: &Entity<Hosts>, cx: &App) -> SharedString {
        match self {
            Self::Device => "this computer".into(),
            Self::Host(_) => self.name(hosts, cx),
        }
    }
}

/// A Host stays the same place when the user changes it.
impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        self.host() == other.host()
    }
}

#[derive(Clone, PartialEq)]
struct Choice {
    /// `None` for this device.
    value: Option<HostId>,
    name: SharedString,
    /// What the search finds it by, besides its name.
    address: SharedString,
    is_production: bool,
    obstacle: Option<SharedString>,
}

impl Choice {
    fn device() -> Self {
        Self {
            value: None,
            name: THIS_COMPUTER.into(),
            address: SharedString::default(),
            is_production: false,
            obstacle: None,
        }
    }

    fn host(host: &Host, context: &AreaContext, cx: &App) -> Self {
        let hosts = context.hosts.read(cx);
        let obstacle = hosts.obstacle(host, cx);
        Self {
            value: Some(host.id),
            name: SharedString::from(&host.name),
            address: hosts.user_at_host(host, cx).into(),
            is_production: hosts.is_production(host.id, cx),
            obstacle: obstacle.map(|obstacle| obstacle.to_string().into()),
        }
    }
}

impl SearchableListItem for Choice {
    type Value = Option<HostId>;

    fn title(&self) -> SharedString {
        let mut title = self.name.to_string();
        if self.is_production {
            title += ", Production";
        }
        if let Some(obstacle) = &self.obstacle {
            title = format!("{title}. {obstacle}");
        }
        title.into()
    }

    fn display_title(&self) -> Option<gpui_kit::AnyElement> {
        Some(self.name.clone().into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let is_blocked = self.obstacle.is_some();
        let detail = self.obstacle.clone().unwrap_or(self.address.clone());
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(div().min_w_0().truncate().child(self.name.clone()))
                    .when(self.is_production, |line| {
                        line.child(ProductionMark::new("production").short())
                    }),
            )
            .when(!detail.is_empty(), |choice| {
                choice.child(
                    div()
                        .text_size(tokens::FONT_SIZE_S)
                        .text_color(tokens::TEXT_MUTED)
                        .map(|line| match is_blocked {
                            true => line.whitespace_normal(),
                            false => line.truncate(),
                        })
                        .child(detail),
                )
            })
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        let mut texts = [&self.name, &self.address].into_iter();
        texts.any(|text| text.to_lowercase().contains(&query))
    }

    fn disabled(&self) -> bool {
        self.obstacle.is_some()
    }
}

type Groups = Vec<(SharedString, Vec<Choice>)>;

/// The menu with this device and all Hosts.
pub(crate) struct PlaceMenu {
    context: AreaContext,
    menu: Entity<SelectState<SearchableVec<SearchableGroup<Choice>>>>,
    groups: Groups,
    /// `None` until something is chosen.
    shown: Option<Place>,
    _subscriptions: [Subscription; 2],
}

/// The user has chosen this place.
pub(crate) struct PlaceChosen(pub Place);

impl EventEmitter<PlaceChosen> for PlaceMenu {}

impl PlaceMenu {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let none = SearchableVec::new(Vec::new());
        let menu = cx.new(|cx| SelectState::new(none, None, window, cx).searchable(true));
        let mut menu = Self {
            _subscriptions: [
                cx.observe_in(&context.hosts, window, |menu, _, window, cx| {
                    menu.refresh(window, cx);
                }),
                cx.subscribe(&menu, |menu, _, event, cx| {
                    let SelectEvent::Confirm(Some(chosen)) = event else {
                        return;
                    };
                    let place = match chosen {
                        None => Some(Place::Device),
                        Some(id) => menu.host(*id, cx).map(|host| Place::Host(Box::new(host))),
                    };
                    if let Some(place) = place {
                        cx.emit(PlaceChosen(place));
                    }
                }),
            ],
            context,
            menu,
            groups: Vec::new(),
            shown: None,
        };
        menu.refresh(window, cx);
        menu
    }

    /// The one that is shown may be in no Vault.
    fn host(&self, id: HostId, cx: &App) -> Option<Host> {
        let shown = match &self.shown {
            Some(Place::Host(host)) if host.id == id => Some(&**host),
            _ => None,
        };
        let host = self.context.hosts.read(cx).get(id, cx);
        host.or(shown).cloned()
    }

    pub fn show(&mut self, place: Option<Place>, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = place;
        self.refresh(window, cx);
        let chosen = self.shown.as_ref().map(Place::host);
        self.menu.update(cx, |menu, cx| match chosen {
            Some(chosen) => menu.set_selected_value(&chosen, window, cx),
            None => menu.set_selected_index(None, window, cx),
        });
    }

    /// Leaves the menu alone if nothing is new, because the user may be searching in it.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Behind the lock screen, nothing changes.
        if !self.context.hosts.read(cx).is_open(cx) {
            return;
        }
        let groups = self.choices(cx);
        if groups == self.groups {
            return;
        }
        self.groups = groups.clone();
        let groups = groups
            .into_iter()
            .map(|(title, choices)| SearchableGroup::new(title).items(choices));
        let groups = SearchableVec::new(groups.collect::<Vec<_>>());
        let chosen = self.shown.as_ref().map(Place::host);
        self.menu.update(cx, |menu, cx| {
            menu.set_items(groups, window, cx);
            if let Some(chosen) = chosen {
                menu.set_selected_value(&chosen, window, cx);
            }
        });
        cx.notify();
    }

    fn choices(&self, cx: &App) -> Groups {
        let hosts = self.context.hosts.read(cx);
        let groups = by_group(hosts.list(cx), |host| host.group.as_deref());
        let has_groups = groups.iter().any(|(group, _)| group.is_some());
        let groups = groups.into_iter().map(|(group, hosts)| {
            let title = group.unwrap_or(match has_groups {
                true => "No group",
                false => "Hosts",
            });
            let choices = hosts
                .into_iter()
                .map(|host| Choice::host(host, &self.context, cx));
            (title.to_owned().into(), choices.collect())
        });
        // Such as one from Quick Connect.
        let unsaved = match &self.shown {
            Some(Place::Host(host)) if hosts.get(host.id, cx).is_none() => {
                let host = Choice::host(hosts.current(host, cx), &self.context, cx);
                Some(("Not in the list of hosts".into(), vec![host]))
            }
            _ => None,
        };
        let device = ("Local".into(), vec![Choice::device()]);
        [device].into_iter().chain(unsaved).chain(groups).collect()
    }
}

impl Render for PlaceMenu {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Select::new(&self.menu)
            .id("choose-place")
            .placeholder("Choose a host")
            .accessibility_label("Whose files")
            .search_placeholder("Search")
    }
}
