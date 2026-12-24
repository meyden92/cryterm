use std::cmp;

use cryterm_sync_protocol::{DeviceId, DeviceInfo, DeviceState};
use cryterm_ui::{ListColumn, ListRow, TruncatedText, tokens};
use cryterm_vault::{Contents, Device, RemovalKind};
use gpui_kit::{
    App, ClickEvent, Context, Entity, IntoElement, KeyDownEvent, Render, Role, SharedString,
    Subscription, Window,
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, VaultEvent,
    last_used::last_used,
    lost_secrets::lost_secrets,
    question::{Question, ask},
    row_selection::RowSelection,
    sync_texts::why_not_signed_in,
    vault_form::{hint, problem},
};

const COLUMNS: [ListColumn; 2] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Last contact",
        share: 3.,
    },
];

/// What a device is called that only the Sync Server knows.
const UNKNOWN: &str = "Unknown device";

/// Lists the devices that have the synced Vault, renames them and takes it from them.
pub(crate) struct DevicesSection {
    context: AreaContext,
    rows: RowSelection<DeviceId>,
    renaming: Option<Renaming>,
    /// Whether the user looks at what to replace after a device was lost.
    shows_secrets: bool,
    /// Why the last removal has not worked.
    problem: Option<&'static str>,
    _changes: [Subscription; 3],
}

struct Renaming {
    device: DeviceId,
    former_name: String,
    name: Entity<InputState>,
    _events: Subscription,
}

#[derive(Clone)]
struct Row {
    id: DeviceId,
    /// `None` if the device is not in the Vault.
    name: Option<String>,
    state: String,
    is_own: bool,
    removed: Option<RemovalKind>,
}

/// Knows the state of a device in the Vault that is not this one. `known` is what the Sync
/// Server tells, if it does, and `is_sent` whether it has the removal in the Vault.
fn describe(device: &Device, known: Option<&[DeviceInfo]>, is_sent: bool) -> String {
    let info = known.map(|known| known.iter().find(|info| info.id == device.id));
    match (device.removed, info) {
        (Some(_), Some(Some(info))) if info.state != DeviceState::Removed => "Removing…".to_owned(),
        (Some(_), None) if !is_sent => "Removing…".to_owned(),
        (Some(removal), _) => match removal.kind {
            RemovalKind::Removed => "Removed".to_owned(),
            RemovalKind::Lost => "Lost".to_owned(),
        },
        // Offline, nobody knows.
        (None, None) => String::new(),
        (None, Some(Some(info))) => last_contact(info),
        (None, Some(None)) => "No longer syncing".to_owned(),
    }
}

fn last_contact(info: &DeviceInfo) -> String {
    match info.state {
        DeviceState::Approved => last_used(Some(info.last_seen)),
        DeviceState::Waiting => "Waiting for approval".to_owned(),
        DeviceState::Removed => "No longer syncing".to_owned(),
    }
}

/// This device first, and those that were removed at the end.
fn rows(own: DeviceId, contents: &Contents, known: Option<&[DeviceInfo]>) -> Vec<Row> {
    let devices = &contents.devices;
    let base = contents.sync.as_ref().and_then(|sync| sync.base.as_ref());
    let is_sent = |id| {
        let mut sent = base.iter().flat_map(|base| &base.shared.devices);
        sent.any(|device| device.id == id && device.removed.is_some())
    };
    let in_vault = devices.iter().map(|device| {
        let is_own = device.id == own;
        Row {
            id: device.id,
            name: Some(device.name.clone()),
            state: match is_own {
                true => "This device".to_owned(),
                false => describe(device, known, is_sent(device.id)),
            },
            is_own,
            removed: device.removed.map(|removal| removal.kind),
        }
    });
    let unknown = known.unwrap_or_default().iter().filter(|info| {
        info.state != DeviceState::Removed && devices.iter().all(|device| device.id != info.id)
    });
    let unknown = unknown.map(|info| Row {
        id: info.id,
        name: None,
        state: last_contact(info),
        is_own: false,
        removed: None,
    });
    let mut rows: Vec<_> = in_vault.chain(unknown).collect();
    rows.sort_by_key(|row| (cmp::Reverse(row.is_own), row.removed.is_some()));
    rows
}

impl DevicesSection {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: [
                cx.observe(&context.sync, |_, _, cx| cx.notify()),
                cx.observe(&context.vault, |_, _, cx| cx.notify()),
                cx.subscribe(&context.vault, |section, _, event, _| {
                    if *event == VaultEvent::Locked {
                        section.renaming = None;
                        section.shows_secrets = false;
                        section.problem = None;
                    }
                }),
            ],
            context,
            rows: RowSelection::default(),
            renaming: None,
            shows_secrets: false,
            problem: None,
        }
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let vault = self.context.vault.read(cx);
        let (Some(own), Some(contents)) = (vault.own_device(), vault.contents()) else {
            return Vec::new();
        };
        rows(own, contents, self.context.sync.read(cx).devices())
    }

    fn start_renaming(
        &mut self,
        device: DeviceId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let former_name = name.clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
        name.update(cx, |name, cx| name.focus(window, cx));
        let events = cx.subscribe(&name, |section, _, event, cx| {
            if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                section.rename(cx);
            }
        });
        self.renaming = Some(Renaming {
            device,
            former_name,
            name,
            _events: events,
        });
        cx.notify();
    }

    /// The window tells if this fails.
    fn rename(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let name = renaming.name.read(cx).value().trim().to_owned();
        // Otherwise it could undo what another device has made of the name meanwhile.
        if name.is_empty() || name == renaming.former_name {
            return;
        }
        let rename = move |contents: &mut Contents| {
            contents.rename_device(renaming.device, name);
        };
        self.context
            .vault
            .update(cx, |vault, cx| vault.change(rename, cx).detach());
    }

    fn ask_to_remove(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let name = row.name.as_deref().unwrap_or(UNKNOWN);
        let when = match self.context.sync.read(cx).devices() {
            Some(_) => "It loses its access at once",
            None => "It loses its access as soon as this device is connected to the server again",
        };
        let question = Question {
            title: format!("Remove “{name}”?").into(),
            description: format!(
                "{when}, and its vault locks when it is open there and connected the next time. \
                 After that, only the recovery code opens it there. What was changed on it since \
                 its last contact stays there."
            )
            .into(),
            is_production: false,
            details: None,
            yes: || {
                let button = Button::new("confirm-removal");
                button.danger().label("Remove")
            },
        };
        let (section, device) = (cx.weak_entity(), row.id);
        let remove = move |_: &mut Window, cx: &mut App| {
            // The section lives as long as the window.
            let _ = section.update(cx, |section, cx| section.remove(device, cx));
        };
        ask(question, remove, self.context.sessions.clone(), window, cx);
    }

    fn ask_to_report(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let name = row.name.as_deref().unwrap_or(UNKNOWN);
        let question = Question {
            title: format!("Report “{name}” as lost?").into(),
            description: "It loses its access, and the vault gets a new key that nobody can learn \
                          from that device. You also get a new recovery code to write down, and the \
                          old one stops working. If you use Quick Unlock, switch it on again \
                          afterwards on every device. Whoever has the device may already know what \
                          is in the vault now, so CryTerm lists what to replace on your hosts."
                .into(),
            is_production: false,
            details: None,
            yes: || {
                let button = Button::new("confirm-loss");
                button.danger().label("Report as lost")
            },
        };
        let (section, device) = (cx.weak_entity(), row.id);
        let report = move |_: &mut Window, cx: &mut App| {
            // The section lives as long as the window.
            let _ = section.update(cx, |section, cx| {
                let sync = &section.context.sync;
                sync.update(cx, |sync, cx| sync.report_lost(device, cx));
                section.show_secrets(cx);
            });
        };
        ask(question, report, self.context.sessions.clone(), window, cx);
    }

    fn show_secrets(&mut self, cx: &mut Context<Self>) {
        self.shows_secrets = true;
        cx.notify();
    }

    /// What to replace after a device was lost.
    fn secrets(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let contents = self.context.vault.read(cx).contents();
        let contents = contents.filter(|_| self.shows_secrets)?;
        let close = Button::new("close-lost-secrets").label("Done");
        let close = close.on_click(cx.listener(|section, _, _, cx| {
            section.shows_secrets = false;
            cx.notify();
        }));
        let text = "Whoever has a lost device may know these. Replace them on your hosts, and then \
                    in the vault. What you have replaced already is still in this list.";
        Some(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_M)
                .child(hint(text))
                .child(lost_secrets(contents))
                .child(div().flex().child(close)),
        )
    }

    fn remove(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        self.problem = None;
        let sync = &self.context.sync;
        let removed = sync.update(cx, |sync, cx| sync.remove(device, cx));
        cx.spawn(async move |section, cx| {
            let problem = removed.await.err().map(why_not_signed_in);
            // Fails when the window is gone.
            let _ = section.update(cx, |section, cx| {
                section.problem = problem;
                cx.notify();
            });
        })
        .detach();
    }

    fn menu(&self, row: &Row, cx: &Context<Self>) -> impl IntoElement + use<> {
        let section = cx.weak_entity();
        let name = row.name.as_deref().unwrap_or(UNKNOWN);
        let label = format!("Device {name}");
        let row = row.clone();
        Button::new("device-menu")
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .accessibility_label(label)
            .dropdown_menu(move |menu, _, _| {
                let on_click = |run: fn(&mut Self, &Row, &mut Window, &mut Context<Self>)| {
                    let (section, row) = (section.clone(), row.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let (section, row) = (section.clone(), row.clone());
                        // The menu closes first and gives the keyboard back.
                        window.defer(cx, move |window, cx| {
                            // The section lives as long as the window.
                            let _ =
                                section.update(cx, |section, cx| run(section, &row, window, cx));
                        });
                    }
                };
                let rename = on_click(|section, row, window, cx| {
                    let name = row.name.clone().unwrap_or_default();
                    section.start_renaming(row.id, name, window, cx);
                });
                let remove = on_click(Self::ask_to_remove);
                let report = on_click(Self::ask_to_report);
                let show = on_click(|section, _, _, cx| section.show_secrets(cx));
                let (is_known, is_lost) =
                    (row.name.is_some(), row.removed == Some(RemovalKind::Lost));
                menu.when(is_known && row.removed.is_none(), |menu| {
                    menu.item(PopupMenuItem::new("Rename").on_click(rename))
                })
                .when(!row.is_own && row.removed.is_none(), |menu| {
                    menu.item(PopupMenuItem::new("Remove…").on_click(remove))
                })
                .when(is_known && !row.is_own && !is_lost, |menu| {
                    menu.item(PopupMenuItem::new("Report as lost…").on_click(report))
                })
                .when(is_lost, |menu| {
                    menu.item(PopupMenuItem::new("What to replace").on_click(show))
                })
            })
    }

    fn row(&mut self, row: &Row, is_tab_stop: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = row.id;
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        let name = row.name.as_deref().unwrap_or(UNKNOWN).to_owned();
        let renaming = self.renaming.as_ref().filter(|it| it.device == id);
        let label = match row.state.as_str() {
            "" => name.clone(),
            state => format!("{name}, {state}"),
        };
        let name = match renaming {
            Some(renaming) => Input::new(&renaming.name)
                .small()
                .aria_label("Name of the device")
                .into_any_element(),
            None => TruncatedText::new("name", name).into_any_element(),
        };
        let element_id = SharedString::from(format!("device-{id}"));
        ListRow::new(element_id, label, &focus, &COLUMNS)
            .selected(self.rows.selected == Some(id))
            .child(name)
            .child(TruncatedText::new("state", row.state.clone()))
            .on_click(cx.listener(move |section, _, _, cx| {
                section.rows.selected = Some(id);
                cx.notify();
            }))
            .actions(self.menu(row, cx))
    }

    fn follow_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_escape = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
        if is_escape && self.renaming.take().is_some() {
            cx.stop_propagation();
            return cx.notify();
        }
        let ids: Vec<_> = self.rows(cx).iter().map(|row| row.id).collect();
        if self.rows.follow_key(event, &ids, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for DevicesSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows(cx);
        let selected = rows.iter().find(|row| self.rows.selected == Some(row.id));
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = selected.or(rows.first()).map(|row| row.id);
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                self.row(row, Some(row.id) == tab_stop, cx)
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                div()
                    .id("devices")
                    .role(Role::ListBox)
                    .aria_label("Devices with this vault")
                    // The field of a name leaves Escape to the elements around it.
                    .on_key_down(cx.listener(Self::follow_key))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .children(self.problem.map(problem))
            .children(self.secrets(cx))
    }
}
