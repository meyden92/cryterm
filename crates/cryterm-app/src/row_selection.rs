use std::{collections::HashMap, hash::Hash};

use gpui_kit::{App, FocusHandle, KeyDownEvent, Window};

/// Which row of a list is selected, and what gives each of them the keyboard.
pub(crate) struct RowSelection<Id> {
    pub selected: Option<Id>,
    focus: HashMap<Id, FocusHandle>,
}

impl<Id> Default for RowSelection<Id> {
    fn default() -> Self {
        Self {
            selected: None,
            focus: HashMap::new(),
        }
    }
}

impl<Id: Clone + Eq + Hash> RowSelection<Id> {
    /// The keyboard stays with the row when the list changes.
    pub fn focus_handle(&mut self, id: Id, is_tab_stop: bool, cx: &App) -> FocusHandle {
        let focus = self.focus.entry(id).or_insert_with(|| cx.focus_handle());
        focus.clone().tab_stop(is_tab_stop)
    }

    /// Moves the selection and the keyboard to the row above or below, if the key
    /// says so. `rows` are all rows in their order. Returns whether it was for the
    /// list.
    pub fn follow_key(
        &mut self,
        event: &KeyDownEvent,
        rows: &[Id],
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if event.keystroke.modifiers.modified() {
            return false;
        }
        // A row that has just been added may not be drawn yet.
        let is_focused = |id| {
            let focus = self.focus.get(id);
            focus.is_some_and(|focus| focus.is_focused(window))
        };
        let Some(row) = rows.iter().position(is_focused) else {
            return false;
        };
        let row = match event.keystroke.key.as_str() {
            "up" => row.saturating_sub(1),
            "down" => (row + 1).min(rows.len() - 1),
            _ => return false,
        };
        self.selected = Some(rows[row].clone());
        self.focus_handle(rows[row].clone(), true, cx)
            .focus(window, cx);
        true
    }
}
