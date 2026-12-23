use std::sync::{Arc, Mutex};

use cryterm_app::{ClipboardUnreachable, SystemClipboard};
use cryterm_vault::SecretText;

/// Stands in for the clipboard of the system. All clones are the same one.
#[derive(Clone, Default)]
pub struct TestClipboard(Arc<Mutex<Content>>);

#[derive(Default)]
struct Content {
    text: Option<String>,
    is_unreachable: bool,
}

impl TestClipboard {
    /// What another app would paste.
    pub fn text(&self) -> Option<String> {
        self.0.lock().unwrap().text.clone()
    }

    /// Another app copies something.
    pub fn copy_elsewhere(&self, text: &str) {
        self.0.lock().unwrap().text = Some(text.to_owned());
    }

    /// Another app keeps the clipboard to itself, or lets it go again.
    pub fn set_unreachable(&self, is_unreachable: bool) {
        self.0.lock().unwrap().is_unreachable = is_unreachable;
    }

    fn reach<R>(
        &self,
        action: impl FnOnce(&mut Option<String>) -> R,
    ) -> Result<R, ClipboardUnreachable> {
        let mut content = self.0.lock().unwrap();
        match content.is_unreachable {
            true => Err(ClipboardUnreachable),
            false => Ok(action(&mut content.text)),
        }
    }
}

impl SystemClipboard for TestClipboard {
    fn copy_secret(&mut self, secret: &str) -> Result<(), ClipboardUnreachable> {
        self.reach(|text| *text = Some(secret.to_owned()))
    }

    fn text(&mut self) -> Result<Option<SecretText>, ClipboardUnreachable> {
        self.reach(|text| text.clone().map(SecretText::new))
    }

    fn clear(&mut self) -> Result<(), ClipboardUnreachable> {
        self.reach(|text| *text = None)
    }
}
