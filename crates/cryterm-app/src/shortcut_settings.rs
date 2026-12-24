use cryterm_terminal::is_input;
use cryterm_ui::tokens;
use cryterm_vault::Shortcuts;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, IntoElement, Keystroke, Modifiers,
    OperatingSystem, Render, Role, SharedString, Subscription, TestSupportExt, Window,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        kbd::Kbd,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Sessions, VaultEvent, VaultState,
    question::{Question, answer, ask},
    shortcuts::{ActiveShortcuts, Entry, entries, own_of, own_of_mut},
    vault_form::named_problem,
};

/// Changes the keys of every command on this system. Whatever is chosen applies at once.
pub(crate) struct ShortcutSettings {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    /// The entry that the user is changing.
    change: Option<Change>,
    capture: Option<Capture>,
    /// The entry that the user has worked on last. Its row has the keyboard then, because
    /// the buttons in it come and go.
    focused: Option<&'static str>,
    row_focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

/// Keeps keys from the commands and from the terminal.
struct Capture {
    /// What has ended the recording. As long as the user holds it, it is kept from
    /// them as well.
    held: Option<Keystroke>,
    _keys: Subscription,
    _blur: Subscription,
}

enum Change {
    /// The next combination is for this entry.
    Recording {
        id: &'static str,
        /// Why the last one cannot be used.
        refusal: Option<&'static str>,
    },
    /// The combination belongs to another entry, and the user has to decide.
    Taken {
        id: &'static str,
        keys: Keystroke,
        holder: &'static str,
    },
}

impl Change {
    fn id(&self) -> &'static str {
        match self {
            Self::Recording { id, .. } | Self::Taken { id, .. } => id,
        }
    }
}

impl ShortcutSettings {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        let vault = context.vault;
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.observe_global::<ActiveShortcuts>(|settings, cx| {
                    let active = cx.global::<ActiveShortcuts>();
                    if let Some(Change::Taken { keys, holder, .. }) = &settings.change
                        && active.holder(keys) != Some(*holder)
                    {
                        // Another device has changed what the question is about.
                        settings.end_change(cx);
                    }
                }),
                cx.subscribe(&vault, |settings, _, event, cx| {
                    if *event == VaultEvent::Locked {
                        settings.stop_recording(cx);
                        settings.end_change(cx);
                    }
                }),
            ],
            vault,
            sessions: context.sessions,
            change: None,
            capture: None,
            focused: None,
            row_focus: cx.focus_handle(),
        }
    }

    fn end_change(&mut self, cx: &mut Context<Self>) {
        self.change = None;
        cx.notify();
    }

    fn record(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let settings = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            // Fails when the window is gone.
            let is_captured =
                settings.update(cx, |settings, cx| settings.capture(&event.keystroke, cx));
            if is_captured.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        self.change = Some(Change::Recording { id, refusal: None });
        self.capture = Some(Capture {
            held: None,
            _keys: keys,
            // Another area is shown, for example.
            _blur: cx.on_blur(&self.row_focus, window, |settings, _, cx| {
                settings.stop_recording(cx);
            }),
        });
        self.focus_row(id, window, cx);
        cx.notify();
    }

    fn focus_row(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = Some(id);
        self.row_focus.focus(window, cx);
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.capture = None;
        if let Some(Change::Recording { .. }) = self.change {
            self.end_change(cx);
        }
    }

    /// Whether these keys are for the settings alone.
    fn capture(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(capture) = &mut self.capture else {
            return false;
        };
        if let Some(Change::Recording { id, .. }) = self.change {
            capture.held = Some(keystroke.clone());
            self.take(id, keystroke, cx);
            return true;
        }
        let is_held = capture.held.as_ref() == Some(keystroke);
        if !is_held {
            self.capture = None;
        }
        is_held
    }

    /// Whatever the user presses next is meant for the app again, unless a recording
    /// goes on.
    fn release_keys(&mut self) {
        if !matches!(self.change, Some(Change::Recording { .. })) {
            self.capture = None;
        }
    }

    /// Gives the entry the keys that were pressed, if it can have them.
    fn take(&mut self, id: &'static str, keystroke: &Keystroke, cx: &mut Context<Self>) {
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            return self.end_change(cx);
        }
        let problem = why_not(keystroke, cx.platform_info().os);
        if let (Some(Change::Recording { refusal, .. }), Some(_)) = (&mut self.change, problem) {
            *refusal = problem;
            return cx.notify();
        }
        let keys = Keystroke {
            key_char: None,
            ..keystroke.clone()
        };
        let holder = cx.global::<ActiveShortcuts>().holder(&keys);
        match holder.filter(|holder| *holder != id) {
            Some(holder) => self.change = Some(Change::Taken { id, keys, holder }),
            None => self.save(vec![(id, Some(keys))], cx),
        }
        cx.notify();
    }

    /// Writes the new keys of these entries, or that they have none.
    fn save(&mut self, chosen: Vec<(&'static str, Option<Keystroke>)>, cx: &mut Context<Self>) {
        let os = cx.platform_info().os;
        self.change_own(cx, move |own| {
            let own = own_of_mut(own, os);
            for (id, keys) in chosen {
                own.insert(id.to_owned(), keys.map(|keys| keys.unparse(os)));
            }
        });
    }

    fn change_own(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Shortcuts) + Send + 'static,
    ) {
        self.end_change(cx);
        // The window tells if it cannot be written, and the old keys stay.
        self.vault
            .update(cx, |vault, cx| {
                vault.change(|contents| change(&mut contents.shortcuts), cx)
            })
            .detach();
    }

    fn row(&self, entry: Entry, own: &Shortcuts, cx: &Context<Self>) -> impl IntoElement + use<> {
        let Entry { id, title, usual } = entry;
        let os = cx.platform_info().os;
        let own = own_of(own, os).get(id);
        let wanted = match own {
            Some(own) => own.as_deref(),
            None => usual,
        };
        let change = self.change.as_ref().filter(|change| change.id() == id);
        let button = |action: &'static str, name: &'static str| {
            Button::new(action)
                .small()
                .label(name)
                .accessibility_label(format!("{name}: {title}"))
        };
        let buttons = match change {
            Some(Change::Recording { .. }) => Vec::new(),
            Some(Change::Taken { keys, holder, .. }) => {
                let chosen = vec![(*holder, None), (id, Some(keys.clone()))];
                vec![
                    button("use-here", "Use it here instead")
                        .primary()
                        .on_click(cx.listener(move |settings, _, window, cx| {
                            settings.focus_row(id, window, cx);
                            settings.save(chosen.clone(), cx);
                        })),
                    button("leave", "Cancel").on_click(cx.listener(
                        move |settings, _, window, cx| {
                            settings.focus_row(id, window, cx);
                            settings.end_change(cx);
                        },
                    )),
                ]
            }
            None => {
                let change = button("change", "Change").on_click(cx.listener(
                    move |settings, _, window, cx| {
                        settings.record(id, window, cx);
                    },
                ));
                let remove = wanted.is_some().then(|| {
                    button("remove", "Remove").on_click(cx.listener(
                        move |settings, _, window, cx| {
                            settings.focus_row(id, window, cx);
                            settings.save(vec![(id, None)], cx);
                        },
                    ))
                });
                let reset = own.is_some().then(|| {
                    button("reset", "Reset").on_click(cx.listener(
                        move |settings, _, window, cx| {
                            settings.focus_row(id, window, cx);
                            settings.change_own(cx, move |own| {
                                own_of_mut(own, os).remove(id);
                            });
                        },
                    ))
                });
                [Some(change), remove, reset]
                    .into_iter()
                    .flatten()
                    .collect()
            }
        };
        let notes = match change {
            Some(Change::Recording { refusal, .. }) => {
                refusal.map(|text| named_problem("refusal", text).into_any_element())
            }
            Some(Change::Taken { keys, holder, .. }) => {
                Some(note(taken_by(keys, holder, os)).into_any_element())
            }
            None => self
                .note(id, wanted, usual, cx)
                .map(|text| note(text).into_any_element()),
        };
        let is_recording = matches!(change, Some(Change::Recording { .. }));
        div()
            .id(id)
            .test_support()
            .role(Role::Group)
            .aria_label(title)
            .when(self.focused == Some(id), |row| {
                // macOS does not tell when a key is let go together with Cmd.
                row.track_focus(&self.row_focus)
                    .on_key_up(cx.listener(|settings, _, _, _| settings.release_keys()))
                    .on_modifiers_changed(cx.listener(|settings, _, _, _| settings.release_keys()))
            })
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(tokens::SPACE_S)
                    .child(title)
                    .child(if is_recording {
                        self.recorder(cx).into_any_element()
                    } else {
                        shown_keys(id, wanted, cx)
                    }),
            )
            .children(notes)
            .when(!buttons.is_empty(), |row| {
                row.child(div().flex().gap(tokens::SPACE_S).children(buttons))
            })
    }

    /// Stands where the keys are shown otherwise.
    fn recorder(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const PROMPT: &str = "Press the new keys, or Escape";
        div()
            .id("recorder")
            .test_support()
            .role(Role::Status)
            .aria_label(PROMPT)
            .on_mouse_down_out(cx.listener(|settings, _, _, cx| settings.stop_recording(cx)))
            .child(PROMPT)
    }

    /// What the user should know about the keys of an entry.
    fn note(
        &self,
        id: &str,
        wanted: Option<&str>,
        usual: Option<&str>,
        cx: &App,
    ) -> Option<SharedString> {
        let os = cx.platform_info().os;
        let Ok(keys) = Keystroke::parse_with_os(wanted?, os) else {
            return Some("CryTerm cannot read this shortcut.".into());
        };
        let active = cx.global::<ActiveShortcuts>();
        match active.holder(&keys) {
            Some(holder) if holder != id => Some(taken_by(&keys, holder, os)),
            _ if wanted != usual && is_input(&keys, os) => {
                Some("Programs in the terminal no longer get these keys.".into())
            }
            _ => None,
        }
    }
}

fn taken_by(keys: &Keystroke, holder: &str, os: OperatingSystem) -> SharedString {
    let holder = entries(os).find(|entry| entry.id == holder);
    let holder = holder.map_or("", |entry| entry.title);
    format!("{} belongs to “{holder}”.", Kbd::format(keys)).into()
}

/// The keys that the entry has now. If the wanted ones cannot be read, those as they
/// are written.
fn shown_keys(id: &str, wanted: Option<&str>, cx: &App) -> AnyElement {
    let os = cx.platform_info().os;
    let unreadable = wanted.filter(|text| Keystroke::parse_with_os(text, os).is_err());
    let active = cx.global::<ActiveShortcuts>().keys(id);
    let (text, element) = match (active, unreadable) {
        (Some(keys), _) => (
            Kbd::format(keys),
            Kbd::new(keys.clone())
                .text_size(tokens::FONT_SIZE_S)
                .into_any_element(),
        ),
        (None, Some(text)) => (text.to_owned(), text.to_owned().into_any_element()),
        (None, None) => ("None".to_owned(), "None".into_any_element()),
    };
    div()
        .id("keys")
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_color(tokens::TEXT_MUTED)
        .child(element)
        .into_any_element()
}

fn note(text: SharedString) -> impl IntoElement {
    div()
        .id("note")
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .text_size(tokens::FONT_SIZE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

/// Why these keys cannot be a shortcut: they type something.
fn why_not(keys: &Keystroke, os: OperatingSystem) -> Option<&'static str> {
    let Modifiers {
        control,
        alt,
        platform,
        ..
    } = keys.modifiers;
    let number = keys.key.strip_prefix('f');
    let is_function_key = number.is_some_and(|number| number.parse::<u8>().is_ok());
    let is_character = keys.key.chars().count() == 1;
    match os {
        _ if is_function_key => None,
        OperatingSystem::Mac => (!control && !platform)
            .then_some("Use a function key, or other keys together with Cmd or Ctrl."),
        _ if control && alt && is_character => {
            Some("On some keyboards, Ctrl and Alt together type a character.")
        }
        _ => (!control && !alt)
            .then_some("Use a function key, or other keys together with Ctrl or Alt."),
    }
}

fn ask_to_reset(
    settings: &ShortcutSettings,
    window: &mut Window,
    cx: &mut Context<ShortcutSettings>,
) {
    let os = cx.platform_info().os;
    let question = Question {
        title: "Reset all shortcuts?".into(),
        description: match os {
            OperatingSystem::Mac => "All commands get their usual keys back on macOS.",
            _ => "All commands get their usual keys back on Windows and Linux.",
        }
        .into(),
        is_production: false,
        details: None,
        yes: || answer("Reset all"),
    };
    let weak = cx.weak_entity();
    let on_yes = move |_: &mut Window, cx: &mut App| {
        // Fails when the window is gone.
        let _ = weak.update(cx, |settings, cx| {
            settings.change_own(cx, move |own| own_of_mut(own, os).clear());
        });
    };
    ask(question, on_yes, settings.sessions.clone(), window, cx);
}

impl Render for ShortcutSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let os = cx.platform_info().os;
        let contents = self.vault.read(cx).contents();
        let own = contents.map(|contents| contents.shortcuts.clone());
        let own = own.unwrap_or_default();
        let has_own = !own_of(&own, os).is_empty();
        let rows: Vec<_> = entries(os).map(|entry| self.row(entry, &own, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(rows)
            .when(has_own, |settings| {
                settings.child(
                    div().flex().child(
                        Button::new("reset-all-shortcuts")
                            .label("Reset all…")
                            .on_click(cx.listener(|settings, _, window, cx| {
                                ask_to_reset(settings, window, cx);
                            })),
                    ),
                )
            })
    }
}
