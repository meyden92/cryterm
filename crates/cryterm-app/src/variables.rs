//! The parts of a Snippet that change, written as `[[name]]`.

use std::collections::BTreeMap;

const MAX_NAME_LENGTH: usize = 50;

/// The names of the Variables, each once, in the order in which they first appear.
pub fn variables(command: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = command;
    while let Some((_, name, after)) = split_at_variable(rest) {
        if !names.contains(&name) {
            names.push(name);
        }
        rest = after;
    }
    names
}

/// Puts in the values as they are. A Variable without one stays as it is written.
pub fn fill(command: &str, values: &BTreeMap<String, String>) -> String {
    let mut filled = String::with_capacity(command.len());
    let mut rest = command;
    while let Some((before, name, after)) = split_at_variable(rest) {
        filled.push_str(before);
        match values.get(name) {
            Some(value) => filled.push_str(value),
            None => filled.push_str(&rest[before.len()..rest.len() - after.len()]),
        }
        rest = after;
    }
    filled + rest
}

/// What stands before the first Variable, its name, and what stands after it.
fn split_at_variable(text: &str) -> Option<(&str, &str, &str)> {
    text.char_indices().find_map(|(start, _)| {
        let (before, variable) = text.split_at(start);
        let inner = variable.strip_prefix("[[")?;
        let is_part_of_name =
            |character: char| character.is_alphanumeric() || matches!(character, '_' | '-');
        let end = inner.find(|character| !is_part_of_name(character))?;
        let (name, after) = inner.split_at(end);
        let after = after.strip_prefix("]]")?;
        let is_name =
            name.starts_with(char::is_alphabetic) && name.chars().count() <= MAX_NAME_LENGTH;
        is_name.then_some((before, name, after))
    })
}
