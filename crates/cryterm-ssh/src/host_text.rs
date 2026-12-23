/// How much of a text is kept.
const MAX_CHARS: usize = 1000;

/// A text of the Host as a single line of limited length that only goes in the
/// direction of its own letters, so that it cannot pose as anything else.
pub(crate) fn plain(text: &str) -> String {
    let characters = text.chars().filter_map(|character| match character {
        // Without a space, the words around them would become one.
        '\t'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => Some(' '),
        // They change the direction of the text around them.
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
            None
        }
        character if character.is_control() => None,
        character => Some(character),
    });
    let line: String = characters
        .skip_while(|character| character.is_whitespace())
        .take(MAX_CHARS)
        .collect();
    line.trim_end().to_owned()
}
