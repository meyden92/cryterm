use cryterm_terminal::MonitorElement;
use cryterm_ui::{TruncatedText, tokens};
use gpui_kit::{
    AnyElement, App, AppContext, Focusable, FontWeight, IntoElement, Keystroke, Pixels, Role,
    SharedString, TestSupportExt, WeakEntity, Window,
    assets::IconName,
    base::actions::Cancel,
    component::{
        Disableable, Icon, Sizable, WindowExt,
        button::Button,
        command::{Command as CommandList, CommandGroup, CommandItem, CommandState},
        dialog::{DialogEntrance, DialogId},
        kbd::Kbd,
    },
    div,
    prelude::*,
    px,
};

use crate::{AREAS, AppWindow, COMMANDS, Command, Host, Hosts, Run, SessionTab, Sessions};

const WIDTH: Pixels = px(600.);
const FIELD_MAX_WIDTH: Pixels = px(320.);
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
    Session(WeakEntity<SessionTab>),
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
    pub nothing_found: &'static str,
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
                let nothing_found = offer.nothing_found;
                move |_, _, _| {
                    div()
                        .id("nothing-found")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(nothing_found)
                        .py(tokens::SPACE_XL)
                        .text_center()
                        .text_size(tokens::FONT_SIZE_M)
                        .text_color(tokens::TEXT_MUTED)
                        .child(nothing_found)
                }
            });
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

/// Looks like a search field, but opens the Command Palette, which has one.
pub(crate) fn field(cx: &App) -> Button {
    let keys = Command::OpenCommandPalette.keys(cx);
    Button::new("find-host")
        .outline()
        .accessibility_label(PLACEHOLDER)
        .flex_1()
        .min_w_0()
        .max_w(FIELD_MAX_WIDTH)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .text_size(tokens::FONT_SIZE_M)
                .text_color(tokens::TEXT_MUTED)
                .child(Icon::new(IconName::Search).size(tokens::FONT_SIZE_L))
                .child(div().flex_1().min_w_0().truncate().child(PLACEHOLDER))
                .children(keys.map(|keys| Kbd::new(keys).text_size(tokens::FONT_SIZE_S))),
        )
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(Run(Command::OpenCommandPalette)), cx);
        })
}

pub(crate) fn sessions(sessions: &Sessions, cx: &App) -> CommandGroup {
    let entries = sessions.tabs().iter().map(|tab| Entry {
        command: Command::ShowSession(tab.entity_id()),
        title: tab.read(cx).title(),
        keywords: Vec::new(),
        mark: Mark::Session(tab.downgrade()),
        hint: Some(Hint::Text("Go to tab".into())),
    });
    group("Sessions", entries)
}

pub(crate) fn hosts(hosts: &Hosts) -> CommandGroup {
    let entries = hosts.list().iter().map(|host| {
        let Host { target, .. } = host;
        let address = SharedString::from(format!("{}@{}", target.user, target.host));
        let mut keywords = vec![address.clone()];
        keywords.extend(host.group.as_ref().map(SharedString::from));
        Entry {
            command: Command::Connect(host.id),
            title: SharedString::from(&host.name),
            keywords,
            mark: Mark::Icon(IconName::Server),
            hint: Some(Hint::Text(address)),
        }
    });
    group("Hosts", entries)
}

pub(crate) fn areas() -> CommandGroup {
    let entries = AREAS.iter().enumerate().map(|(index, area)| Entry {
        command: Command::ShowArea(index),
        title: area.name.into(),
        keywords: Vec::new(),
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
        command: entry.command,
        title: entry.title.into(),
        keywords: Vec::new(),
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
        keywords.chain([entry.title.clone()])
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
            keywords,
            mark,
            hint,
        } = self;
        CommandItem::new()
            .label(title.clone())
            .keywords(keywords)
            .action(Box::new(Run(command)))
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
                            .child(TruncatedText::new("title", title.clone())),
                    )
                    .children(hint.clone().map(Hint::render))
            })
    }
}

impl Mark {
    fn render(self, cx: &App) -> AnyElement {
        let icon = match self {
            Self::Icon(icon) => icon,
            Self::Session(tab) => {
                let tab = tab.upgrade();
                if let Some(monitor) = tab.as_ref().and_then(|tab| tab.read(cx).monitor()) {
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
