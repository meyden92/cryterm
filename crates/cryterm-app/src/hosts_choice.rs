use cryterm_ui::{
    EmptyState, FilterField, FilterFieldEvent, SectionHeading, TagChip, TruncatedText, tokens,
};
use cryterm_vault::{Host, HostId};
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, Pixels, Render, Role, SharedString,
    Subscription, TestSupportExt, Window,
    component::{Disableable, checkbox::Checkbox, input::Enter, scroll::ScrollableElement},
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext,
    groups::by_group,
    hosts::is_same_tag,
    hosts_area::{Marks, NO_HOSTS, NO_HOSTS_HINT, filter_in_words, production_mark},
    risk_bar::ConfirmRisky,
    vault_form::named_problem,
};

/// Leaves room for the rest of a dialog.
const LIST_MAX_HEIGHT: Pixels = px(220.);

/// Lets the user choose several Hosts, of which each can be connected.
pub(crate) struct HostsChoice {
    context: AreaContext,
    filter: Entity<FilterField>,
    /// As they were when the user chose them, in that order.
    chosen: Vec<Host>,
    /// The names of those that were chosen and cannot be any more.
    left_out: Vec<String>,
    /// The user wanted to go on without any.
    is_missing: bool,
    _subscriptions: [Subscription; 2],
}

impl HostsChoice {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FilterField::new("Filter hosts", window, cx));
        Self {
            _subscriptions: [
                cx.observe(&context.hosts, |choice, _, cx| choice.leave_out(cx)),
                cx.subscribe(&filter, |_, _, _: &FilterFieldEvent, cx| cx.notify()),
            ],
            context,
            filter,
            chosen: Vec::new(),
            left_out: Vec::new(),
            is_missing: false,
        }
    }

    pub fn count(&self) -> usize {
        self.chosen.len()
    }

    /// The chosen ones that are marked as production now.
    pub fn production<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Host> {
        let hosts = self.context.hosts.read(cx);
        let chosen = self.chosen.iter().filter_map(|host| hosts.get(host.id, cx));
        chosen.filter(|host| host.is_production)
    }

    /// The chosen Hosts in the order of the list. Without any, the user gets to know
    /// that there has to be one.
    pub fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Host> {
        self.is_missing = self.chosen.is_empty();
        if self.is_missing {
            self.filter.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
        let all = self.context.hosts.read(cx).list(cx);
        let groups = by_group(all, |host| host.group.as_deref()).into_iter();
        let hosts = groups.flat_map(|(_, hosts)| hosts);
        hosts
            .filter(|host| self.is_chosen(host.id))
            .cloned()
            .collect()
    }

    fn is_chosen(&self, id: HostId) -> bool {
        self.chosen.iter().any(|host| host.id == id)
    }

    /// Takes those from the choice that are gone or cannot be connected any more.
    fn leave_out(&mut self, cx: &mut Context<Self>) {
        let hosts = self.context.hosts.read(cx);
        let is_usable = |host: &Host| {
            let host = hosts.get(host.id, cx);
            host.is_some_and(|host| hosts.obstacle(host, cx).is_none())
        };
        let left_out = self.chosen.extract_if(.., |host| !is_usable(host));
        self.left_out.extend(left_out.map(|host| host.name));
        cx.notify();
    }

    fn set_chosen(&mut self, hosts: &[Host], is_chosen: bool, cx: &mut Context<Self>) {
        self.chosen
            .retain(|host| !hosts.iter().any(|other| other.id == host.id));
        if is_chosen {
            self.chosen.extend_from_slice(hosts);
            self.is_missing = false;
        }
        cx.notify();
    }

    fn matching(&self, cx: &App) -> Vec<(Option<String>, Vec<Host>)> {
        let filter = self.filter.read(cx);
        let hosts = self.context.hosts.read(cx);
        let hosts = hosts.matching(&filter.text(cx), filter.chips(), cx);
        let groups = by_group(hosts, |host| host.group.as_deref()).into_iter();
        let groups = groups.map(|(group, hosts)| {
            let hosts = hosts.into_iter().cloned().collect();
            (group.map(str::to_owned), hosts)
        });
        groups.collect()
    }

    fn filter_by_tag(&self, tag: &str, cx: &mut App) {
        self.filter.update(cx, |filter, cx| {
            if !filter.chips().iter().any(|chip| is_same_tag(chip, tag)) {
                filter.add_chip(tag.to_owned(), cx);
            }
        });
    }

    fn row(&self, host: &Host, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hosts = self.context.hosts.read(cx);
        let obstacle = hosts.obstacle(host, cx).map(|it| it.to_string());
        let address = hosts.user_at_host(host, cx);
        let marks = Marks {
            production: production_mark(host.id, hosts, cx),
            ..Marks::default()
        };
        let label = [marks.label(&host.name), address.clone()].into_iter();
        let label: Vec<_> = label.chain(obstacle.clone()).collect();
        let tags = host.tags.iter().enumerate().map(|(index, tag)| {
            let filter = {
                let tag = tag.clone();
                cx.listener(move |choice, _, _, cx| choice.filter_by_tag(&tag, cx))
            };
            TagChip::new(("tag", index), tag.clone()).on_click(filter)
        });
        let tags: Vec<_> = tags.collect();
        let checkbox = Checkbox::new(SharedString::from(format!("choose {:?}", host.id)))
            .accessibility_label(label.join(", "))
            .checked(self.is_chosen(host.id))
            .disabled(obstacle.is_some())
            .on_change({
                let host = host.clone();
                cx.listener(move |choice, is_chosen: &bool, _, cx| {
                    choice.set_chosen(std::slice::from_ref(&host), *is_chosen, cx);
                })
            });
        div()
            .id(SharedString::from(format!("choice of {:?}", host.id)))
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(checkbox)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(marks.beside(host.name.clone()))
                    .child(
                        div()
                            .text_size(tokens::FONT_SIZE_S)
                            .text_color(tokens::TEXT_MUTED)
                            .child(TruncatedText::new("address", obstacle.unwrap_or(address))),
                    ),
            )
            .children(tags)
    }

    /// The heading with a box for all Hosts below it that are shown.
    fn group(
        &self,
        index: usize,
        name: String,
        hosts: &[Host],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let all = self.context.hosts.read(cx);
        let usable = hosts.iter().filter(|host| all.obstacle(host, cx).is_none());
        let usable: Vec<_> = usable.cloned().collect();
        let chosen = usable.iter().filter(|host| self.is_chosen(host.id)).count();
        let checkbox = Checkbox::new(("choose-group", index))
            .accessibility_label(format!("All shown in {name}"))
            .checked(chosen > 0 && chosen == usable.len())
            .indeterminate(chosen > 0 && chosen < usable.len())
            .disabled(usable.is_empty())
            .on_change(cx.listener(move |choice, is_chosen: &bool, _, cx| {
                choice.set_chosen(&usable, *is_chosen, cx);
            }));
        div()
            .id(("group", index))
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(checkbox)
            .child(SectionHeading::new("heading", name).nested())
    }

    fn list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hosts = self.context.hosts.read(cx);
        if hosts.list(cx).next().is_none() {
            return EmptyState::new("no-hosts-to-choose", NO_HOSTS, NO_HOSTS_HINT)
                .into_any_element();
        }
        let groups = self.matching(cx);
        if groups.is_empty() {
            let filter = self.filter.read(cx);
            let words = filter_in_words(&filter.text(cx), filter.chips());
            return EmptyState::new("no-host-to-choose", "No host matches", words)
                .into_any_element();
        }
        let without_group = match hosts.groups(cx).is_empty() {
            true => "All hosts",
            false => "No group",
        };
        let groups = groups.into_iter().enumerate();
        let groups = groups.map(|(index, (name, hosts))| {
            let name = name.unwrap_or_else(|| without_group.to_owned());
            let rows: Vec<_> = hosts.iter().map(|host| self.row(host, cx)).collect();
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(self.group(index, name, &hosts, cx))
                .children(rows)
        });
        let groups: Vec<_> = groups.collect();
        let list = div()
            .id("host-choice")
            .test_support()
            .role(Role::Group)
            .aria_label("Hosts")
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(groups);
        div()
            .max_h(LIST_MAX_HEIGHT)
            .p(tokens::SPACE_XS)
            .child(list)
            .overflow_y_scrollbar()
            .into_any_element()
    }

    /// How many chosen Hosts the filter hides.
    fn hidden(&self, cx: &App) -> usize {
        let shown = self.matching(cx).into_iter().flat_map(|(_, hosts)| hosts);
        let shown: Vec<_> = shown.map(|host| host.id).collect();
        let hidden = self.chosen.iter().filter(|host| !shown.contains(&host.id));
        hidden.count()
    }

    /// Lets the dialog have the key, unless the filter hides a chosen Host.
    fn pass_on(&self, cx: &mut Context<Self>) {
        if self.hidden(cx) == 0 {
            cx.propagate();
        }
    }

    fn notices(&self, cx: &App) -> Vec<gpui_kit::AnyElement> {
        let hidden = match self.hidden(cx) {
            0 => None,
            1 => Some("1 chosen host is hidden by the filter.".to_owned()),
            count => Some(format!("{count} chosen hosts are hidden by the filter.")),
        };
        let hidden = hidden.map(|text| {
            div()
                .id("hidden-hosts")
                .test_support()
                .role(Role::Status)
                .aria_label(text.clone())
                .text_color(tokens::TEXT_MUTED)
                .child(text)
                .into_any_element()
        });
        let left_out = (!self.left_out.is_empty()).then(|| {
            let names = self.left_out.join(", ");
            let text = format!("Left out, because CryTerm cannot connect to it any more: {names}");
            named_problem("left-out-hosts", text).into_any_element()
        });
        let missing = self.is_missing.then(|| {
            named_problem("no-host-chosen", "Choose at least one host.").into_any_element()
        });
        [hidden, left_out, missing].into_iter().flatten().collect()
    }
}

impl Focusable for HostsChoice {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl Render for HostsChoice {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("choose-hosts")
            .test_support()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            // Whoever has typed a Host does not mean those chosen so far, on which the
            // dialog would run the command.
            .child(
                div()
                    .on_action(cx.listener(|choice, _: &Enter, _, cx| choice.pass_on(cx)))
                    .on_action(cx.listener(|choice, _: &ConfirmRisky, _, cx| choice.pass_on(cx)))
                    .child(self.filter.clone()),
            )
            .child(self.list(cx))
            .children(self.notices(cx))
    }
}
