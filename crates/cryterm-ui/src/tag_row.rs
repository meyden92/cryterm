use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Role, SharedString, Style, TestSupportExt,
    Window, div, point, prelude::*, px, relative, size,
};

use crate::{TruncatedText, tag_chip::CHIP_HEIGHT, tokens};

/// Below this, a chip that is cut off tells nothing any more.
const CUT_CHIP_MIN_WIDTH: Pixels = px(40.);

/// One line of chips that shows as many as fit into its width, and how many more
/// there are. Without a chip it is as high as with some.
pub struct TagRow {
    all: SharedString,
    /// Those that are drawn, once it is known which ones fit.
    chips: Vec<AnyElement>,
}

impl TagRow {
    /// Takes a chip for every Tag, in the same order.
    pub fn new(tags: &[String], chips: impl IntoIterator<Item = AnyElement>) -> Self {
        Self {
            all: tags.join(", ").into(),
            chips: chips.into_iter().collect(),
        }
    }

    /// Tells that there are more Tags than those that are shown.
    fn more(&self, count: usize) -> AnyElement {
        div()
            .id("more-tags")
            .test_support()
            .role(Role::Label)
            .aria_label(format!("All tags: {}", self.all))
            .h(CHIP_HEIGHT)
            .flex()
            .items_center()
            .px(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_S)
            .bg(Hsla::from(tokens::RAISED))
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .tooltip(TruncatedText::tooltip("all-tags", self.all.clone()))
            .child(format!("+{count}"))
            .into_any_element()
    }

    /// Leaves only the chips that fit, with their distances from the left.
    fn fit(&mut self, width: Pixels, window: &mut Window, cx: &mut App) -> Vec<Pixels> {
        let mut measure = |chip: &mut AnyElement, width: AvailableSpace| {
            let space = size(width, AvailableSpace::MaxContent);
            chip.layout_as_root(space, window, cx).width
        };
        let total = self.chips.len();
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut start = px(0.);
        for chip in &mut self.chips {
            let end = start + measure(chip, AvailableSpace::MaxContent);
            starts.push(start);
            ends.push(end);
            if end > width {
                break;
            }
            start = end + tokens::SPACE_XS;
        }
        if ends.last().is_none_or(|end| *end <= width) {
            return starts;
        }
        // As if none of them fitted, so that it is wide enough for every number.
        let left = match total {
            1 => width,
            _ => {
                let more = measure(&mut self.more(total), AvailableSpace::MaxContent);
                width - more - tokens::SPACE_XS
            }
        };
        let mut fitting = ends.iter().take_while(|end| **end <= left).count();
        let mut more_start = match fitting {
            0 => px(0.),
            _ => ends[fitting - 1] + tokens::SPACE_XS,
        };
        if fitting == 0 && left >= CUT_CHIP_MIN_WIDTH {
            let cut = measure(&mut self.chips[0], AvailableSpace::Definite(left));
            more_start = cut + tokens::SPACE_XS;
            fitting = 1;
        }
        self.chips.truncate(fitting);
        starts.truncate(fitting);
        if fitting < total {
            let mut more = self.more(total - fitting);
            measure(&mut more, AvailableSpace::MaxContent);
            self.chips.push(more);
            starts.push(more_start);
        }
        starts
    }
}

impl Element for TagRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = CHIP_HEIGHT.into();
        style.flex_shrink = 0.;
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let starts = self.fit(bounds.size.width, window, cx);
        for (chip, start) in self.chips.iter_mut().zip(starts) {
            chip.prepaint_at(bounds.origin + point(start, px(0.)), window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for chip in &mut self.chips {
            chip.paint(window, cx);
        }
    }
}
