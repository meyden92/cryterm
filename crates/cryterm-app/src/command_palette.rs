use std::{cell::RefCell, mem, rc::Rc};

use cryterm_terminal::MonitorElement;
use cryterm_ui::{ProductionMark, TruncatedText, tokens};
use cryterm_vault::{Host, Side, SshKey};
use gpui_kit::{
    AnyElement, App, AppContext, Entity, Focusable, FontWeight, IntoElement, Keystroke, Pixels,
    Role, SharedString, TestSupportExt, WeakEntity, Window,
    assets::IconName,
    base::actions::Cancel,
    component::{
        Disableable, Icon, IndexPath, Sizable, WindowExt,
        command::{Command as CommandList, CommandGroup, CommandItem, CommandState},
        dialog::{DialogEntrance, DialogId},
        kbd::Kbd,
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AREAS, AppWindow, COMMANDS, Command, Hosts, PaneTarget, PortForwards, QuickTarget, Run,
    SessionPane, Sessions, TerminalPane, Workspaces, history_section::rule_text, hosts::PRODUCTION,
    parse_quick_target, quick_target::user_at_address,
};

const WIDTH: Pixels = px(600.);
/// With the padding that GPUI Kit adds, a row is 36 px high.
const ROW_CONTENT_HEIGHT: Pixels = px(24.75);

const MONITOR_WIDTH: Pixels = px(36.);

/// Tells what the whole Command Palette is for.
pub(crate) const PLACEHOLDER: &str = "Find a host or run a command";

/// What the start of a row shows.
#[derive(Clone)]
enum Mark {
    Icon(IconName),
    /// The monitor of the Session, or an icon while it is not connected.
    Session(WeakEntity<SessionPane>),
}

/// What the end of a row shows.
#[derive(Clone)]
enum Hint {
    Text(SharedString),
    Shortcut(Keystroke),
}

/// What the Command Palette contains.
pub(crate) struct Offer {
    pub groups: Vec<CommandGroup>,
    pub placeholder: &'static str,
    pub nothing_found: SharedString,
    /// Set if the search field also takes a target of Quick Connect.
    pub quick_connect: Option<QuickConnect>,
}

#[derive(Clone)]
pub(crate) struct QuickConnect {
    pub hosts: Entity<Hosts>,
    /// Where the terminal comes beside the active one, instead of into a new tab.
    pub side: Option<Side>,
}

/// The entry of Quick Connect, or an empty group.
struct QuickEntry {
    group: CommandGroup,
    /// Whether it still has to be selected, because the search selects its own first
    /// result.
    is_new: bool,
}

impl QuickEntry {
    fn none() -> Self {
        Self {
            group: CommandGroup::new(),
            is_new: false,
        }
    }
}

/// Opens the Command Palette. Its entries stay as they are, so that none takes
/// the place of the one that the user is about to choose.
pub(crate) fn open(
    offer: Offer,
    app_window: WeakEntity<AppWindow>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let state = cx.new(|cx| CommandState::new(window, cx));
    let quick_entry = Rc::new(RefCell::new(QuickEntry::none()));
    window.open_dialog(cx, move |dialog, window, cx| {
        // A press beside the entries, such as on the title bar, takes the
        // keyboard away from the search field.
        state.focus_handle(cx).focus(window, cx);
        let close = {
            let app_window = app_window.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ =
                    app_window.update(cx, |app_window, cx| app_window.close_palette(window, cx));
            }
        };
        let list = CommandList::new(&state)
            .large()
            .bordered(false)
            .max_h(window.viewport_size().height / 2.)
            .rounded(tokens::RADIUS_L)
            .placeholder(offer.placeholder)
            .empty({
                let nothing_found = offer.nothing_found.clone();
                move |_, _, _| {
                    div()
                        .id("nothing-found")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(nothing_found.clone())
                        .py(tokens::SPACE_XL)
                        .text_center()
                        .text_size(tokens::FONT_SIZE_M)
                        .text_color(tokens::TEXT_MUTED)
                        .child(nothing_found.clone())
                }
            });
        let list = match offer.quick_connect.clone() {
            Some(QuickConnect { hosts, side }) => {
                let (quick_entry, state) = (quick_entry.clone(), state.downgrade());
                list.on_query(move |text, window, cx| {
                    let entry = quick_connect(text, side, hosts.read(cx), cx);
                    if entry.is_new {
                        // Until it is selected, Enter must not run what the search has
                        // found, such as another Host. Fails when the palette is gone.
                        let _ = state.update(cx, |state, cx| {
                            state.set_selected_index(None, window, cx);
                        });
                    }
                    *quick_entry.borrow_mut() = entry;
                    window.refresh();
                })
            }
            None => list,
        };
        if mem::take(&mut quick_entry.borrow_mut().is_new) {
            let state = state.clone();
            // The list knows the entry only after this frame.
            window.defer(cx, move |window, cx| {
                state.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::default()), window, cx);
                });
            });
        }
        // Always there, so that the other groups keep their places.
        let list = list.group(quick_entry.borrow().group.clone());
        let list = offer.groups.iter().cloned().fold(list, CommandList::group);
        dialog
            .entrance(DialogEntrance::None)
            .close_button(false)
            .width(WIDTH)
            .margin_top(window.viewport_size().height / 6.)
            .p_0()
            // GPUI Kit would close it without telling the window.
            .on_ok(|_, _, _| false)
            .on_cancel({
                let close = close.clone();
                move |_, window, cx| {
                    close(window, cx);
                    false
                }
            })
            .child(
                div()
                    .id("command-palette")
                    .test_support()
                    // Otherwise the first Escape only clears the search.
                    .capture_action(move |_: &Cancel, window, cx| {
                        cx.stop_propagation();
                        close(window, cx);
                    })
                    .child(list),
            )
    })
}

fn quick_connect(text: &str, side: Option<Side>, hosts: &Hosts, cx: &App) -> QuickEntry {
    // The search has to find the entry by whatever the user has typed.
    let found_by = [SharedString::from(text.trim().to_owned())];
    match parse_quick_target(text) {
        None => QuickEntry::none(),
        Some(Ok(target)) => {
            let host = hosts.for_target(&target, cx);
            let place = match host {
                Some(host) => user_at_address(&hosts.user(host, cx), &host.address, host.port),
                None => target.to_string(),
            };
            let entry = Entry {
                title: format!("Connect to {place}").into(),
                keywords: found_by.into(),
                is_production: host.is_some_and(|host| host.is_production),
                mark: Mark::Icon(IconName::SquareTerminal),
                hint: host.map(|host| Hint::Text(SharedString::from(&host.name))),
                command: Command::QuickConnect(target, side),
            };
            QuickEntry {
                group: CommandGroup::new().item(entry.into_item()),
                is_new: true,
            }
        }
        Some(Err(error)) => {
            let error = SharedString::from(error.to_string());
            let item = CommandItem::new()
                .label(error.clone())
                .keywords(found_by)
                .disabled(true)
                .child(move |_, _| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(ROW_CONTENT_HEIGHT)
                        .flex()
                        .items_center()
                        .text_size(tokens::FONT_SIZE_M)
                        .child(TruncatedText::new("quick-connect-error", error.clone()))
                });
            QuickEntry {
                group: CommandGroup::new().item(item),
                is_new: false,
            }
        }
    }
}

/// The ways to log in to the target.
pub(crate) fn keys(target: &QuickTarget, side: Option<Side>, keys: &[&SshKey]) -> CommandGroup {
    let entry = |key: Option<&SshKey>| Entry {
        command: Command::ConnectWith(target.clone(), key.map(|key| key.id), side),
        title: match key {
            Some(key) => SharedString::from(&key.name),
            None => "No key, ask for a password".into(),
        },
        keywords: Vec::new(),
        is_production: false,
        mark: Mark::Icon(match key {
            Some(_) => IconName::KeyRound,
            None => IconName::SquareTerminal,
        }),
        hint: None,
    };
    let entries = keys.iter().map(|key| Some(*key)).chain([None]).map(entry);
    group("Log in with", entries)
}

pub(crate) fn sessions(sessions: &Sessions, cx: &App) -> CommandGroup {
    let entries = sessions.terminals(cx).map(|terminal| Entry {
        command: Command::ShowTerminal(terminal.id()),
        title: terminal.title(cx),
        keywords: Vec::new(),
        is_production: terminal.is_production(cx),
        mark: match terminal {
            TerminalPane::Session(pane) => Mark::Session(pane.downgrade()),
            TerminalPane::LocalShell(_) => Mark::Icon(IconName::SquareTerminal),
        },
        hint: Some(Hint::Text("Go to tab".into())),
    });
    group("Sessions", entries)
}

pub(crate) fn workspaces(workspaces: &Workspaces, cx: &App) -> CommandGroup {
    let entries = workspaces.matching("", cx).into_iter().map(|workspace| {
        let terminals = workspaces.terminals(workspace, cx);
        let hint = SharedString::from(terminals.join(", "));
        Entry {
            command: Command::OpenWorkspace(workspace.id),
            title: SharedString::from(&workspace.name),
            keywords: terminals.into_iter().map(SharedString::from).collect(),
            is_production: false,
            mark: Mark::Icon(IconName::LayoutDashboard),
            hint: Some(Hint::Text(hint)),
        }
    });
    group("Workspaces", entries)
}

/// What a new terminal can be for. `then` tells what choosing it does.
pub(crate) fn targets(
    app_window: &AppWindow,
    then: impl Fn(PaneTarget) -> Command,
    cx: &App,
) -> Vec<CommandGroup> {
    let to_host = |host: &Host| then(PaneTarget::Host(Box::new(host.clone())));
    let local_shell = Entry {
        command: then(PaneTarget::LocalShell),
        title: "Local shell".into(),
        keywords: Vec::new(),
        is_production: false,
        mark: Mark::Icon(IconName::SquareTerminal),
        hint: None,
    };
    vec![
        hosts(app_window.hosts().read(cx), to_host, cx),
        group("This computer", [local_shell].into_iter()),
    ]
}

pub(crate) fn hosts(hosts: &Hosts, then: impl Fn(&Host) -> Command, cx: &App) -> CommandGroup {
    let entries = hosts.list(cx).map(|host| {
        let address = SharedString::from(hosts.user_at_host(host, cx));
        let mut keywords = vec![address.clone()];
        let details = host.group.iter().chain(&host.tags).chain([&host.notes]);
        keywords.extend(details.map(SharedString::from));
        Entry {
            command: then(host),
            title: SharedString::from(&host.name),
            keywords,
            is_production: host.is_production,
            mark: Mark::Icon(IconName::Server),
            hint: Some(Hint::Text(address)),
        }
    });
    group("Hosts", entries)
}

/// Leads to the files of the Hosts.
pub(crate) fn files_of_hosts(hosts: &Hosts, cx: &App) -> CommandGroup {
    let entries = hosts.list(cx).map(|host| Entry {
        command: Command::BrowseFiles(host.id),
        title: format!("Browse files on {}", host.name).into(),
        keywords: vec![hosts.user_at_host(host, cx).into()],
        is_production: host.is_production,
        mark: Mark::Icon(IconName::Folder),
        hint: None,
    });
    group("Files", entries)
}

/// Sorted by name. The hint is there as long as choosing one inserts it.
pub(crate) fn snippets(app_window: &AppWindow, cx: &App) -> CommandGroup {
    let takes_input = app_window.terminal_for_snippet(cx).is_some();
    let mut snippets: Vec<_> = app_window.snippets().read(cx).list(cx).collect();
    snippets.sort_by_cached_key(|snippet| snippet.name.to_lowercase());
    let entries = snippets.into_iter().map(|snippet| {
        let details = [&snippet.command].into_iter().chain(&snippet.group);
        Entry {
            command: Command::InsertSnippet(snippet.id),
            title: SharedString::from(&snippet.name),
            keywords: details.map(SharedString::from).collect(),
            is_production: false,
            mark: Mark::Icon(IconName::CodeXml),
            hint: takes_input.then(|| Hint::Text("Insert".into())),
        }
    });
    group("Snippets", entries)
}

pub(crate) fn port_forwards(forwards: &PortForwards, hosts: &Hosts, cx: &App) -> CommandGroup {
    let entries = forwards.list(cx).map(|forward| Entry {
        command: Command::TogglePortForward(forward.id),
        title: SharedString::from(&forward.name),
        keywords: vec![
            rule_text(&forward.rule).into(),
            forwards.host_name(forward, cx).into(),
        ],
        is_production: hosts.is_production(forward.host, cx),
        mark: Mark::Icon(IconName::ArrowLeftRight),
        hint: Some(Hint::Text(match forwards.state(forward.id).goes_on() {
            true => "Stop".into(),
            false => "Start".into(),
        })),
    });
    group("Port forwards", entries)
}

pub(crate) fn areas() -> CommandGroup {
    let entries = AREAS.iter().enumerate().map(|(index, area)| Entry {
        command: Command::ShowArea(index),
        title: area.name.into(),
        keywords: Vec::new(),
        is_production: false,
        mark: Mark::Icon(area.icon),
        hint: None,
    });
    group("Areas", entries)
}

pub(crate) fn commands(app_window: &AppWindow, cx: &App) -> CommandGroup {
    let offered = COMMANDS
        .iter()
        .filter(|entry| (entry.is_offered)(app_window, cx));
    let entries = offered.map(|entry| Entry {
        command: entry.command.clone(),
        title: entry.title.into(),
        keywords: Vec::new(),
        is_production: false,
        mark: Mark::Icon(entry.icon),
        hint: entry.command.keys(cx).map(Hint::Shortcut),
    });
    group("Commands", entries)
}

struct Entry {
    command: Command,
    title: SharedString,
    /// What the search finds it by, besides its title.
    keywords: Vec<SharedString>,
    is_production: bool,
    mark: Mark,
    hint: Option<Hint>,
}

/// The heading is a row that nobody can choose, because GPUI Kit's own is too
/// small. The search keeps it as long as it finds an entry below it.
fn group(title: &'static str, entries: impl Iterator<Item = Entry>) -> CommandGroup {
    let entries: Vec<_> = entries.collect();
    if entries.is_empty() {
        return CommandGroup::new();
    }
    let found_by = entries.iter().flat_map(|entry| {
        let keywords = entry.keywords.iter().cloned();
        let production = entry.is_production.then(|| PRODUCTION.into());
        keywords.chain([entry.title.clone()]).chain(production)
    });
    let heading = CommandItem::new()
        .keywords(found_by)
        .disabled(true)
        .child(move |_, _| {
            div()
                .id("heading")
                .test_support()
                .role(Role::Heading)
                .aria_label(title)
                .text_size(tokens::FONT_SIZE_S)
                .font_weight(FontWeight::MEDIUM)
                .child(title)
        });
    CommandGroup::new()
        .item(heading)
        .items(entries.into_iter().map(Entry::into_item))
}

impl Entry {
    fn into_item(self) -> CommandItem {
        let Self {
            command,
            title,
            mut keywords,
            is_production,
            mark,
            hint,
        } = self;
        if is_production {
            keywords.push(PRODUCTION.into());
        }
        CommandItem::new()
            .label(title.clone())
            .keywords(keywords)
            .action(Box::new(Run(command.clone())))
            .child(move |_, cx| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h(ROW_CONTENT_HEIGHT)
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .text_size(tokens::FONT_SIZE_M)
                    .child(mark.clone().render(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(tokens::SPACE_S)
                            .child(TruncatedText::new("title", title.clone()))
                            .when(is_production, |title| {
                                title.child(ProductionMark::new("production"))
                            }),
                    )
                    .children(hint.clone().map(Hint::render))
            })
    }
}

impl Mark {
    fn render(self, cx: &App) -> AnyElement {
        let icon = match self {
            Self::Icon(icon) => icon,
            Self::Session(pane) => {
                let pane = pane.upgrade();
                if let Some(monitor) = pane.as_ref().and_then(|pane| pane.read(cx).monitor()) {
                    return div()
                        .w(MONITOR_WIDTH)
                        .h_full()
                        .flex_shrink_0()
                        .border_1()
                        .border_color(tokens::BORDER)
                        .child(MonitorElement::new(monitor.clone()))
                        .into_any_element();
                }
                IconName::SquareTerminal
            }
        };
        Icon::new(icon).size(tokens::FONT_SIZE_L).into_any_element()
    }
}

impl Hint {
    fn render(self) -> impl IntoElement {
        let hint = div()
            .max_w(WIDTH / 2.)
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED);
        match self {
            Self::Text(text) => hint.child(TruncatedText::new("hint", text)),
            Self::Shortcut(keys) => hint.child(Kbd::new(keys).text_size(tokens::FONT_SIZE_S)),
        }
    }
}
