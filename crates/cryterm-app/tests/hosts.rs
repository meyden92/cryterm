//! The area "Hosts" and the side panel, with Hosts that are given as data.

mod support;

use std::{net::TcpListener, time::SystemTime};

use cryterm_app::{AppWindow, Host, LaunchTarget, SessionState};
use cryterm_ssh::{PrivateKey, SessionTimings, load_private_key};
use gpui_kit::{
    ElementId, Role, TestAppContext,
    base::Root,
    px,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use support::{generate_key, session::Window};

/// Every test uses a name of its own.
fn key(test: &str) -> PrivateKey {
    load_private_key(&generate_key(&format!("hosts-{test}"), "")).unwrap()
}

/// A Host that nobody connects to.
fn host(name: &str, group: Option<&str>, key: &PrivateKey) -> Host {
    let target = LaunchTarget {
        host: "192.0.2.10".to_owned(),
        port: 2222,
        user: "alice".to_owned(),
        key: key.clone(),
        timings: SessionTimings::default(),
    };
    Host {
        name: name.to_owned(),
        group: group.map(str::to_owned),
        ..target.into()
    }
}

/// A Host that accepts connections, but never says anything.
fn silent_host(name: &str, key: &PrivateKey) -> (TcpListener, Host) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut host = host(name, None, key);
    host.target.host = "127.0.0.1".to_owned();
    host.target.port = listener.local_addr().unwrap().port();
    (listener, host)
}

fn tab_names(window: &mut Window) -> Vec<String> {
    window.tabs().into_iter().map(|(name, _)| name).collect()
}

fn elements(window: &mut Window, role: Role) -> Vec<ElementSnapshot> {
    window.draw();
    window.update(|window, _| window.find_all_by_role(role))
}

fn labels(window: &mut Window, role: Role) -> Vec<String> {
    let elements = elements(window, role).into_iter();
    let labels = elements.map(|element| element.label().unwrap().to_owned());
    labels.collect()
}

fn card(window: &mut Window, name: &str) -> ElementSnapshot {
    let cards = elements(window, Role::ListBoxOption);
    let mut cards = cards.into_iter();
    let card = cards.find(|card| card.label() == Some(name));
    card.unwrap_or_else(|| panic!("no card for {name}"))
}

fn click_card(window: &mut Window, name: &str) {
    let id = card(window, name).path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
}

fn double_click_card(window: &mut Window, name: &str) {
    let id = card(window, name).path().last().unwrap().clone();
    window.update(|window, cx| window.double_click(id, cx));
}

fn selected_cards(window: &mut Window) -> Vec<String> {
    let mut cards = elements(window, Role::ListBoxOption);
    cards.retain(|card| card.selected() == Some(true));
    let names = cards.iter().map(|card| card.label().unwrap().to_owned());
    names.collect()
}

fn focused_card(window: &mut Window) -> Option<String> {
    let mut cards = elements(window, Role::ListBoxOption).into_iter();
    let card = cards.find(|card| card.focused() == Some(true))?;
    Some(card.label().unwrap().to_owned())
}

/// Presses Tab until a card has the keyboard.
fn tab_to_cards(window: &mut Window) {
    for _ in 0..20 {
        window.press("tab");
        if focused_card(window).is_some() {
            return;
        }
    }
    panic!("Tab does not lead to the cards");
}

/// Presses the key until the button has the keyboard.
fn move_to_button(window: &mut Window, key: &str, button: &'static str) {
    for _ in 0..20 {
        window.press(key);
        window.draw();
        if window.update(|window, _| window.find(button).focused()) == Some(true) {
            return;
        }
    }
    panic!("{key} does not lead to {button}");
}

#[gpui_kit::test]
async fn shows_the_hosts_by_group(cx: &mut TestAppContext) {
    let key = key("groups");
    let hosts = [
        ("mosel", Some("Studio")),
        ("stray", None),
        ("birch", Some("homelab")),
        ("atlas", Some("homelab")),
        ("ferry", Some("Archive")),
    ]
    .map(|(name, group)| host(name, group, &key));
    let mut window = Window::open_with(hosts.to_vec(), None, cx).await;
    assert_eq!(
        labels(&mut window, Role::Heading),
        ["All hosts", "Archive", "homelab", "Studio", "No group"]
    );
    assert_eq!(
        labels(&mut window, Role::ListBoxOption),
        ["ferry", "birch", "atlas", "mosel", "stray"]
    );
    assert_eq!(window.label("no-hosts"), None);

    let headings = elements(&mut window, Role::Heading);
    let cards = elements(&mut window, Role::ListBoxOption);
    let top = |elements: &[ElementSnapshot], label: &str| {
        let mut elements = elements.iter();
        let element = elements.find(|element| element.label() == Some(label));
        element.unwrap().bounds().top()
    };
    for (heading, card, next) in [
        ("Archive", "ferry", "homelab"),
        ("homelab", "atlas", "Studio"),
        ("Studio", "mosel", "No group"),
    ] {
        let card = top(&cards, card);
        assert!(top(&headings, heading) < card && card < top(&headings, next));
    }
    assert!(top(&headings, "No group") < top(&cards, "stray"));
}

#[gpui_kit::test]
async fn explains_why_no_host_can_be_added(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    window.draw();
    window.update(|window, _| {
        let button = window.find_by_label("New host");
        assert!(button.visible());
        assert_eq!(button.disabled(), Some(true));
        assert_eq!(button.description(), Some("Comes with the vault"));
    });
}

#[gpui_kit::test]
async fn shows_the_details_of_the_selected_host(cx: &mut TestAppContext) {
    let key = key("details");
    let mut harbor = host("harbor", None, &key);
    harbor.key_name = "work laptop".to_owned();
    harbor.target.host = "192.0.2.11".to_owned();
    let hosts = vec![host("atlas", None, &key), harbor];
    let mut window = Window::open_with(hosts, None, cx).await;
    let hint = window.label("no-host-selected");
    assert_eq!(hint, Some("No host selected".to_owned()));
    assert_eq!(window.label("host-details"), None);

    for (name, details) in [
        (
            "atlas",
            "Address: 192.0.2.10\nPort: 2222\nUser: alice\nKey: test",
        ),
        (
            "harbor",
            "Address: 192.0.2.11\nPort: 2222\nUser: alice\nKey: work laptop",
        ),
    ] {
        click_card(&mut window, name);
        assert_eq!(selected_cards(&mut window), [name]);
        assert_eq!(window.label("side-panel-host"), Some(name.to_owned()));
        assert_eq!(window.label("host-details"), Some(details.to_owned()));
        assert_eq!(window.label("no-host-selected"), None);
    }
    assert_eq!(window.shown_tab(), "Vault");
}

#[gpui_kit::test]
async fn connects_to_a_host(cx: &mut TestAppContext) {
    let key = key("connect");
    let (_listeners, hosts): (Vec<_>, Vec<_>) = ["atlas", "harbor", "quarry"]
        .map(|name| silent_host(name, &key))
        .into_iter()
        .unzip();
    let mut window = Window::open_with(hosts, None, cx).await;
    type Connect = fn(&mut Window);
    let connect: [(&str, Connect); 3] = [
        ("atlas", |window| double_click_card(window, "atlas")),
        ("harbor", |window| {
            click_card(window, "harbor");
            window.press("enter");
        }),
        ("quarry", |window| {
            click_card(window, "quarry");
            window.click("connect");
        }),
    ];
    for (name, connect) in connect {
        connect(&mut window);
        assert_eq!(window.shown_tab(), name);
        assert_eq!(window.terminal_focused(), Some(true));
        window.click_tab(0);
        assert_eq!(selected_cards(&mut window), [name]);
    }
    let tabs = ["Vault", "atlas", "harbor", "quarry"];
    assert_eq!(tab_names(&mut window), tabs);

    // Their tabs are there already.
    for (name, connect) in connect {
        connect(&mut window);
        assert_eq!(window.shown_tab(), name);
        window.click_tab(0);
    }
    assert_eq!(tab_names(&mut window), tabs);
}

#[gpui_kit::test]
async fn shows_the_host_of_the_session_beside_its_terminal(cx: &mut TestAppContext) {
    let key = key("session-panel");
    let (_listener, atlas) = silent_host("atlas", &key);
    let harbor = host("harbor", None, &key);
    let mut window = Window::open_with(vec![atlas, harbor], None, cx).await;
    double_click_card(&mut window, "atlas");
    assert_eq!(window.label("connect"), None);
    window.click_tab(0);
    click_card(&mut window, "harbor");
    assert_eq!(window.label("side-panel-host"), Some("harbor".to_owned()));

    window.click_tab(1);
    assert_eq!(window.label("side-panel-host"), Some("atlas".to_owned()));
    window.click_tab(0);
    assert_eq!(window.label("side-panel-host"), Some("harbor".to_owned()));
}

#[gpui_kit::test]
async fn remembers_when_a_host_was_used(cx: &mut TestAppContext) {
    let key = key("last-used");
    let (_listeners, hosts): (Vec<_>, Vec<_>) = ["atlas", "harbor", "quarry"]
        .map(|name| silent_host(name, &key))
        .into_iter()
        .unzip();
    let mut window = Window::open_with(hosts, None, cx).await;
    let before = SystemTime::now();
    double_click_card(&mut window, "atlas");
    window.click_tab(0);
    click_card(&mut window, "harbor");
    window.click("connect");
    let last_used = window.update(|window, cx| {
        let root = window.root::<Root>().unwrap().unwrap();
        let app_window = root.read(cx).view().clone();
        let app_window = app_window.downcast::<AppWindow>().unwrap().read(cx);
        let hosts = app_window.hosts().read(cx).list().iter();
        hosts.map(|host| host.last_used).collect::<Vec<_>>()
    });
    assert!(last_used[0] >= Some(before) && last_used[1] >= last_used[0]);
    assert_eq!(last_used[2], None);
}

#[gpui_kit::test]
async fn chooses_a_host_by_keyboard(cx: &mut TestAppContext) {
    let key = key("keyboard");
    let (_listener, silent) = silent_host("loose", &key);
    let homelab = ["one", "two", "three", "four", "five", "six"];
    let mut hosts = vec![silent];
    hosts.extend(homelab.map(|name| host(name, Some("Homelab"), &key)));
    let mut window = Window::open_with(hosts, None, cx).await;
    // Four beside each other.
    assert_eq!(
        card(&mut window, "one").bounds().top(),
        card(&mut window, "four").bounds().top()
    );
    assert!(card(&mut window, "four").bounds().bottom() < card(&mut window, "five").bounds().top());

    tab_to_cards(&mut window);
    assert_eq!(focused_card(&mut window).unwrap(), "one");
    assert_eq!(selected_cards(&mut window), [""; 0]);
    window.press("space");
    assert_eq!(selected_cards(&mut window), ["one"]);
    for (key, name) in [
        ("left", "one"),
        ("up", "one"),
        ("right", "two"),
        ("down", "six"),
        ("up", "two"),
        ("right", "three"),
        ("right", "four"),
        // The row below has only two.
        ("down", "six"),
        ("left", "five"),
        ("left", "four"),
        ("right", "five"),
        ("down", "loose"),
        ("down", "loose"),
        ("right", "loose"),
        ("up", "five"),
        ("down", "loose"),
    ] {
        window.press(key);
        assert_eq!(selected_cards(&mut window), [name], "after {key}");
        assert_eq!(focused_card(&mut window).unwrap(), name);
    }

    // All cards are a single stop for Tab, which leads back to the selected one.
    window.press("tab");
    assert_eq!(focused_card(&mut window), None);
    window.press("shift-tab");
    assert_eq!(focused_card(&mut window).unwrap(), "loose");

    assert_eq!(window.shown_tab(), "Vault");
    window.press("enter");
    assert_eq!(window.shown_tab(), "loose");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn keeps_the_focused_card_in_view(cx: &mut TestAppContext) {
    let key = key("scrolling");
    let names = (0..40).map(|number| format!("host {number}"));
    let hosts: Vec<_> = names.map(|name| host(&name, None, &key)).collect();
    let mut window = Window::open_with(hosts, None, cx).await;
    window.resize(880., 540.);
    assert!(!card(&mut window, "host 39").visible());
    tab_to_cards(&mut window);
    for _ in 0..40 {
        window.press("down");
    }
    let last = focused_card(&mut window).unwrap();
    let last = card(&mut window, &last);
    assert!(last.visible() && last.bounds().bottom() <= px(540.));
    assert!(!card(&mut window, "host 0").visible());
}

#[gpui_kit::test]
async fn hides_the_side_panel_on_request(cx: &mut TestAppContext) {
    let (_listener, atlas) = silent_host("atlas", &key("toggle"));
    let mut window = Window::open_with(vec![atlas], None, cx).await;
    let shown = |window: &mut Window| window.label("side-panel").is_some();
    double_click_card(&mut window, "atlas");
    window.tab = window.sessions(|sessions, _, _| sessions.active().cloned());
    window.draw();
    let beside_the_panel = window.size();
    assert!(shown(&mut window));
    window.click("toggle-side-panel");
    assert!(!shown(&mut window));
    assert!(window.size().columns > beside_the_panel.columns);

    window.click_tab(0);
    assert!(!shown(&mut window));
    window.click("toggle-side-panel");
    assert!(shown(&mut window));
    window.click_tab(1);
    assert!(shown(&mut window));
    assert_eq!(window.size(), beside_the_panel);
}

#[gpui_kit::test]
async fn leaves_a_terminal_without_input_by_keyboard(cx: &mut TestAppContext) {
    let (listener, atlas) = silent_host("atlas", &key("leave-terminal"));
    let mut window = Window::open_with(vec![atlas], None, cx).await;
    tab_to_cards(&mut window);
    window.press("enter");
    window.tab = window.sessions(|sessions, _, _| sessions.active().cloned());
    for (key, button) in [
        ("tab", "toggle-side-panel"),
        ("shift-tab", "cancel-connecting"),
    ] {
        window.click("terminal");
        assert_eq!(window.terminal_focused(), Some(true));
        move_to_button(&mut window, key, button);
    }

    window.click("terminal");
    drop(listener.accept().unwrap());
    window.wait_until("the session is over", |window| {
        matches!(window.state(), SessionState::Ended(_))
    });
    for (key, button) in [("shift-tab", "reconnect"), ("tab", "connect")] {
        window.click("terminal");
        assert_eq!(window.terminal_focused(), Some(true));
        move_to_button(&mut window, key, button);
    }
    window.press("enter");
    assert_eq!(window.state(), SessionState::Connecting);
}

#[gpui_kit::test]
async fn shows_the_side_panel_only_beside_hosts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let toggle_disabled = |window: &mut Window| {
        window.draw();
        window.update(|window, _| window.find("toggle-side-panel").disabled() == Some(true))
    };
    assert!(!toggle_disabled(&mut window));
    window.click_area("Keys");
    assert_eq!(window.label("side-panel"), None);
    assert!(toggle_disabled(&mut window));
    window.click_area("Hosts");
    assert!(window.label("side-panel").is_some());
}

#[gpui_kit::test]
async fn cuts_off_long_names_and_shows_them_in_a_tooltip(cx: &mut TestAppContext) {
    let key = key("long");
    let long = |text: &str| text.repeat(40);
    let mut endless = host(&long("name-"), None, &key);
    endless.target.host = long("address.");
    endless.target.user = long("user ");
    let hosts = vec![endless.clone(), host("atlas", None, &key)];
    let mut window = Window::open_with(hosts, None, cx).await;

    let endless_card = card(&mut window, &endless.name);
    let short_card = card(&mut window, "atlas");
    assert_eq!(endless_card.bounds().size, short_card.bounds().size);
    assert_eq!(endless_card.bounds().top(), short_card.bounds().top());

    click_card(&mut window, "atlas");
    let layout = |window: &mut Window| {
        window.draw();
        let ids = ["side-panel", "side-panel-host", "host-details", "connect"];
        window.update(|window, _| ids.map(|id| window.find(id).bounds()))
    };
    let with_short_values = layout(&mut window);
    click_card(&mut window, &endless.name);
    assert_eq!(layout(&mut window), with_short_values);

    let address = format!("{}@{}", endless.target.user, endless.target.host);
    let card_id = ElementId::from(endless.id);
    let texts: [(ElementId, ElementId, &str); 5] = [
        (card_id.clone(), "name".into(), &endless.name),
        (card_id, "address".into(), &address),
        ("side-panel-host".into(), "title".into(), &endless.name),
        (
            "host-details".into(),
            ("value", 0_usize).into(),
            &endless.target.host,
        ),
        (
            "host-details".into(),
            ("value", 2_usize).into(),
            &endless.target.user,
        ),
    ];
    for (around, id, text) in texts {
        window.update(|window, cx| window.within(around).hover(id, cx));
        window.wait_until("the tooltip shows the full text", |window| {
            window.label("full-text").as_deref() == Some(text)
        });
    }
}
