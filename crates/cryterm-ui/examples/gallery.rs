//! Shows every color, size and component and some of the icons to judge them by
//! eye.

use cryterm_ui::{
    Assets, Card, ConflictMark, DetailList, EmptyState, FilterField, InstalledFonts, ListColumn,
    ListHeader, ListRow, LiveDot, MonitorTile, PathBar, ProductionMark, SectionHeading, TagChip,
    TagRow, TerminalList, TerminalRow, TransferRow, TruncatedText,
    terminal_themes::{self, TerminalColors},
    tokens::{self, Color},
};
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, FontWeight, Hsla, IntoElement, Pixels, QuitMode,
    Render, Role, ScrollHandle, SharedString, Window, WindowOptions,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::DialogFooter,
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px,
};

const COLORS: [(&str, Color); 12] = [
    ("BACKGROUND", tokens::BACKGROUND),
    ("SURFACE", tokens::SURFACE),
    ("RAISED", tokens::RAISED),
    ("HOVER", tokens::HOVER),
    ("BORDER", tokens::BORDER),
    ("BORDER_STRONG", tokens::BORDER_STRONG),
    ("TEXT", tokens::TEXT),
    ("TEXT_MUTED", tokens::TEXT_MUTED),
    ("DANGER", tokens::DANGER),
    ("LIVE", tokens::LIVE),
    ("CONFLICT", tokens::CONFLICT),
    ("TERMINAL_SELECTION", tokens::TERMINAL_SELECTION),
];

const ANSI_NAMES: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright black",
    "Bright red",
    "Bright green",
    "Bright yellow",
    "Bright blue",
    "Bright magenta",
    "Bright cyan",
    "Bright white",
];

const FONT_SIZES: [(&str, Pixels); 5] = [
    ("FONT_SIZE_S", tokens::FONT_SIZE_S),
    ("FONT_SIZE_M", tokens::FONT_SIZE_M),
    ("FONT_SIZE_L", tokens::FONT_SIZE_L),
    ("FONT_SIZE_XL", tokens::FONT_SIZE_XL),
    ("FONT_SIZE_TERMINAL", tokens::FONT_SIZE_TERMINAL),
];

const SPACES: [(&str, Pixels); 5] = [
    ("SPACE_XS", tokens::SPACE_XS),
    ("SPACE_S", tokens::SPACE_S),
    ("SPACE_M", tokens::SPACE_M),
    ("SPACE_L", tokens::SPACE_L),
    ("SPACE_XL", tokens::SPACE_XL),
];

const RADII: [(&str, Pixels); 2] = [
    ("RADIUS_S", tokens::RADIUS_S),
    ("RADIUS_L", tokens::RADIUS_L),
];

/// Those that GPUI Kit does not bring along by itself come first.
const ICONS: [IconName; 13] = [
    IconName::Server,
    IconName::KeyRound,
    IconName::CodeXml,
    IconName::ArrowLeftRight,
    IconName::Lock,
    IconName::LayoutGrid,
    IconName::List,
    IconName::Power,
    IconName::Folder,
    IconName::Import,
    IconName::Search,
    IconName::Settings,
    IconName::Plus,
];

/// The names on the cards, in the rows and on the tiles. The second card and the
/// second row are selected.
const NAMES: [&str; 3] = [
    "atlas",
    "harbor",
    "a-host-with-a-name-that-does-not-fit-on-its-card-or-in-its-row",
];

const LIST_COLUMNS: [ListColumn; 2] = [
    ListColumn {
        title: "Name",
        share: 3.,
    },
    ListColumn {
        title: "Address",
        share: 2.,
    },
];

struct Gallery {
    /// Empty until they are measured.
    fixed_width_fonts: Vec<SharedString>,
    /// Empty, with a text and with chips.
    filters: [Entity<FilterField>; 3],
    /// Short, too long for its place and with a problem.
    paths: [Entity<PathBar>; 3],
    card_focus: [FocusHandle; NAMES.len()],
    row_focus: [FocusHandle; NAMES.len()],
    terminal_focus: [FocusHandle; NAMES.len()],
    terminal_scroll: ScrollHandle,
}

fn section(title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_M)
        .child(div().text_size(tokens::FONT_SIZE_XL).child(title))
}

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(tokens::SPACE_L)
}

fn color(name: &'static str, color: Color) -> Div {
    div()
        .w(px(152.))
        .flex()
        .flex_col()
        .gap(tokens::SPACE_XS)
        .text_size(tokens::FONT_SIZE_S)
        .child(
            div()
                .h(px(36.))
                .rounded(tokens::RADIUS_S)
                .border_1()
                .border_color(tokens::BORDER)
                .bg(Hsla::from(color)),
        )
        .child(name)
        .child(
            div()
                .text_color(tokens::TEXT_MUTED)
                .child(format!("#{:06X}", color.to_hex())),
        )
}

/// The colors of a theme in the order of [`ANSI_NAMES`], below text in its colors.
fn terminal_theme(colors: &TerminalColors) -> Div {
    let swatches = |colors: &[Color]| {
        let swatches = colors.iter().map(|&color| {
            div()
                .size(tokens::SPACE_XL)
                .rounded(tokens::RADIUS_S)
                .bg(Hsla::from(color))
        });
        div().flex().gap(tokens::SPACE_XS).children(swatches)
    };
    let (normal, bright) = colors.ansi.split_at(8);
    div()
        .p(tokens::SPACE_M)
        .flex()
        .flex_col()
        .gap(tokens::SPACE_S)
        .rounded(tokens::RADIUS_L)
        .border_1()
        .border_color(tokens::BORDER)
        .bg(Hsla::from(colors.background))
        .text_color(colors.foreground)
        .child(
            div()
                .flex()
                .items_center()
                .child(colors.name)
                .child(
                    div()
                        .ml(tokens::SPACE_S)
                        .px(tokens::SPACE_XS)
                        .bg(Hsla::from(colors.selection))
                        .child("selected"),
                )
                .child(
                    div()
                        .ml(tokens::SPACE_S)
                        .w(tokens::SPACE_S)
                        .h(tokens::FONT_SIZE_L)
                        .bg(Hsla::from(colors.cursor)),
                ),
        )
        .child(swatches(normal))
        .child(swatches(bright))
}

/// A frame like the views that components are placed in.
fn frame() -> Div {
    div()
        .w(px(480.))
        .p(tokens::SPACE_L)
        .rounded(tokens::RADIUS_L)
        .border_1()
        .border_color(tokens::BORDER)
        .bg(Hsla::from(tokens::SURFACE))
}

fn host_details(id: &'static str) -> DetailList {
    DetailList::new(id)
        .row("Address", "192.0.2.10")
        .row("Port", "22")
        .row(
            "Fingerprint",
            "SHA256:Il1O0oExampleExampleExampleExampleExample00",
        )
}

fn card(index: usize, focus: &FocusHandle) -> Card {
    let name = NAMES[index];
    Card::new(("card", index), name, focus)
        .selected(index == 1)
        .child(TruncatedText::new("name", name))
        .child(
            div()
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::TEXT_MUTED)
                .child(TruncatedText::new("address", "alice@192.0.2.10")),
        )
}

fn list_row(index: usize, focus: &FocusHandle) -> ListRow {
    let name = NAMES[index];
    ListRow::new(("row", index), name, focus, &LIST_COLUMNS)
        .selected(index == 1)
        .child(TruncatedText::new("name", name))
        .child(TruncatedText::new("address", "192.0.2.10"))
}

fn monitor_tile(id: &'static str, index: usize) -> MonitorTile {
    let picture = div()
        .size_full()
        .bg(Hsla::from(tokens::SURFACE))
        .text_color(tokens::TEXT_MUTED)
        .child("Picture");
    MonitorTile::new((id, index), NAMES[index], "Live for 2 h 14 min", picture)
}

fn terminal_row(index: usize, focus: &FocusHandle) -> TerminalRow {
    let state = ["Connected", "Waiting for your answer", "Reconnecting…"][index];
    TerminalRow::new(("terminal", index), NAMES[index], state, focus)
        .selected(index == 1)
        .live(index == 0)
        .needs_answer(index == 1)
        .production(index == 2)
}

fn filter(
    text: &str,
    chips: &[&'static str],
    window: &mut Window,
    cx: &mut App,
) -> Entity<FilterField> {
    cx.new(|cx| {
        let mut filter = FilterField::new("Filter hosts", window, cx);
        filter.set_text(text, window, cx);
        for chip in chips {
            filter.add_chip(*chip, cx);
        }
        filter
    })
}

fn path(path: &str, window: &mut Window, cx: &mut App) -> Entity<PathBar> {
    cx.new(|cx| {
        let mut bar = PathBar::new(window, cx);
        let parts = path.split('/').skip(1).map(|part| part.to_owned().into());
        let parts = [SharedString::from("/")].into_iter().chain(parts);
        bar.set_path(path.to_owned(), parts.collect(), cx);
        bar
    })
}

fn open_dialog(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .title("Trust this host?")
            .description("A question with details and two answers.")
            .child(host_details("dialog-details").terminal_font())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("dialog-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("dialog-confirm")
                            .label("Trust and connect")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal_font = cx.theme().mono_font_family.clone();
        let colors = COLORS.map(|(name, value)| color(name, value));
        let ansi = ANSI_NAMES
            .into_iter()
            .zip(tokens::ANSI)
            .map(|(name, value)| color(name, value));
        let themes = terminal_themes::ALL.map(terminal_theme);
        let fixed_width_fonts = self.fixed_width_fonts.iter().map(|family| {
            div()
                .font_family(family.clone())
                .text_size(tokens::FONT_SIZE_TERMINAL)
                .child(family.clone())
        });
        let font_sizes = FONT_SIZES.map(|(name, size)| {
            div()
                .text_size(size)
                .child(format!("{name}, {} px", f32::from(size)))
        });
        let weights = [
            ("Regular", FontWeight::NORMAL),
            ("Medium", FontWeight::MEDIUM),
            ("Semibold", FontWeight::SEMIBOLD),
        ]
        .map(|(name, weight)| {
            div()
                .font_weight(weight)
                .child(format!("Hanken Grotesk {name}"))
        });
        let terminal_text = || {
            div()
                .font_family(terminal_font.clone())
                .text_size(tokens::FONT_SIZE_TERMINAL)
        };
        let spaces = SPACES.map(|(name, size)| {
            row()
                .child(div().size(size).bg(Hsla::from(tokens::TEXT_MUTED)))
                .child(format!("{name}, {} px", f32::from(size)))
        });
        let radii = RADII.map(|(name, radius)| {
            div()
                .p(tokens::SPACE_M)
                .rounded(radius)
                .border_1()
                .border_color(tokens::BORDER_STRONG)
                .child(format!("{name}, {} px", f32::from(radius)))
        });

        let cards = self.card_focus.iter().enumerate();
        let cards = cards.map(|(index, focus)| div().w(px(200.)).child(card(index, focus)));
        let rows = self.row_focus.iter().enumerate();
        let rows = rows.map(|(index, focus)| list_row(index, focus));

        let terminals = self.terminal_focus.iter().enumerate();
        let terminals = terminals.map(|(index, focus)| terminal_row(index, focus));
        let tiles = (0..NAMES.len()).map(|index| monitor_tile("tile", index));
        let compact = (0..NAMES.len()).map(|index| monitor_tile("compact-tile", index).compact());
        let tiles = tiles
            .chain(compact)
            .map(|tile| div().w(px(240.)).child(tile));

        div().size_full().child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XL)
                .p(tokens::SPACE_XL)
                .child(section("Colors").child(row().children(colors)))
                .child(
                    section("Terminal colors")
                        .child(row().children(ansi))
                        .child(row().children(themes)),
                )
                .child(section("Font sizes").children(font_sizes))
                .child(
                    section("Fonts")
                        .child(row().children(weights))
                        .child(
                            row()
                                .child(terminal_text().child("JetBrains Mono"))
                                .child(terminal_text().font_weight(FontWeight::BOLD).child("Bold"))
                                .child(terminal_text().italic().child("Italic"))
                                .child(
                                    terminal_text()
                                        .font_weight(FontWeight::BOLD)
                                        .italic()
                                        .child("Bold italic"),
                                ),
                        )
                        .child(
                            div()
                                .text_color(tokens::TEXT_MUTED)
                                .child("Muted text explains."),
                        )
                        .child(
                            div()
                                .text_color(tokens::DANGER)
                                .child("An error stands out."),
                        ),
                )
                .child(section("Fonts with a fixed width").child(row().children(fixed_width_fonts)))
                .child(section("Spaces").children(spaces))
                .child(section("Radii").child(row().children(radii)))
                .child(
                    section("Icons")
                        .child(row().children(ICONS.map(|icon| Icon::new(icon).large()))),
                )
                .child(
                    section("Buttons").child(
                        row()
                            .child(Button::new("default").label("Default"))
                            .child(Button::new("primary").primary().label("Primary"))
                            .child(Button::new("small").small().label("Small"))
                            .child(
                                Button::new("small-primary")
                                    .small()
                                    .primary()
                                    .label("Small primary"),
                            ),
                    ),
                )
                .child(
                    section("Dialog").child(
                        row().child(
                            Button::new("open-dialog")
                                .label("Open dialog")
                                .on_click(|_, window, cx| open_dialog(window, cx)),
                        ),
                    ),
                )
                .child(
                    section("EmptyState").child(
                        row()
                            .child(frame().h(px(200.)).child(EmptyState::new(
                                "empty-state",
                                "No host selected",
                                "A hint says what to do.",
                            )))
                            .child(
                                frame().h(px(200.)).child(
                                    EmptyState::new(
                                        "empty-state-with-icon",
                                        "No host selected",
                                        "The same with an icon and an action.",
                                    )
                                    .icon(IconName::Server)
                                    .action(Button::new("empty-state-action").label("New host")),
                                ),
                            ),
                    ),
                )
                .child(
                    section("FilterField").child(
                        row().children(
                            self.filters
                                .clone()
                                .map(|filter| div().w(px(320.)).child(filter)),
                        ),
                    ),
                )
                .child(
                    section("PathBar")
                        .child("Click beside the parts to type a path.")
                        .child(row().children(
                            self.paths.clone().map(|path| div().w(px(320.)).child(path)),
                        )),
                )
                .child(
                    section("TagChip")
                        .child("Point at the second one, or press Tab to give it the keyboard.")
                        .child(
                            row()
                                .child(TagChip::new("tag", "prod"))
                                .child(
                                    TagChip::new("tag-to-click", "web")
                                        .tab_stop()
                                        .on_click(|_, _, _| {}),
                                )
                                .child(TagChip::new("tag-to-remove", "eu").on_remove(|_, _, _| {}))
                                .child(TagChip::new("long-tag", "a tag that is far too long")),
                        ),
                )
                .child(
                    section("TagRow").child(row().children([40., 80., 160., 320.].map(|width| {
                        let tags = ["production", "web", "eu", "db"].map(str::to_owned);
                        let chips = tags.iter().enumerate();
                        let chips =
                            chips.map(|(index, tag)| TagChip::new(("tag", index), tag.clone()));
                        let chips = chips.map(IntoElement::into_any_element);
                        div()
                            .id(("tag-row", width as usize))
                            .w(px(width))
                            .child(TagRow::new(&tags, chips))
                    }))),
                )
                .child(
                    section("LiveDot").child(row().child(LiveDot::new("live-dot")).child("atlas")),
                )
                .child(
                    section("ConflictMark").child(
                        row()
                            .child(ConflictMark::new("conflict-mark"))
                            .child("atlas"),
                    ),
                )
                .child(
                    section("ProductionMark").child(
                        row()
                            .child("atlas")
                            .child(ProductionMark::new("production-mark"))
                            .child("atlas")
                            .child(ProductionMark::new("short-production-mark").short()),
                    ),
                )
                .child(
                    section("DetailList").child(
                        row()
                            .child(frame().child(host_details("details")))
                            .child(
                                frame().child(
                                    host_details("details-in-terminal-font").terminal_font(),
                                ),
                            )
                            .child(frame().child(host_details("details-cut-off").truncated())),
                    ),
                )
                .child(
                    section("SectionHeading")
                        .child(SectionHeading::new("heading", "All hosts"))
                        .child(SectionHeading::new("nested-heading", "Homelab").nested()),
                )
                .child(
                    section("Card")
                        .child("Point at one, or press Tab to give it the keyboard.")
                        .child(row().id("cards").role(Role::ListBox).children(cards)),
                )
                .child(
                    section("ListHeader and ListRow")
                        .child("Point at one, or press Tab to give it the keyboard.")
                        .child(
                            frame()
                                .id("list")
                                .role(Role::ListBox)
                                .child(ListHeader::new(&LIST_COLUMNS))
                                .children(rows),
                        ),
                )
                .child(
                    section("TerminalList").child(
                        frame()
                            .w(px(200.))
                            .child(TerminalList::new(&self.terminal_scroll, terminals)),
                    ),
                )
                .child(
                    section("TransferRow").child(
                        frame().id("transfers").role(Role::List).children([
                            TransferRow::new(
                                "running",
                                IconName::ArrowRight,
                                "images",
                                "This computer → atlas",
                                "412 MB of 1.2 GB, 96 MB/s, 8 s left",
                            )
                            .progress(0.34)
                            .production(true)
                            .child(Button::new("cancel").label("Cancel").small()),
                            TransferRow::new(
                                "stopped",
                                IconName::ArrowRight,
                                "a-file-with-a-name-that-does-not-fit-beside-its-places.tar.zst",
                                "atlas → build-runner-eu-central",
                                "Stopped. The connection was lost.",
                            )
                            .problem(true)
                            .progress(0.7)
                            .child(Button::new("resume").label("Resume").small()),
                        ]),
                    ),
                )
                .child(
                    section("MonitorTile")
                        .child("Point at one, or press Tab to give it the keyboard.")
                        .child(row().id("tiles").role(Role::ListBox).children(tiles)),
                )
                .overflow_y_scrollbar(),
        )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_ui::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let filters = [
                    filter("", &[], window, cx),
                    filter("atlas", &[], window, cx),
                    filter(
                        "atlas",
                        &["prod", "a-tag-with-a-name-that-does-not-fit"],
                        window,
                        cx,
                    ),
                ];
                let paths = [
                    path("/etc/nginx", window, cx),
                    path(
                        "/srv/www/atlas.example/releases/2026-12-24/public/images",
                        window,
                        cx,
                    ),
                    path("/etc/nginz", window, cx),
                ];
                paths[2].update(cx, |path, cx| {
                    path.edit(window, cx);
                    path.set_problem("It does not exist.", cx);
                });
                let fonts = cx.global::<InstalledFonts>().fixed_width(cx);
                cx.new(|cx| {
                    cx.spawn(async move |gallery, cx| {
                        let fonts = fonts.await;
                        // The window may be closed by now.
                        gallery
                            .update(cx, |gallery: &mut Gallery, cx| {
                                gallery.fixed_width_fonts = fonts;
                                cx.notify();
                            })
                            .ok();
                    })
                    .detach();
                    Gallery {
                        fixed_width_fonts: Vec::new(),
                        filters,
                        paths,
                        card_focus: NAMES.map(|_| cx.focus_handle().tab_stop(true)),
                        row_focus: NAMES.map(|_| cx.focus_handle().tab_stop(true)),
                        terminal_focus: NAMES.map(|_| cx.focus_handle().tab_stop(true)),
                        terminal_scroll: ScrollHandle::new(),
                    }
                })
            })
            .detach();
            cx.activate(true);
        });
}
