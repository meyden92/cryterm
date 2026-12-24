use cryterm_files::FilePath;
use cryterm_vault::Host;
use gpui_kit::{
    Context, Entity, IntoElement, Pixels, Render, Subscription, Window,
    component::resizable::{h_resizable, resizable_panel},
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext,
    file_pane::{Browsing, FilePane, FilePaneEvent, Half},
    file_place::Place,
};

/// So that the name, the size and the date stay in view.
const PANE_MIN_WIDTH: Pixels = px(330.);

/// The Area with two File Panes, between which files are copied.
pub(crate) struct FilesArea {
    left: Entity<FilePane>,
    right: Entity<FilePane>,
    _switches: [Subscription; 2],
}

impl FilesArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let browsing = cx.new(|_| Browsing::default());
        let [left, right] = [Half::Left, Half::Right].map(|half| {
            cx.new(|cx| FilePane::new(half, context.clone(), browsing.clone(), window, cx))
        });
        let switch = |from: &Entity<FilePane>, to: &Entity<FilePane>, cx: &mut Context<Self>| {
            let to = to.clone();
            cx.subscribe_in(from, window, move |_, _, event, window, cx| match event {
                FilePaneEvent::SwitchPane => to.update(cx, |pane, cx| pane.focus(window, cx)),
            })
        };
        Self {
            _switches: [switch(&left, &right, cx), switch(&right, &left, cx)],
            left,
            right,
        }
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
                if pane.place() == Some(place) && pane.folder() == Some(folder) {
                    pane.reload(window, cx);
                }
            });
        }
    }
}

impl Render for FilesArea {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let panel = |pane: &Entity<FilePane>| {
            resizable_panel()
                .size_range(PANE_MIN_WIDTH..Pixels::MAX)
                .child(pane.clone())
        };
        div().size_full().child(
            h_resizable("file-panes")
                .child(panel(&self.left))
                .child(panel(&self.right)),
        )
    }
}
