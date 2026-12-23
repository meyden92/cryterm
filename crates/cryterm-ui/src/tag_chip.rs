use gpui_kit::{
    App, ClickEvent, ElementId, Hsla, IntoElement, MouseButton, Pixels, RenderOnce, Role,
    SharedString, TestSupportExt, Window,
    assets::IconName,
    base::A11yDisabledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    TruncatedText,
    choice::{ClickHandler, focus_ring},
    tokens,
};

pub(crate) const CHIP_HEIGHT: Pixels = px(20.);
const CHIP_MAX_WIDTH: Pixels = px(160.);

/// A Tag, which is cut off if it is long.
#[derive(IntoElement)]
pub struct TagChip {
    id: ElementId,
    tag: SharedString,
    is_tab_stop: bool,
    on_click: Option<ClickHandler>,
    on_remove: Option<ClickHandler>,
}

impl TagChip {
    pub fn new(id: impl Into<ElementId>, tag: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            tag: tag.into(),
            is_tab_stop: false,
            on_click: None,
            on_remove: None,
        }
    }

    /// Lets the keyboard get to it. Not for a Tag inside of something that the user
    /// can choose.
    pub fn tab_stop(mut self) -> Self {
        self.is_tab_stop = true;
        self
    }

    /// The elements around it do not get the click.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Adds a button that takes the Tag away.
    pub fn on_remove(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_remove = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for TagChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let role = match self.on_click {
            Some(_) => Role::Button,
            None => Role::Label,
        };
        let focus = self.is_tab_stop.then(|| {
            let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
            focus.read(cx).clone().tab_stop(true)
        });
        let remove = self.on_remove.map(|handler| {
            Button::new("remove")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .accessibility_label(format!("Remove {}", self.tag))
                .on_click(handler)
        });
        div()
            .id(self.id)
            .test_support()
            .role(role)
            .aria_label(self.tag.clone())
            .h(CHIP_HEIGHT)
            .min_w_0()
            .max_w(CHIP_MAX_WIDTH)
            .flex()
            .items_center()
            .gap(tokens::SPACE_XS)
            .px(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_S)
            .bg(Hsla::from(tokens::RAISED))
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .child(TruncatedText::new("text", self.tag))
            .children(remove)
            .when_some(self.on_click, |chip, handler| {
                chip.cursor_pointer()
                    .hover(|style| style.bg(Hsla::from(tokens::HOVER)).text_color(tokens::TEXT))
                    // Or else what is around it would get the keyboard.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |click, window, cx| {
                        cx.stop_propagation();
                        handler(click, window, cx);
                    })
            })
            .when_some(focus, |chip, focus| {
                chip.track_focus(&focus)
                    .focus_visible(|style| style.shadow(vec![focus_ring()]))
            })
            // Scrolls it into view when the keyboard gets to it.
            .a11y_disabled(false)
    }
}
