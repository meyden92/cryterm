//! Which keys run which command: the usual ones, unless the user has chosen others.

use std::collections::{BTreeMap, HashMap};

use cryterm_terminal::{Copy, Paste, bind_shortcuts, usual_shortcuts};
use cryterm_vault::Shortcuts;
use gpui_kit::{Action, App, Entity, Global, KeyBinding, Keystroke, OperatingSystem};

use crate::{COMMANDS, Run, VaultState, command::menus};

/// Something that the user can give a shortcut.
pub(crate) struct Entry {
    /// See [`CommandEntry::id`](crate::command::CommandEntry::id).
    pub id: &'static str,
    pub title: &'static str,
    /// The usual keys on this system.
    pub usual: Option<&'static str>,
}

const COPY: &str = "terminal-copy";
const PASTE: &str = "terminal-paste";

/// Everything that can have a shortcut, in the order in which the settings show it.
pub(crate) fn entries(os: OperatingSystem) -> impl Iterator<Item = Entry> {
    let commands = COMMANDS.iter().map(move |command| Entry {
        id: command.id,
        title: command.title,
        usual: command.shortcut.as_ref().map(|it| it.keys(os)),
    });
    let [copy, paste] = usual_shortcuts(os);
    commands.chain([
        Entry {
            id: COPY,
            title: "Copy in the terminal",
            usual: Some(copy),
        },
        Entry {
            id: PASTE,
            title: "Paste in the terminal",
            usual: Some(paste),
        },
    ])
}

/// What the user has chosen on this system.
pub(crate) fn own_of(
    shortcuts: &Shortcuts,
    os: OperatingSystem,
) -> &BTreeMap<String, Option<String>> {
    match os {
        OperatingSystem::Mac => &shortcuts.mac,
        _ => &shortcuts.other,
    }
}

pub(crate) fn own_of_mut(
    shortcuts: &mut Shortcuts,
    os: OperatingSystem,
) -> &mut BTreeMap<String, Option<String>> {
    match os {
        OperatingSystem::Mac => &mut shortcuts.mac,
        _ => &mut shortcuts.other,
    }
}

/// The shortcuts that apply now. A global.
pub(crate) struct ActiveShortcuts {
    /// What they were made from.
    own: Shortcuts,
    keys: HashMap<&'static str, Keystroke>,
}

impl Global for ActiveShortcuts {}

impl ActiveShortcuts {
    /// Of two entries with the same keys, the one that the user has given them wins, and
    /// after that the first one. The other has none.
    fn new(own: Shortcuts, os: OperatingSystem) -> Self {
        let mut keys: HashMap<_, Keystroke> = HashMap::new();
        let chosen = own_of(&own, os);
        for is_chosen in [true, false] {
            for entry in entries(os) {
                let wanted = match (chosen.get(entry.id), is_chosen) {
                    (Some(chosen), true) => chosen.as_deref(),
                    (None, false) => entry.usual,
                    _ => None,
                };
                let wanted = wanted.and_then(|text| Keystroke::parse_with_os(text, os).ok());
                if let Some(wanted) = wanted
                    && !keys.values().any(|taken| *taken == wanted)
                {
                    keys.insert(entry.id, wanted);
                }
            }
        }
        Self { own, keys }
    }

    /// The keys for the entry with this ID.
    pub fn keys(&self, id: &str) -> Option<&Keystroke> {
        self.keys.get(id)
    }

    /// The ID of the entry that has these keys.
    pub fn holder(&self, keys: &Keystroke) -> Option<&'static str> {
        let mut active = self.keys.iter();
        active.find(|(_, taken)| *taken == keys).map(|(id, _)| *id)
    }
}

/// Binds what the user has chosen, unless that is what applies already. While the Vault
/// is locked, nobody knows the choice.
pub(crate) fn follow(vault: &Entity<VaultState>, cx: &mut App) {
    let contents = vault.read(cx).contents();
    let own = contents.map(|contents| &contents.shortcuts);
    let own = own.cloned().unwrap_or_default();
    if cx.global::<ActiveShortcuts>().own != own {
        apply(own, cx);
    }
}

/// Binds these shortcuts, and the usual ones for the rest.
pub(crate) fn apply(own: Shortcuts, cx: &mut App) {
    let os = cx.platform_info().os;
    let active = ActiveShortcuts::new(own, os);

    let is_shortcut = |action: &dyn Action| {
        let action = action.as_any();
        action.is::<Run>() || action.is::<Copy>() || action.is::<Paste>()
    };
    let keymap = cx.key_bindings();
    let others = keymap.borrow().bindings().cloned().collect::<Vec<_>>();
    let others = others.into_iter().filter(|it| !is_shortcut(it.action()));
    // A keymap can only be emptied as a whole.
    cx.clear_key_bindings();
    cx.bind_keys(others);
    let [copy, paste] = [COPY, PASTE].map(|id| active.keys(id).cloned());
    bind_shortcuts(copy, paste, cx);
    let commands = COMMANDS.iter().filter_map(|command| {
        let keys = active.keys(command.id)?.unparse(os);
        let run = Box::new(Run(command.command.clone()));
        let binding = KeyBinding::load(&keys, run, None, false, None, cx);
        Some(binding.expect("a keystroke can be read again"))
    });
    let commands: Vec<_> = commands.collect();
    cx.bind_keys(commands);
    // Shows the keys that are bound by now. Only macOS has this menu.
    cx.set_menus(menus());
    cx.set_global(active);
}
