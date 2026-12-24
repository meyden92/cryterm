//! Drives the Area "Files".

use std::{fs, path::Path};

use cryterm_files_testing::{FileHost, USER};
use cryterm_vault::{HostLogin, Login};
use gpui_kit::{
    Bounds, ElementId, ExternalPaths, FileDropEvent, InputEvent, Pixels, Point, Role,
    TestAppContext, point, px,
    test::{ElementSnapshot, TestWindowExt},
};

use super::{
    session::Window,
    vault_host::{VaultHost, VaultKey},
};

/// The halves of the Area.
pub const LEFT: &str = "left-pane";
pub const RIGHT: &str = "right-pane";

/// Shows a folder of this device in each half.
pub async fn show_folders<'a>(left: &Path, right: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Files");
    window.show_folder(LEFT, left);
    window.show_place(RIGHT, "This computer");
    window.show_folder(RIGHT, right);
    window
}

/// Shows a folder of this device on the left and a Host on the right.
pub async fn show_with_host<'a>(
    folder: &Path,
    host: &FileHost,
    password: &str,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let mut window = Window::open_with(vec![target(host, "atlas")], cx).await;
    window.click_area("Files");
    window.show_folder(LEFT, folder);
    window.show_atlas(password);
    window
}

/// What is in the folder of this device, also when it is hidden.
pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

impl Window<'_> {
    /// Shows the files of a Host with this name on the right for the first time.
    #[track_caller]
    pub fn show_atlas(&mut self, password: &str) {
        self.show_place(RIGHT, "atlas");
        self.log_in_for_files(password);
        self.wait_until("the files of the host are shown", |window| {
            !window.file_names(RIGHT).is_empty() || window.is_there_in(RIGHT, "empty-folder")
        });
    }

    /// The rows in view, without the head.
    pub fn file_rows(&mut self, half: &'static str) -> Vec<ElementSnapshot> {
        let mut rows = self.elements(Role::Row);
        rows.retain(|row| row.path().contains(&half.into()) && row.label().is_some());
        rows
    }

    pub fn file_names(&mut self, half: &'static str) -> Vec<String> {
        self.file_rows(half).iter().map(name).collect()
    }

    pub fn selected_files(&mut self, half: &'static str) -> Vec<String> {
        let mut rows = self.file_rows(half);
        rows.retain(|row| row.selected() == Some(true));
        rows.iter().map(name).collect()
    }

    #[track_caller]
    pub fn wait_for_files(&mut self, half: &'static str, expected: &[&str]) {
        self.wait_until(&format!("{half} shows {expected:?}"), |window| {
            window.file_names(half) == expected
        });
    }

    #[track_caller]
    fn file_row(&mut self, half: &'static str, file: &str) -> ElementSnapshot {
        let rows = self.file_rows(half);
        let row = rows.iter().find(|row| name(row) == file);
        row.unwrap_or_else(|| panic!("no {file} in {rows:?}"))
            .clone()
    }

    pub fn click_file(&mut self, half: &'static str, file: &str) {
        let id = self.file_row(half, file).path().last().unwrap().clone();
        self.update(|window, cx| window.within(half).click(id, cx));
        self.advance_clock(Default::default());
    }

    /// Opens the menu of this file and chooses something there.
    pub fn choose_for_file(&mut self, half: &'static str, file: &str, title: &str) {
        let id = self.file_row(half, file).path().last().unwrap().clone();
        self.update(|window, cx| window.within(half).right_click(id, cx));
        self.advance_clock(Default::default());
        self.choose_in_menu(title);
    }

    /// The same in the menu of the half.
    pub fn choose_for_half(&mut self, half: &'static str, title: &str) {
        self.click_button_in(half, "More");
        self.choose_in_menu(title);
    }

    /// Shows a folder of this device without anything hidden.
    #[track_caller]
    pub fn show_folder(&mut self, half: &'static str, folder: &Path) {
        self.type_path(half, folder);
        let expected = names(folder);
        self.wait_until("the folder is shown", |window| {
            let mut shown = window.file_names(half);
            shown.sort();
            !window.is_there("path-field") && shown == expected
        });
    }

    /// With a double click.
    pub fn open_file(&mut self, half: &'static str, file: &str) {
        self.open_file_and_go_on(half, file);
        self.advance_clock(Default::default());
    }

    /// See [`Window::click_and_go_on`].
    pub fn open_file_and_go_on(&mut self, half: &'static str, file: &str) {
        let id = self.file_row(half, file).path().last().unwrap().clone();
        self.update(|window, cx| window.within(half).double_click(id, cx));
    }

    pub fn click_button_in(&mut self, half: &'static str, label: &str) {
        self.click_button_in_and_go_on(half, label);
        self.advance_clock(Default::default());
    }

    /// See [`Window::click_and_go_on`].
    #[track_caller]
    pub fn click_button_in_and_go_on(&mut self, half: &'static str, label: &str) {
        let buttons = self.elements(Role::Button);
        let button = buttons
            .iter()
            .find(|it| it.path().contains(&half.into()) && it.label() == Some(label));
        let button = button.unwrap_or_else(|| panic!("no {label} in {buttons:?}"));
        let id = button.path().last().unwrap().clone();
        self.update(|window, cx| window.within(half).click(id, cx));
    }

    pub fn type_path(&mut self, half: &'static str, path: &Path) {
        if !self.is_there("path-field") {
            self.click_button_in(half, "Type a path");
        }
        self.press("secondary-a");
        self.input(path.to_str().unwrap());
        self.press("enter");
    }

    /// Opens the menu with this computer and the Hosts.
    pub fn open_places(&mut self, half: &'static str) {
        self.draw();
        self.update(|window, cx| window.within(half).click("choose-place", cx));
        self.advance_clock(Default::default());
    }

    /// Chooses whose files the half shows.
    pub fn show_place(&mut self, half: &'static str, name: &str) {
        self.open_places(half);
        self.input(name);
        self.advance_clock(Default::default());
        self.press("enter");
    }

    pub fn is_there_in(&mut self, half: &'static str, id: &'static str) -> bool {
        self.draw();
        self.update(|window, _| window.within(half).try_find(id).is_some())
    }

    /// What an empty state says below its title.
    pub fn hint(&mut self, id: &'static str) -> Option<String> {
        self.draw();
        self.update(|window, _| {
            let element = window.try_find(id)?;
            Some(element.description()?.to_owned())
        })
    }
}

fn name(row: &ElementSnapshot) -> String {
    let label = row.label().unwrap();
    label.split(", ").next().unwrap().to_owned()
}

/// A Host of the Vault that leads to this server. It has neither a key nor a password.
pub fn target(host: &FileHost, name: &str) -> VaultHost {
    let key = VaultKey::generate(&format!("files-{}-{name}", host.port()));
    let mut target = VaultHost::new("127.0.0.1", host.port(), "", key).named(name);
    target.login = HostLogin::Own(Login {
        user: USER.to_owned(),
        key: None,
        password: None,
    });
    target
}

/// Dragging, and what happens to the files then.
impl Window<'_> {
    /// Drags the file, and with it what is selected together with it, to this place.
    pub fn drag_file(&mut self, half: &'static str, file: &str, to: Point<Pixels>) {
        let from = self.file_row(half, file).bounds();
        // The name is at the left end.
        let from = point(from.left() + px(60.), from.center().y);
        self.drag(from, to);
    }

    /// Where the files are, below the last one.
    pub fn free_place(&mut self, half: &'static str) -> Point<Pixels> {
        let bounds = self.bounds_in(half, "files-of-folder");
        point(bounds.center().x, bounds.bottom() - px(10.))
    }

    pub fn row_place(&mut self, half: &'static str, file: &str) -> Point<Pixels> {
        self.file_row(half, file).bounds().center()
    }

    /// Where the path bar names this folder.
    pub fn part_place(&mut self, half: &'static str, name: &str) -> Point<Pixels> {
        let buttons = self.elements(Role::Button);
        let is_part = |it: &&ElementSnapshot| {
            it.path().contains(&half.into())
                && it.path().contains(&"path-bar".into())
                && it.label() == Some(name)
        };
        let part = buttons.iter().find(is_part);
        part.unwrap_or_else(|| panic!("no {name} in {buttons:?}"))
            .bounds()
            .center()
    }

    fn bounds_in(&mut self, half: &'static str, id: &'static str) -> Bounds<Pixels> {
        self.draw();
        self.update(|window, _| window.within(half).find(id).bounds())
    }

    /// Drops files from another program.
    pub fn drop_from_outside(&mut self, paths: &[&Path], position: Point<Pixels>) {
        let paths = paths.iter().map(|path| path.to_path_buf());
        let paths = ExternalPaths(paths.collect());
        for event in [
            FileDropEvent::Entered { position, paths },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
        ] {
            self.draw();
            self.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
        }
        self.advance_clock(Default::default());
    }

    /// What the list says about each transfer: its name, its places and how far it is.
    pub fn transfers(&mut self) -> Vec<String> {
        let rows = self.numbered(Role::ListItem, "transfer").into_iter();
        rows.map(|row| row.label().unwrap().to_owned()).collect()
    }

    /// Everything with this name and some number.
    fn numbered(&mut self, role: Role, name: &str) -> Vec<ElementSnapshot> {
        let mut elements = self.elements(role);
        elements.retain(|element| {
            let id = element.path().last().unwrap();
            matches!(id, ElementId::NamedInteger(it, _) if it == name)
        });
        elements
    }

    /// Waits until the transfers end like this in the list.
    #[track_caller]
    pub fn wait_for_transfers(&mut self, expected: &[&str]) {
        self.wait_until(&format!("the transfers are {expected:?}"), |window| {
            let transfers = window.transfers();
            let mut pairs = transfers.iter().zip(expected);
            transfers.len() == expected.len() && pairs.all(|(it, end)| it.ends_with(end))
        });
    }

    #[track_caller]
    pub fn click_in_transfer(&mut self, index: usize, label: &str) {
        let row = self.numbered(Role::ListItem, "transfer").swap_remove(index);
        self.click_within(&row, label);
    }

    #[track_caller]
    fn click_within(&mut self, outer: &ElementSnapshot, label: &str) {
        let outer = outer.path().last().unwrap().clone();
        let buttons = self.elements(Role::Button);
        let button = buttons
            .iter()
            .find(|it| it.path().contains(&outer) && it.label() == Some(label));
        let button = button.unwrap_or_else(|| panic!("no {label} in {buttons:?}"));
        let id = button.path().last().unwrap().clone();
        self.update(|window, cx| window.within(outer).click(id, cx));
        self.advance_clock(Default::default());
    }

    /// What the title bar says about the transfers.
    pub fn transfers_in_title(&mut self) -> Option<String> {
        self.label("show-transfers")
    }
}

impl Window<'_> {
    /// Trusts a new Host and logs in with this password.
    #[track_caller]
    pub fn log_in_for_files(&mut self, password: &str) {
        self.wait_until("a dialog is open", |window| window.is_there("host-key"));
        self.click("accept-host-key");
        self.wait_until("the password is asked for", |window| {
            window.form_dialog().is_some()
        });
        self.input(password);
        self.press("enter");
    }
}

impl Window<'_> {
    /// Logs in to a Host that is trusted already.
    #[track_caller]
    pub fn log_in_again(&mut self, password: &str) {
        self.wait_until("the password is asked for", |window| {
            window.form_dialog().is_some()
        });
        self.input(password);
        self.press("enter");
    }
}

/// Files of Hosts that other programs edit.
impl Window<'_> {
    /// What the list says about each: its name, its Host and how far it is.
    pub fn open_files(&mut self) -> Vec<String> {
        let rows = self.numbered(Role::ListItem, "working-copy").into_iter();
        rows.map(|row| row.label().unwrap().to_owned()).collect()
    }

    #[track_caller]
    pub fn click_in_open_file(&mut self, index: usize, label: &str) {
        let row = self
            .numbered(Role::ListItem, "working-copy")
            .swap_remove(index);
        self.click_within(&row, label);
    }

    /// What the bars above the content of the window say about changed files.
    pub fn changed_files(&mut self) -> Vec<String> {
        let bars = self.numbered(Role::Alert, "changed-file").into_iter();
        bars.map(|bar| bar.label().unwrap().to_owned()).collect()
    }

    #[track_caller]
    pub fn click_in_changed_file(&mut self, index: usize, label: &str) {
        let bar = self
            .numbered(Role::Alert, "changed-file")
            .swap_remove(index);
        self.click_within(&bar, label);
    }

    #[track_caller]
    pub fn wait_for_changed_files(&mut self, expected: &[&str]) {
        self.wait_until(&format!("the bars say {expected:?}"), |window| {
            window.changed_files() == expected
        });
    }
}
