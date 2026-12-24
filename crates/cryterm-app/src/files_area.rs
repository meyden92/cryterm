use cryterm_files::FilePath;
use cryterm_vault::Host;
use gpui_kit::{
    App, Context, Entity, IntoElement, MouseButton, MouseMoveEvent, Pixels, PlatformInput, Render,
    Subscription, Window,
    component::resizable::{h_resizable, resizable_panel},
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext,
    file_pane::{Browsing, FilePane, FilePaneEvent, Half},
    file_place::Place,
    open_files::OpenFiles,
    transfer_list::TransferList,
    transfers::FolderChanged,
};

/// So that the name, the size and the date stay in view.
const PANE_MIN_WIDTH: Pixels = px(330.);

/// The Area with two File Panes, between which files are copied.
pub(crate) struct FilesArea {
    left: Entity<FilePane>,
    right: Entity<FilePane>,
    transfers: Entity<TransferList>,
    open_files: Entity<OpenFiles>,
    _pane_events: [Subscription; 2],
    _changes: [Subscription; 2],
}

impl FilesArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let browsing = cx.new(|_| Browsing::default());
        let [left, right] = [Half::Left, Half::Right].map(|half| {
            cx.new(|cx| FilePane::new(half, context.clone(), browsing.clone(), window, cx))
        });
        let transfers = cx.new(|cx| TransferList::new(context.clone(), cx));
        let open_files = cx.new(|cx| OpenFiles::new(context.clone(), cx));
        Self {
            _changes: [
                cx.subscribe_in(&context.transfers, window, Self::follow_change),
                cx.subscribe_in(&context.working_copies, window, Self::follow_change),
            ],
            _pane_events: [&left, &right]
                .map(|pane| cx.subscribe_in(pane, window, Self::handle_pane_event)),
            left,
            right,
            transfers,
            open_files,
        }
    }

    fn follow_change<Source>(
        &mut self,
        _: &Entity<Source>,
        FolderChanged { place, folder }: &FolderChanged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reload_showing(place, folder, window, cx);
    }

    fn handle_pane_event(
        &mut self,
        pane: &Entity<FilePane>,
        event: &FilePaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other = match *pane == self.left {
            true => &self.right,
            false => &self.left,
        };
        match event {
            FilePaneEvent::SwitchPane => other.update(cx, |pane, cx| pane.focus(window, cx)),
            FilePaneEvent::CopyToOtherSide(paths) => {
                let from = pane.read(cx).place().cloned();
                match (from, other.read(cx).folder().cloned()) {
                    (Some(from), Some(folder)) => other.update(cx, |other, cx| {
                        other.copy_here(from, paths.clone(), folder, window, cx);
                    }),
                    _ => pane.update(cx, |pane, cx| {
                        pane.tell("The other side shows no folder yet.".to_owned(), cx);
                    }),
                }
            }
            FilePaneEvent::Changed {
                place,
                folders,
                select,
            } => {
                for folder in folders {
                    if !select.is_empty() && pane.read(cx).shows(place, folder) {
                        pane.update(cx, |pane, _| pane.select_next(select.clone()));
                    }
                    self.reload_showing(place, folder, window, cx);
                }
            }
        }
    }

    /// Shows what is copied.
    pub fn show_transfers(&mut self, cx: &mut Context<Self>) {
        self.transfers.update(cx, TransferList::unfold);
    }

    /// Call it whenever the user is about to see the Area.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in [&self.left, &self.right] {
            pane.update(cx, |pane, cx| pane.start(window, cx));
        }
    }

    /// Shows the files of the Host in the half that does already, or else on the right.
    pub fn browse(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let mut panes = [&self.right, &self.left].into_iter();
        let shown = panes.find(|pane| pane.read(cx).host() == Some(host.id));
        let pane = shown.unwrap_or(&self.right).clone();
        pane.update(cx, |pane, cx| {
            pane.show(Place::Host(Box::new(host.clone())), None, window, cx);
            pane.focus(window, cx);
        });
    }

    /// After CryTerm has changed something in this folder.
    pub fn reload_showing(
        &mut self,
        place: &Place,
        folder: &FilePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for pane in [&self.left, &self.right] {
            pane.update(cx, |pane, cx| {
                if pane.shows(place, folder) {
                    pane.reload(window, cx);
                }
            });
        }
    }
}

impl Render for FilesArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.has_active_drag() && window.last_input_was_keyboard() {
            window.defer(cx, wake_pointer);
        }
        let panel = |pane: &Entity<FilePane>| {
            resizable_panel()
                .size_range(PANE_MIN_WIDTH..Pixels::MAX)
                .child(pane.clone())
        };
        let panes = h_resizable("file-panes")
            .child(panel(&self.left))
            .child(panel(&self.right));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(panes))
            .child(self.open_files.clone())
            .child(self.transfers.clone())
    }
}

/// GPUI finds nothing below the pointer after a key was pressed, until the mouse moves in
/// the window. It does not count files that come from another program as a move, so they
/// could not be dropped.
fn wake_pointer(window: &mut Window, cx: &mut App) {
    let moved = MouseMoveEvent {
        position: window.mouse_position(),
        pressed_button: Some(MouseButton::Left),
        modifiers: window.modifiers(),
    };
    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
}
