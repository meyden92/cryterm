//! Translates keys into the bytes a program expects.
//!
//! The table of escape sequences is adapted from Zed:
//! <https://github.com/zed-industries/zed/blob/f8d55a03a6e2e625a8e26b69aee45035e07a6e0f/crates/terminal/src/mappings/keys.rs>
//! Copyright Zed Industries, Inc., licensed under GPL-3.0-or-later.

use std::rc::Rc;

use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, KeyDownEvent, Keystroke,
    Modifiers, NoAction, OperatingSystem, actions,
};

use crate::Backspace;

actions!(
    terminal,
    [
        /// Copies the selected text.
        Copy,
        /// Sends the text of the clipboard as input.
        Paste,
    ]
);

/// The key context of the terminal view.
pub(crate) const KEY_CONTEXT: &str = "Terminal";

/// The key context of the terminal view while the user can type.
pub(crate) const INPUT_KEY_CONTEXT: &str = "Terminal TerminalInput";

struct KeysBound;

impl Global for KeysBound {}

/// The keys for [`Copy`] and [`Paste`], unless the app chooses others with
/// [`bind_shortcuts`].
pub fn usual_shortcuts(os: OperatingSystem) -> [&'static str; 2] {
    match os {
        OperatingSystem::Mac => ["cmd-c", "cmd-v"],
        _ => ["ctrl-shift-c", "ctrl-shift-v"],
    }
}

/// Makes the terminal usable in an app that has not called [`bind_shortcuts`].
pub(crate) fn bind_keys(cx: &mut App) {
    if !cx.has_global::<KeysBound>() {
        let usual = usual_shortcuts(cx.platform_info().os);
        let [copy, paste] = usual.map(|keys| Keystroke::parse(keys).ok());
        bind_shortcuts(copy, paste, cx);
    }
}

/// Binds [`Copy`] and [`Paste`] to these keys, or to none. Whoever calls it again
/// first takes their former bindings out of the keymap.
///
/// The first call also keeps keys for the terminal that GPUI Kit's window root
/// binds: Tab moves the focus there, and Ctrl+C copies on Windows and Linux.
/// Without input, Tab is the way out of the terminal by keyboard.
pub fn bind_shortcuts(copy: Option<Keystroke>, paste: Option<Keystroke>, cx: &mut App) {
    if !cx.has_global::<KeysBound>() {
        cx.set_global(KeysBound);
        cx.bind_keys([
            KeyBinding::new("tab", NoAction, Some("TerminalInput")),
            KeyBinding::new("shift-tab", NoAction, Some("TerminalInput")),
            KeyBinding::new("ctrl-c", NoAction, Some(KEY_CONTEXT)),
        ]);
    }
    let context = KeyBindingContextPredicate::Identifier(KEY_CONTEXT.into());
    let context = Rc::new(context);
    let shortcuts: [(_, Box<dyn Action>); 2] = [(copy, Box::new(Copy)), (paste, Box::new(Paste))];
    let shortcuts = shortcuts.into_iter().filter_map(|(keys, action)| {
        let keys = keys?.unparse(cx.platform_info().os);
        let binding = KeyBinding::load(&keys, action, Some(context.clone()), false, None, cx);
        Some(binding.expect("a keystroke can be read again"))
    });
    let shortcuts: Vec<_> = shortcuts.collect();
    cx.bind_keys(shortcuts);
}

/// Whether the terminal sends anything to the program for this key together with
/// Cmd, Ctrl or Alt, or for this function key.
pub fn is_input(keystroke: &Keystroke, os: OperatingSystem) -> bool {
    let event = KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    };
    key_bytes(&event, false, Backspace::Delete, os).is_some()
}

/// The bytes to send for a key, or `None` to leave it alone. The platform then
/// delivers the text it types, if any, to the input handler.
pub(crate) fn key_bytes(
    event: &KeyDownEvent,
    application_cursor_keys: bool,
    backspace: Backspace,
    os: OperatingSystem,
) -> Option<Vec<u8>> {
    let modifiers = event.keystroke.modifiers;
    let key = event.keystroke.key.as_str();
    if modifiers.platform {
        return None;
    }
    let text = event
        .keystroke
        .key_char
        .as_deref()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control));
    if let Some(text) = text
        && types_text(event, os)
    {
        // Left alone, a held key opens the accent popup of macOS.
        let repeats = os == OperatingSystem::Mac && event.is_held;
        return repeats.then(|| text.as_bytes().to_vec());
    }
    if let Some(sequence) = escape_sequence(key, modifiers, application_cursor_keys, backspace) {
        return Some(sequence.into_bytes());
    }

    let sequence = if modifiers.control {
        char::from(control_character(key)?).to_string()
    } else if !modifiers.alt {
        return None;
    } else if let Some(text) = text {
        text.to_owned()
    } else {
        let key = single_character(key)?;
        if modifiers.shift {
            key.to_uppercase().collect()
        } else {
            key.to_string()
        }
    };
    Some(with_alt(modifiers, &sequence).into_bytes())
}

/// How many pages a key scrolls, back into the history when positive.
pub(crate) fn pages_to_scroll(keystroke: &Keystroke) -> Option<i32> {
    if keystroke.modifiers != Modifiers::shift() {
        return None;
    }
    match keystroke.key.as_str() {
        "pageup" => Some(1),
        "pagedown" => Some(-1),
        _ => None,
    }
}

/// The cursor keys that stand for scrolling by `lines`.
pub(crate) fn wheel_bytes(lines: i32, application_cursor_keys: bool) -> Vec<u8> {
    let key = if lines > 0 { "up" } else { "down" };
    function_key(key, Modifiers::default(), application_cursor_keys)
        .unwrap_or_default()
        .repeat(lines.unsigned_abs() as usize)
        .into_bytes()
}

/// Whether the character of a key counts as text rather than as a combination
/// with Ctrl or Alt.
fn types_text(event: &KeyDownEvent, os: OperatingSystem) -> bool {
    let modifiers = event.keystroke.modifiers;
    match os {
        // Option selects a character like Shift does.
        OperatingSystem::Mac => !modifiers.control,
        // Windows reports AltGr as Ctrl and Alt, and flags that it matters.
        OperatingSystem::Windows if event.prefer_character_input => true,
        // Linux does not report AltGr as a modifier at all.
        _ => !modifiers.control && !modifiers.alt,
    }
}

fn escape_sequence(
    key: &str,
    modifiers: Modifiers,
    application_cursor_keys: bool,
    backspace: Backspace,
) -> Option<String> {
    let simple = match key {
        "enter" => "\r",
        "tab" if modifiers.shift => return Some("\x1b[Z".into()),
        "tab" => "\t",
        "escape" => "\x1b",
        "backspace" if modifiers.control == (backspace == Backspace::Delete) => "\x08",
        "backspace" => "\x7f",
        "space" if modifiers.control => "\0",
        "space" if modifiers.alt => " ",
        _ => return function_key(key, modifiers, application_cursor_keys),
    };
    Some(with_alt(modifiers, simple))
}

fn with_alt(modifiers: Modifiers, sequence: &str) -> String {
    let prefix = if modifiers.alt { "\x1b" } else { "" };
    format!("{prefix}{sequence}")
}

fn function_key(key: &str, modifiers: Modifiers, application_cursor_keys: bool) -> Option<String> {
    /// How the sequence of a key ends.
    enum Form {
        Cursor(char),
        Function(char),
        Number(u8),
    }
    let form = match key {
        "up" => Form::Cursor('A'),
        "down" => Form::Cursor('B'),
        "right" => Form::Cursor('C'),
        "left" => Form::Cursor('D'),
        "end" => Form::Cursor('F'),
        "home" => Form::Cursor('H'),
        "f1" => Form::Function('P'),
        "f2" => Form::Function('Q'),
        "f3" => Form::Function('R'),
        "f4" => Form::Function('S'),
        "insert" => Form::Number(2),
        "delete" => Form::Number(3),
        "pageup" => Form::Number(5),
        "pagedown" => Form::Number(6),
        "f5" => Form::Number(15),
        "f6" => Form::Number(17),
        "f7" => Form::Number(18),
        "f8" => Form::Number(19),
        "f9" => Form::Number(20),
        "f10" => Form::Number(21),
        "f11" => Form::Number(23),
        "f12" => Form::Number(24),
        "f13" => Form::Number(25),
        "f14" => Form::Number(26),
        "f15" => Form::Number(28),
        "f16" => Form::Number(29),
        "f17" => Form::Number(31),
        "f18" => Form::Number(32),
        "f19" => Form::Number(33),
        "f20" => Form::Number(34),
        _ => return None,
    };
    // https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h2-PC-Style-Function-Keys
    let modifier_code = 1
        + u8::from(modifiers.shift)
        + 2 * u8::from(modifiers.alt)
        + 4 * u8::from(modifiers.control);
    Some(match (form, modifier_code) {
        (Form::Cursor(letter), 1) if !application_cursor_keys => format!("\x1b[{letter}"),
        (Form::Cursor(letter) | Form::Function(letter), 1) => format!("\x1bO{letter}"),
        (Form::Cursor(letter) | Form::Function(letter), code) => format!("\x1b[1;{code}{letter}"),
        (Form::Number(number), 1) => format!("\x1b[{number}~"),
        (Form::Number(number), code) => format!("\x1b[{number};{code}~"),
    })
}

fn control_character(key: &str) -> Option<u8> {
    Some(match single_character(key)? {
        letter @ ('a'..='z' | 'A'..='Z') => letter as u8 & 0x1f,
        '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn single_character(key: &str) -> Option<char> {
    let mut characters = key.chars();
    characters.next().filter(|_| characters.next().is_none())
}
