//! Drives the Area "Files".

use std::path::Path;

use gpui_kit::{
    Role,
    test::{ElementSnapshot, TestWindowExt},
};

use super::session::Window;

/// The halves of the Area.
pub const LEFT: &str = "left-pane";
pub const RIGHT: &str = "right-pane";

impl Window<'_> {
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

    /// Chooses whose files the half shows.
    pub fn show_place(&mut self, half: &'static str, name: &str) {
        self.draw();
        self.update(|window, cx| window.within(half).click("choose-place", cx));
        self.advance_clock(Default::default());
        self.input(name);
        self.advance_clock(Default::default());
        self.press("enter");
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
