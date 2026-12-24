use tokio::sync::oneshot;

use crate::Entry;

/// Asks what to do with a file whose name is taken. Dropping it skips the file.
pub struct ExistsPrompt {
    source: Entry,
    target: Entry,
    answer: oneshot::Sender<(ExistsAnswer, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistsAnswer {
    /// The rights and the owner of the old file stay.
    Replace,
    /// The new one gets a number.
    KeepBoth,
    Skip,
}

impl ExistsPrompt {
    /// The prompt, and the place where its answer arrives.
    pub(super) fn new(
        source: Entry,
        target: Entry,
    ) -> (Self, oneshot::Receiver<(ExistsAnswer, bool)>) {
        let (answer, receiver) = oneshot::channel();
        let prompt = Self {
            source,
            target,
            answer,
        };
        (prompt, receiver)
    }

    pub fn source(&self) -> &Entry {
        &self.source
    }

    /// What is there. It may be a link to a file.
    pub fn target(&self) -> &Entry {
        &self.target
    }

    /// With `for_all`, the transfer does not ask again.
    pub fn answer(self, answer: ExistsAnswer, for_all: bool) {
        // Fails when the transfer is over by now.
        let _ = self.answer.send((answer, for_all));
    }
}

/// Such as `backup (2).tar.gz`.
pub(super) fn numbered(name: &[u8], number: u32) -> Vec<u8> {
    let dot = name.iter().skip(1).position(|&byte| byte == b'.');
    let (stem, extensions) = name.split_at(dot.map_or(name.len(), |dot| dot + 1));
    [stem, format!(" ({number})").as_bytes(), extensions].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_the_number_before_all_extensions() {
        for (name, expected) in [
            ("notes.txt", "notes (2).txt"),
            ("backup.tar.gz", "backup (2).tar.gz"),
            ("Dockerfile", "Dockerfile (2)"),
            (".env", ".env (2)"),
            (".env.local", ".env (2).local"),
            ("a.", "a (2)."),
        ] {
            let numbered = numbered(name.as_bytes(), 2);
            assert_eq!(String::from_utf8(numbered).unwrap(), expected);
        }
    }
}
