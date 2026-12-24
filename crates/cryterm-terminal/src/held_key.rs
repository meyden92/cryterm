use gpui_kit::{App, KeyDownEvent, KeyUpEvent, OperatingSystem};

/// A key that has already done something and may still be down. Repeated, it must do nothing
/// else.
#[derive(Default)]
pub struct HeldKey(Option<&'static str>);

impl HeldKey {
    pub fn new(key: &'static str) -> Self {
        Self(Some(key))
    }

    /// Whether this is only the repetition of the key. Every other one is new, and so is
    /// what follows it.
    pub fn repeats(&mut self, event: &KeyDownEvent, cx: &App) -> bool {
        // macOS tells which keys are repeated, but not when one is let go while Cmd is
        // down. X11 does it the other way round.
        let is_repeated = self.0 == Some(event.keystroke.key.as_str())
            && (event.is_held || cx.platform_info().os != OperatingSystem::Mac);
        if !is_repeated {
            // Only the last key is repeated. GPUI on X11 can lose that a key was let go when
            // Ctrl goes at the same moment.
            self.0 = None;
        }
        is_repeated
    }

    pub fn release(&mut self, event: &KeyUpEvent) {
        if self.0 == Some(event.keystroke.key.as_str()) {
            self.0 = None;
        }
    }
}
