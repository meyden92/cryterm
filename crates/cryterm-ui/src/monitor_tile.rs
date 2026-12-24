use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px,
};

use crate::{
    LiveDot, ProductionMark, TruncatedText,
    choice::{Choice, ClickHandler, focus_ring},
    tokens,
};

/// The width of the picture in proportion to its height.
const PICTURE_ASPECT_RATIO: f32 = 1.5;
const COMPACT_PICTURE_WIDTH: Pixels = px(72.);

/// A connected Session with a live picture of its terminal. The element around
/// the tiles has to have the role [`Role::ListBox`](gpui_kit::Role::ListBox).
#[derive(IntoElement)]
pub struct MonitorTile {
    id: ElementId,
    title: SharedString,
    running_time: SharedString,
    picture: AnyElement,
    compact: bool,
    is_production: bool,
    on_click: Option<ClickHandler>,
}

impl MonitorTile {
    /// The picture has to fill the space it gets.
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        running_time: impl Into<SharedString>,
        picture: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            running_time: running_time.into(),
            picture: picture.into_any_element(),
            compact: false,
            is_production: false,
            on_click: None,
        }
    }

    /// Shows a small picture beside the text instead of a large one above it.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn production(mut self, is_production: bool) -> Self {
        self.is_production = is_production;
        self
    }

    /// Also called for Enter and the space bar.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for MonitorTile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        });
        // Says nothing about the picture, which may show confidential things.
        let mark = match self.is_production {
            true => ", production",
            false => "",
        };
        let label = format!("{}{mark}, {}", self.title, self.running_time);
        let mut choice = Choice::new(self.id, label.into(), focus.read(cx));
        choice.on_click = self.on_click;

        let picture = div()
            .aspect_ratio(PICTURE_ASPECT_RATIO)
            .flex_shrink_0()
            .overflow_hidden()
            .border_color(tokens::BORDER)
            .child(self.picture);
        let text = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .font_weight(FontWeight::MEDIUM)
                    .child(LiveDot::new("live"))
                    .child(TruncatedText::new("title", self.title))
                    .when(self.is_production, |title| {
                        let mark = ProductionMark::new("production");
                        title.child(match self.compact {
                            true => mark.short(),
                            false => mark,
                        })
                    }),
            )
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new("running-time", self.running_time)),
            );
        let tile = div()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .rounded(tokens::RADIUS_L)
            .border_color(tokens::BORDER)
            .bg(Hsla::from(tokens::SURFACE))
            // A press leaves the keyboard with the terminal. Only a click shows
            // another one.
            .on_any_mouse_down(|_, window, _| window.prevent_default());
        let tile = if self.compact {
            tile.items_center()
                .gap(tokens::SPACE_S)
                .p(tokens::SPACE_S)
                .child(picture.w(COMPACT_PICTURE_WIDTH).border_1())
                .child(text.flex_1())
        } else {
            tile.flex_col()
                .child(
                    picture
                        .w_full()
                        // Keeps the picture, whose corners are square, off the
                        // round ones of the tile.
                        .p(tokens::SPACE_XS)
                        .rounded_t(tokens::RADIUS_L)
                        .bg(Hsla::from(tokens::SURFACE))
                        .border_b_1(),
                )
                .child(text.p(tokens::SPACE_M))
        };
        choice.apply(tile, focus_ring())
    }
}
