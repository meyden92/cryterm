use gpui_kit::{App, AppContext, Context, Entity, EntityId, Window};

use crate::{Host, HostId, SessionState, SessionTab};

/// Owns the tabs of all Sessions, their order and which of them is shown.
#[derive(Default)]
pub struct Sessions {
    tabs: Vec<Entity<SessionTab>>,
    /// The tab that is shown, or `None` for the Vault.
    active: Option<EntityId>,
}

impl Sessions {
    /// Shows the tab of the Host. Without one, starts a Session in a new tab.
    pub fn connect(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .tabs
            .iter()
            .find(|tab| tab.read(cx).host().id == host.id);
        let id = match open {
            Some(tab) => tab.entity_id(),
            None => {
                let tab = cx.new(|cx| SessionTab::new(host.clone(), window, cx));
                let id = tab.entity_id();
                self.tabs.push(tab);
                id
            }
        };
        self.show(Some(id), window, cx);
    }

    /// Shows a tab, or the Vault for `None`. A tab that is gone changes nothing.
    pub fn show(&mut self, tab: Option<EntityId>, window: &mut Window, cx: &mut Context<Self>) {
        if tab.is_some_and(|id| self.tab(id).is_none()) {
            return;
        }
        if let Some(former) = self.active() {
            former.update(cx, |former, cx| former.set_shown(false, window, cx));
        }
        self.active = tab;
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.set_shown(true, window, cx));
        }
        cx.notify();
    }

    pub fn active(&self) -> Option<&Entity<SessionTab>> {
        self.active.and_then(|id| self.tab(id))
    }

    pub fn tabs(&self) -> &[Entity<SessionTab>] {
        &self.tabs
    }

    /// The tabs whose Session is connected.
    pub fn live(&self, cx: &App) -> impl Iterator<Item = &Entity<SessionTab>> {
        self.tabs
            .iter()
            .filter(|tab| tab.read(cx).state() == SessionState::Connected)
    }

    /// The first tab with a connected Session to the Host.
    pub fn live_session(&self, host: HostId, cx: &App) -> Option<&Entity<SessionTab>> {
        self.live(cx).find(|tab| tab.read(cx).host().id == host)
    }

    fn tab(&self, id: EntityId) -> Option<&Entity<SessionTab>> {
        self.tabs.iter().find(|tab| tab.entity_id() == id)
    }
}
