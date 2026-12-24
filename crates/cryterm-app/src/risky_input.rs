//! What CryTerm asks about before it goes to a Production Host. This catches
//! mistakes and is no security boundary.

use cryterm_terminal::UserInput;
use gpui_kit::SharedString;
use zeroize::Zeroizing;

/// How many lines of a pasted text the question shows.
const SHOWN_LINES: usize = 5;

/// Why the user has to confirm an input.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Risk {
    /// A sentence.
    pub rule: SharedString,
    /// What would be sent, as far as it may be shown.
    pub shown: Vec<SharedString>,
    pub more_lines: usize,
}

impl Risk {
    /// For an input that is risky for several Hosts, whose lines can differ.
    pub fn and(mut self, other: Self) -> Self {
        if self.rule != other.rule {
            self.rule = format!("{} {}", self.rule, other.rule).into();
        }
        for line in other.shown {
            if !self.shown.contains(&line) {
                self.shown.push(line);
            }
        }
        self.more_lines = self.more_lines.max(other.more_lines);
        self
    }
}

/// The rules that always apply, as the settings show them.
pub(crate) const BUILT_IN: &[(&str, &[Rule])] = &[
    (
        "Files and disks",
        &[
            Rule::Switch {
                command: "rm",
                letters: &['r', 'R', 'f'],
                words: &["--recursive", "--force"],
            },
            Rule::Pattern("dd * of=*"),
            Rule::Pattern("mkfs*"),
            Rule::Switch {
                command: "chmod",
                letters: &['R'],
                words: &["--recursive"],
            },
            Rule::Switch {
                command: "chown",
                letters: &['R'],
                words: &["--recursive"],
            },
        ],
    ),
    (
        "System",
        &[
            Rule::Pattern("reboot"),
            Rule::Pattern("shutdown"),
            Rule::Pattern("poweroff"),
            Rule::Pattern("halt"),
            Rule::Pattern("killall"),
            Rule::Pattern("systemctl * stop"),
            Rule::Pattern("systemctl * restart"),
            Rule::Pattern("systemctl * disable"),
        ],
    ),
    (
        "Containers",
        &[
            Rule::Pattern("docker compose * down"),
            Rule::Pattern("docker-compose * down"),
            Rule::Pattern("docker * stop"),
            Rule::Pattern("docker * rm"),
            Rule::Pattern("docker * prune"),
            Rule::Pattern("kubectl * delete"),
        ],
    ),
    (
        "Databases",
        &[
            Rule::Pattern("drop"),
            Rule::Pattern("truncate"),
            Rule::Pattern("delete from"),
        ],
    ),
];

pub(crate) enum Rule {
    /// See [`matches`].
    Pattern(&'static str),
    /// A command that only is a risk with one of these switches. The letters can stand
    /// together with others.
    Switch {
        command: &'static str,
        letters: &'static [char],
        words: &'static [&'static str],
    },
}

impl Rule {
    /// How the rule is written for the user.
    pub fn text(&self) -> String {
        match self {
            Self::Pattern(pattern) => (*pattern).into(),
            Self::Switch {
                command,
                letters,
                words,
            } => {
                let letters = letters.iter().map(|letter| format!("-{letter}"));
                let words = words.iter().map(|word| (*word).to_owned());
                let switches: Vec<_> = letters.chain(words).collect();
                format!("{command} with {}", switches.join(", "))
            }
        }
    }

    fn matches(&self, words: &[&str]) -> bool {
        match self {
            Self::Pattern(pattern) => matches(pattern, words),
            Self::Switch {
                command,
                letters,
                words: switches,
            } => {
                let mut words = words.iter();
                words.any(|word| name(word) == *command)
                    && words.any(|word| {
                        let is_cluster = word.starts_with('-') && !word.starts_with("--");
                        is_cluster && word.contains(*letters) || switches.contains(word)
                    })
            }
        }
    }
}

/// What the user has typed since the last Enter. It can be a password.
pub(crate) struct Typed(Zeroizing<String>);

impl Typed {
    /// Enough for any command. A longer one is still in the line with the cursor.
    const CAPACITY: usize = 4096;

    pub fn new() -> Self {
        // Growing would leave copies behind.
        Self(Zeroizing::new(String::with_capacity(Self::CAPACITY)))
    }

    /// Follows an input that goes to the Host as these bytes.
    pub fn follow(&mut self, input: &UserInput, bytes: &[u8]) {
        let key = match input {
            UserInput::Key(event) => event.keystroke.key.as_str(),
            // The shell gets the command at once.
            UserInput::Run(_) => return self.clear(),
            UserInput::Text(_) | UserInput::Paste(_) | UserInput::Insert(_) => "",
        };
        // Ctrl+C, Ctrl+U and Ctrl+O, with which some shells run the line.
        let clears =
            matches!(key, "up" | "down" | "escape") || matches!(bytes, [0x03 | 0x15 | 0x0f]);
        if clears {
            return self.clear();
        }
        if key == "backspace" {
            self.0.pop();
            return;
        }
        let text = match input {
            UserInput::Paste(text) | UserInput::Insert(text) => text,
            // Those of other keys are no text.
            _ if bytes.first() == Some(&0x1b) => return,
            _ => str::from_utf8(bytes).unwrap_or_default(),
        };
        for character in text.chars() {
            if is_line_break(character) {
                self.clear();
            } else if !character.is_control()
                && self.0.len() + character.len_utf8() <= Self::CAPACITY
            {
                self.0.push(character);
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// Whether to ask before an input goes to the Host as these bytes. `line` is the one
    /// with the cursor.
    pub fn risk_of(
        &self,
        input: &UserInput,
        bytes: &[u8],
        line: &str,
        own: &[String],
    ) -> Option<Risk> {
        match input {
            UserInput::Paste(text) => risk_of_paste(text),
            // The user has confirmed the Snippet before.
            UserInput::Insert(_) | UserInput::Run(_) => None,
            UserInput::Key(_) | UserInput::Text(_) => {
                if !bytes
                    .iter()
                    .any(|byte| matches!(byte, b'\r' | b'\n' | 0x0f))
                {
                    return None;
                }
                let new = str::from_utf8(bytes)
                    .unwrap_or_default()
                    .trim_end_matches('\u{f}');
                let typed = Zeroizing::new([self.0.as_str(), new].concat());
                risk_of_command(line, &typed, own)
            }
        }
    }
}

/// `typed` counts as well, because the Host may not have shown it yet. If only that
/// matches, it can be a password, so the risk does not show it.
fn risk_of_command(line: &str, typed: &str, own: &[String]) -> Option<Risk> {
    let in_line = rule_for(line, own).map(|rule| Risk {
        rule: format!("It matches “{rule}”.").into(),
        shown: vec![line.trim().to_owned().into()],
        more_lines: 0,
    });
    in_line.or_else(|| {
        Some(Risk {
            rule: format!("What you have typed matches “{}”.", rule_for(typed, own)?).into(),
            shown: Vec::new(),
            more_lines: 0,
        })
    })
}

/// The Host runs every line that has a line break.
fn risk_of_paste(text: &str) -> Option<Risk> {
    if !text.contains(is_line_break) {
        return None;
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = text.lines().map(|line| {
        // The Host does not get the others either.
        let characters = line.chars().filter(|it| *it == '\t' || !it.is_control());
        SharedString::from(characters.collect::<String>())
    });
    let shown: Vec<_> = lines.by_ref().take(SHOWN_LINES).collect();
    Some(Risk {
        rule: match shown.len() {
            1 => "The pasted text ends with a line break, so it runs at once.",
            _ => "The pasted text has several lines, and each of them can run at once.",
        }
        .into(),
        shown,
        more_lines: lines.count(),
    })
}

fn is_line_break(character: char) -> bool {
    matches!(character, '\r' | '\n')
}

/// The longest pattern that the user can add, in characters.
const MAX_PATTERN_LENGTH: usize = 200;

/// Between these, commands follow each other.
const BETWEEN_COMMANDS: [char; 7] = [';', '|', '&', '(', ')', '\n', '\r'];

/// What to save as another pattern beside the user's own ones, or why it cannot be.
pub(crate) fn check_pattern(text: &str, own: &[String]) -> Result<String, &'static str> {
    let words: Vec<_> = text.split_whitespace().collect();
    let pattern = words.join(" ");
    let is_same = |other: &str| other.to_lowercase() == pattern.to_lowercase();
    let mut built_in = BUILT_IN.iter().flat_map(|(_, rules)| *rules);
    if words.is_empty() {
        Err("The pattern is missing.")
    } else if words.iter().all(|word| word.chars().all(|it| it == '*')) {
        Err("This would match every command.")
    } else if pattern.chars().count() > MAX_PATTERN_LENGTH {
        Err("A pattern can have up to 200 characters.")
    } else if pattern.contains(BETWEEN_COMMANDS) || pattern.contains(QUOTES) {
        Err("A pattern is about the words of one command, without quotes and ; | & ( ).")
    } else if own.iter().any(|other| is_same(other)) || built_in.any(|rule| is_same(&rule.text())) {
        Err("This pattern is there already.")
    } else {
        Ok(pattern)
    }
}

/// They only hold words together.
const QUOTES: [char; 3] = ['\'', '"', '`'];

fn rule_for(text: &str, own: &[String]) -> Option<String> {
    let commands: Vec<Vec<&str>> = text
        .split(BETWEEN_COMMANDS)
        .map(|command| {
            let words = command.split(|c: char| c.is_whitespace() || QUOTES.contains(&c));
            words.filter(|word| !word.is_empty()).collect()
        })
        .collect();
    let built_in = BUILT_IN.iter().flat_map(|(_, rules)| *rules);
    let mut built_in = built_in.filter(|rule| commands.iter().any(|words| rule.matches(words)));
    let mut own = own
        .iter()
        .filter(|pattern| commands.iter().any(|words| matches(pattern, words)));
    built_in
        .next()
        .map(Rule::text)
        .or_else(|| own.next().cloned())
}

/// Whether the words of `pattern` follow each other somewhere in a command, in upper
/// or lower case. `*` in a word stands for any characters, and alone for any number
/// of words. The path of the first word does not count.
fn matches(pattern: &str, words: &[&str]) -> bool {
    let pattern = pattern.to_lowercase();
    let first = pattern.split_whitespace().next();
    let pattern: Vec<_> = ["*"]
        .into_iter()
        .chain(pattern.split_whitespace())
        .chain(["*"])
        .collect();
    let words: Vec<_> = words.iter().map(|word| word.to_lowercase()).collect();
    is_like(
        &pattern,
        &words,
        |part| *part == "*",
        |part, word| {
            let word = if Some(*part) == first {
                name(word)
            } else {
                word
            };
            let (part, word): (Vec<_>, Vec<_>) = (part.chars().collect(), word.chars().collect());
            is_like(&part, &word, |part| *part == '*', |part, c| part == c)
        },
    )
}

/// Compares from left to right. After a difference it goes back to the last star, which
/// then stands for one item more, so the effort stays small for any pattern.
fn is_like<P, T>(
    pattern: &[P],
    items: &[T],
    is_star: impl Fn(&P) -> bool,
    is_same: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut part, mut item) = (0, 0);
    let mut last_star = None;
    while item < items.len() {
        match pattern.get(part) {
            Some(star) if is_star(star) => {
                last_star = Some((part, item));
                part += 1;
            }
            Some(other) if is_same(other, &items[item]) => {
                part += 1;
                item += 1;
            }
            _ => match &mut last_star {
                Some((star, start)) => {
                    *start += 1;
                    (part, item) = (*star + 1, *start);
                }
                None => return false,
            },
        }
    }
    pattern[part..].iter().all(is_star)
}

/// The command without its path and without the backslash that keeps an alias away.
fn name(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}
