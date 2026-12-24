use std::net::IpAddr;

use cryterm_ui::{SectionHeading, tokens};
use cryterm_vault::{Endpoint, ForwardRule, HostId, PortForward, PortForwardId};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Render, Role, Subscription, Task, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        radio::{Radio, RadioGroup},
        searchable_list::SearchableVec,
        select::{Select, SelectEvent, SelectState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext,
    host_choice::{HostChoice, HostMenu, host_choices},
    panel_form::{labelled, panel_form, save_label},
    port_forwards::{follows_rule, is_loopback, name_after},
    vault_form::named_problem,
};

const LOOPBACK: &str = "127.0.0.1";

/// Room for five digits.
const PORT_WIDTH: Pixels = px(76.);

pub(crate) enum PortForwardFormEvent {
    /// The Port Forward is in the Vault as the form says.
    Saved(PortForwardId),
    /// It could not be written. The window tells why.
    NotSaved,
    Cancelled,
}

/// What the form begins with.
pub(crate) enum Template<'a> {
    New,
    Edit(&'a PortForward),
    /// Makes a new one that is like this.
    Copy(&'a PortForward),
}

/// Makes a Port Forward or changes one.
pub(crate) struct PortForwardForm {
    context: AreaContext,
    /// The Port Forward as it was when the form opened. `None` for a new one.
    shown: Option<PortForward>,
    /// What the fields contained at the beginning.
    original: Fields,
    name: Entity<InputState>,
    kind: Kind,
    host: Option<HostId>,
    host_menu: Entity<HostMenu<HostId>>,
    bind: EndpointFields,
    /// What is typed stays while the kind has no destination, until it is saved.
    destination: EndpointFields,
    reconnects: bool,
    problems: Problems,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 5],
    _host_events: [Subscription; 2],
    _vault_changes: Subscription,
}

struct EndpointFields {
    address: Entity<InputState>,
    port: Entity<InputState>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

const KINDS: [Kind; 3] = [Kind::Local, Kind::Remote, Kind::Dynamic];

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, PartialEq, Eq)]
struct Fields {
    /// Empty if the Port Forward is named after its rule.
    name: String,
    kind: Kind,
    host: Option<HostId>,
    bind: EndpointText,
    destination: EndpointText,
    reconnects: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct EndpointText {
    address: String,
    port: String,
}

/// What is wrong with each field.
#[derive(Default)]
struct Problems {
    host: Option<&'static str>,
    bind: EndpointProblems,
    destination: EndpointProblems,
}

#[derive(Clone, Copy, Default)]
struct EndpointProblems {
    address: Option<&'static str>,
    port: Option<&'static str>,
}

impl PortForwardForm {
    pub fn new(
        context: AreaContext,
        template: Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (shown, original) = match template {
            Template::New => (None, Fields::default()),
            Template::Edit(forward) => (Some(forward.clone()), Fields::of(forward)),
            Template::Copy(forward) => {
                let mut fields = Fields::of(forward);
                // One that is named after its rule gets another name with another port.
                if !fields.name.is_empty() {
                    fields.name += " copy";
                }
                (None, fields)
            }
        };
        let mut field = |text: &str, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text.to_owned())
            })
        };
        let name = field(&original.name, "Named after the ports");
        let mut endpoint = |text: &EndpointText, placeholder| EndpointFields {
            address: field(&text.address, placeholder),
            port: field(&text.port, "Port"),
        };
        let bind = endpoint(&original.bind, "IP address or localhost");
        let destination = endpoint(&original.destination, "Host name or IP address");
        let enter = [
            &name,
            &bind.address,
            &bind.port,
            &destination.address,
            &destination.port,
        ];
        let enter = enter.map(|field| {
            cx.subscribe_in(field, window, |form: &mut Self, _, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => form.save(window, cx),
                    // The hint depends on the address.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            })
        });
        let host = original.host;
        let choices = all_hosts(&context, host, cx);
        let host_menu = cx.new(|cx| {
            let mut menu = SelectState::new(choices, None, window, cx).searchable(true);
            if let Some(host) = host {
                menu.set_selected_value(&host, window, cx);
            }
            menu
        });
        let chosen =
            |form: &mut Self, _: Entity<_>, event: &SelectEvent<_>, cx: &mut Context<_>| {
                let SelectEvent::Confirm(host) = event else {
                    return;
                };
                form.host = *host;
                form.problems.host = None;
                cx.notify();
            };
        Self {
            _host_events: [
                cx.subscribe(&host_menu, chosen),
                cx.observe_in(&context.hosts, window, |form, _, window, cx| {
                    let choices = all_hosts(&form.context, form.host, cx);
                    form.host_menu
                        .update(cx, |menu, cx| menu.set_items(choices, window, cx));
                }),
            ],
            _vault_changes: cx.observe(&context.vault, |_, _, cx| cx.notify()),
            context,
            shown,
            name,
            kind: original.kind,
            host,
            host_menu,
            bind,
            destination,
            reconnects: original.reconnects,
            original,
            problems: Problems::default(),
            saving: None,
            focus: cx.focus_handle(),
            _enter: enter,
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The Port Forward it changes, unless it makes a new one.
    pub fn port_forward(&self) -> Option<PortForwardId> {
        self.shown.as_ref().map(|forward| forward.id)
    }

    /// Whether the Port Forward was deleted since the form opened.
    fn is_gone(&self, cx: &App) -> bool {
        let forwards = self.context.port_forwards.read(cx);
        let id = self.port_forward();
        id.is_some_and(|id| forwards.get(id, cx).is_none())
    }

    /// Whether something would be lost with the form. That includes what is just
    /// being saved, because it may fail.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original
    }

    /// Until it is known whether the Port Forward is saved, the form has to stay.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_saving() {
            cx.emit(PortForwardFormEvent::Cancelled);
        }
    }

    fn fields(&self, cx: &App) -> Fields {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let endpoint = |fields: &EndpointFields| EndpointText {
            address: text(&fields.address),
            port: text(&fields.port),
        };
        Fields {
            name: text(&self.name),
            kind: self.kind,
            host: self.host,
            bind: endpoint(&self.bind),
            destination: endpoint(&self.destination),
            reconnects: self.reconnects,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        let fields = self.fields(cx);
        let bind = fields.bind.check(|address| {
            let is_fine = fields.kind == Kind::Remote || can_listen_on(address);
            (!is_fine).then_some("The address to listen on is an IP address or localhost.")
        });
        let destination = match fields.kind {
            Kind::Dynamic => Ok(None),
            Kind::Local | Kind::Remote => fields.destination.check(|_| None).map(Some),
        };
        self.problems = Problems {
            host: fields.host.is_none().then_some("Choose a host."),
            bind: bind.as_ref().err().copied().unwrap_or_default(),
            destination: destination.as_ref().err().copied().unwrap_or_default(),
        };
        cx.notify();
        let (Some(host), Ok(bind), Ok(destination)) = (fields.host, bind, destination) else {
            return self.focus_first_problem(window, cx);
        };
        let rule = match (fields.kind, destination) {
            (Kind::Local, Some(destination)) => ForwardRule::Local { bind, destination },
            (Kind::Remote, Some(destination)) => ForwardRule::Remote { bind, destination },
            (Kind::Dynamic, _) | (_, None) => ForwardRule::Dynamic { bind },
        };
        let named = PortForward {
            id: PortForwardId::random(),
            name: match fields.name.is_empty() {
                true => name_after(&rule),
                false => fields.name,
            },
            host,
            rule,
            reconnects: fields.reconnects,
            deleted_at: None,
        };

        let is_gone = self.is_gone(cx);
        let forwards = self.context.port_forwards.clone();
        let (id, saved) = forwards.update(cx, |forwards, cx| match self.shown.clone() {
            Some(shown) if !is_gone => {
                let id = shown.id;
                let update = move |edited: &mut PortForward| *edited = PortForward { id, ..named };
                (id, forwards.update(shown, update, cx))
            }
            _ => (named.id, forwards.add(named, cx)),
        });
        self.saving = Some(cx.spawn(async move |form, cx| {
            let result = saved.await;
            // Fails when the window is gone.
            let _ = form.update(cx, |form, cx| {
                form.saving = None;
                cx.notify();
                cx.emit(match result {
                    Ok(()) => PortForwardFormEvent::Saved(id),
                    Err(_) => PortForwardFormEvent::NotSaved,
                });
            });
        }));
    }

    fn focus_first_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Problems {
            host,
            bind,
            destination,
        } = &self.problems;
        let wrong = [
            host.map(|_| self.host_menu.focus_handle(cx)),
            bind.address.map(|_| self.bind.address.focus_handle(cx)),
            bind.port.map(|_| self.bind.port.focus_handle(cx)),
            destination
                .address
                .map(|_| self.destination.address.focus_handle(cx)),
            destination
                .port
                .map(|_| self.destination.port.focus_handle(cx)),
        ];
        if let Some(first) = wrong.into_iter().flatten().next() {
            first.focus(window, cx);
        }
    }

    fn kind_choice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        RadioGroup::horizontal("forward-kind")
            .child(Radio::new("kind-local").label("Local"))
            .child(Radio::new("kind-remote").label("Remote"))
            .child(Radio::new("kind-dynamic").label("Dynamic"))
            .selected_index(KINDS.iter().position(|kind| *kind == self.kind))
            .disabled(self.is_saving())
            .on_change(cx.listener(|form, index: &usize, _, cx| {
                form.kind = KINDS[*index];
                form.problems = Problems::default();
                cx.notify();
            }))
    }

    /// Tells who else can use the port, if somebody can.
    fn exposure(&self, cx: &App) -> Option<&'static str> {
        let address = self.bind.address.read(cx).value();
        let address = address.trim();
        if address.is_empty() || is_loopback(address) {
            return None;
        }
        match self.kind {
            Kind::Remote => Some(
                "The host opens the port to others only if its GatewayPorts setting allows it.",
            ),
            Kind::Local | Kind::Dynamic => can_listen_on(address)
                .then_some("Others in the network can use this port without a password."),
        }
    }
}

/// Whether this device can listen there, as far as the text tells.
fn can_listen_on(address: &str) -> bool {
    is_loopback(address) || address.parse::<IpAddr>().is_ok()
}

fn all_hosts(
    context: &AreaContext,
    chosen: Option<HostId>,
    cx: &App,
) -> SearchableVec<HostChoice<HostId>> {
    let hosts = context.hosts.read(cx).list(cx);
    SearchableVec::new(host_choices(hosts, chosen, context, cx))
}

impl Default for Fields {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: Kind::default(),
            host: None,
            bind: EndpointText {
                address: LOOPBACK.to_owned(),
                port: String::new(),
            },
            destination: EndpointText::default(),
            reconnects: true,
        }
    }
}

impl Fields {
    fn of(forward: &PortForward) -> Self {
        let (kind, bind, destination) = match &forward.rule {
            ForwardRule::Local { bind, destination } => (Kind::Local, bind, Some(destination)),
            ForwardRule::Remote { bind, destination } => (Kind::Remote, bind, Some(destination)),
            ForwardRule::Dynamic { bind } => (Kind::Dynamic, bind, None),
        };
        Self {
            name: match follows_rule(forward) {
                true => String::new(),
                false => forward.name.clone(),
            },
            kind,
            host: Some(forward.host),
            bind: EndpointText::of(bind),
            destination: destination.map(EndpointText::of).unwrap_or_default(),
            reconnects: forward.reconnects,
        }
    }
}

impl EndpointText {
    fn of(endpoint: &Endpoint) -> Self {
        Self {
            address: endpoint.address.clone(),
            port: endpoint.port.to_string(),
        }
    }

    /// `check_address` tells what else can be wrong with one that is there.
    fn check(
        &self,
        check_address: impl FnOnce(&str) -> Option<&'static str>,
    ) -> Result<Endpoint, EndpointProblems> {
        let port = self.port.parse().ok().filter(|port| *port != 0);
        let problems = EndpointProblems {
            address: match self.address.is_empty() {
                true => Some("The address is missing."),
                false => check_address(&self.address),
            },
            port: port
                .is_none()
                .then_some("The port is a number from 1 to 65535."),
        };
        match port {
            Some(port) if problems.address.is_none() => Ok(Endpoint {
                address: self.address.clone(),
                port,
            }),
            _ => Err(problems),
        }
    }
}

impl EventEmitter<PortForwardFormEvent> for PortForwardForm {}

fn hint(id: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_size(tokens::FONT_SIZE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

/// The names of the elements of an [`Endpoint`].
struct EndpointNames {
    title: &'static str,
    address: (&'static str, &'static str),
    port: (&'static str, &'static str),
    address_problem: &'static str,
    port_problem: &'static str,
}

const BIND: EndpointNames = EndpointNames {
    title: "Listen on",
    address: ("listen-address", "Address to listen on"),
    port: ("listen-port", "Port to listen on"),
    address_problem: "listen-address-problem",
    port_problem: "listen-port-problem",
};

const DESTINATION: EndpointNames = EndpointNames {
    title: "Destination",
    address: ("destination-address", "Address of the destination"),
    port: ("destination-port", "Port of the destination"),
    address_problem: "destination-address-problem",
    port_problem: "destination-port-problem",
};

fn endpoint_fields(
    names: EndpointNames,
    fields: &EndpointFields,
    problems: EndpointProblems,
    is_saving: bool,
) -> Div {
    let input = |(id, label): (&'static str, &'static str), state| {
        Input::new(state)
            .aria_label(label)
            .readonly(is_saving)
            .id(id)
    };
    labelled(
        names.title,
        div()
            .flex()
            .gap(tokens::SPACE_S)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input(names.address, &fields.address)),
            )
            .child(
                div()
                    .w(PORT_WIDTH)
                    .flex_shrink_0()
                    .child(input(names.port, &fields.port)),
            ),
    )
    .children(
        problems
            .address
            .map(|text| named_problem(names.address_problem, text)),
    )
    .children(
        problems
            .port
            .map(|text| named_problem(names.port_problem, text)),
    )
}

impl Render for PortForwardForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        let purpose = match self.kind {
            Kind::Local => "Reach a service behind the host from this device.",
            Kind::Remote => "Let the host reach a service of this device or its network.",
            Kind::Dynamic => {
                "A SOCKS5 proxy on this device. Programs choose where to connect through the host."
            }
        };
        let Problems {
            host,
            bind,
            destination,
        } = self.problems;
        let mut fields: Vec<AnyElement> = vec![
            labelled(
                "Name",
                Input::new(&self.name)
                    .aria_label("Name")
                    .readonly(is_saving)
                    .id("forward-name"),
            )
            .into_any_element(),
            labelled("Kind", self.kind_choice(cx))
                .child(hint("forward-purpose", purpose))
                .into_any_element(),
            labelled(
                "Host",
                Select::new(&self.host_menu)
                    .id("choose-host")
                    .accessibility_label("Host")
                    .placeholder("Choose a host")
                    .search_placeholder("Search")
                    .disabled(is_saving),
            )
            .children(host.map(|text| named_problem("host-problem", text)))
            .into_any_element(),
            endpoint_fields(BIND, &self.bind, bind, is_saving)
                .children(self.exposure(cx).map(|text| hint("exposure", text)))
                .into_any_element(),
        ];
        if self.kind != Kind::Dynamic {
            let field = endpoint_fields(DESTINATION, &self.destination, destination, is_saving);
            fields.push(field.into_any_element());
        }
        let reconnects = Checkbox::new("forward-reconnects")
            .label("Reconnect automatically")
            .checked(self.reconnects)
            .disabled(is_saving)
            .on_change(cx.listener(|form, reconnects, _, cx| {
                form.reconnects = *reconnects;
                cx.notify();
            }));
        fields.push(reconnects.into_any_element());

        let is_gone = self.is_gone(cx);
        let title = match self.shown {
            Some(_) => "Edit port forward",
            None => "New port forward",
        };
        let save = Button::new("save-port-forward")
            .primary()
            .label(save_label(is_gone))
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx)));
        let cancel = Button::new("cancel-port-forward")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx)));
        let title = SectionHeading::new("port-forward-form-title", title);
        let gone = is_gone.then_some("This port forward was deleted meanwhile.");
        panel_form(title, gone, fields, save, cancel)
            .id("port-forward-form")
            .track_focus(&self.focus)
            // The fields leave Escape to the elements around them.
            .on_key_down(cx.listener(|form, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    form.cancel(cx);
                }
            }))
    }
}
