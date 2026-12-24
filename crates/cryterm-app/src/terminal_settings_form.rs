use cryterm_terminal::TerminalView;
use cryterm_ui::{InstalledFonts, TERMINAL_FONT, tokens};
use cryterm_vault::{
    Backspace, CursorShape, CursorStyle, FontSize, OwnTerminalSettings, TerminalFont,
    TerminalSettings, Theme,
};
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Pixels, Render, SharedString, Subscription,
    Task, TestSupportExt, Window,
    component::{
        checkbox::Checkbox,
        input::{InputEvent, InputState, NumberInput},
        radio::{Radio, RadioGroup},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    VaultState,
    panel_form::labelled,
    terminal_settings::{
        SAME_AS_IN_SETTINGS, THEMES, backspace_name, cursor_name, cursor_shape_name, font_name,
        font_size_name, for_terminal, theme_name,
    },
};

/// Whose Terminal Settings the form shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Those for all terminals, so that every value is there.
    Global,
    /// Those of a Host, where any value can be missing. Then the global one applies.
    Host,
}

/// Radio buttons for a value. At a Host, the first one is to have none of its own.
impl Scope {
    /// The value that the button at this index stands for.
    fn position(self, index: usize) -> Option<usize> {
        match self {
            Self::Global => Some(index),
            Self::Host => index.checked_sub(1),
        }
    }

    /// The button that stands for the value at this position.
    fn index(self, position: Option<usize>) -> Option<usize> {
        match self {
            Self::Global => position,
            Self::Host => Some(position.map_or(0, |position| position + 1)),
        }
    }
}

/// The user has chosen this value, and nothing else.
pub(crate) struct Chosen(pub OwnTerminalSettings);

/// Chooses Terminal Settings and shows at once what they look like. Whoever owns it
/// writes them.
pub(crate) struct TerminalSettingsForm {
    vault: Entity<VaultState>,
    scope: Scope,
    own: OwnTerminalSettings,
    /// What applies where `own` has nothing.
    global: TerminalSettings,
    preview: Entity<TerminalView>,
    theme: ChoiceMenu<Theme>,
    font: ChoiceMenu<TerminalFont>,
    font_size: Entity<InputState>,
    /// The installed fonts with a fixed width. Empty until they have been measured.
    families: Vec<SharedString>,
    /// Begins when the form is first shown, because it loads every font.
    measuring: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

/// A menu and what it contains, which it does not tell itself.
struct ChoiceMenu<T: Clone + PartialEq + 'static> {
    menu: Entity<SelectState<SearchableVec<Choice<T>>>>,
    choices: Vec<Choice<T>>,
}

#[derive(Clone, PartialEq)]
struct Choice<T> {
    /// `None` for the one that applies globally.
    value: Option<T>,
    title: SharedString,
}

impl<T: Clone + PartialEq> SearchableListItem for Choice<T> {
    type Value = Option<T>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

impl<T: Clone + PartialEq + 'static> ChoiceMenu<T> {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        let none = SearchableVec::new(Vec::new());
        Self {
            menu: cx.new(|cx| SelectState::new(none, None, window, cx).searchable(true)),
            choices: Vec::new(),
        }
    }

    /// Leaves the menu alone if nothing is new, because the user may be searching in it.
    fn show(
        &mut self,
        choices: Vec<Choice<T>>,
        chosen: &Option<T>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.menu.update(cx, |menu, cx| {
            let has_changed = self.choices != choices;
            if has_changed {
                menu.set_items(SearchableVec::new(choices.clone()), window, cx);
            }
            if has_changed || menu.selected_value() != Some(chosen) {
                menu.set_selected_value(chosen, window, cx);
            }
        });
        self.choices = choices;
    }
}

impl TerminalSettingsForm {
    pub fn new(
        vault: Entity<VaultState>,
        own: OwnTerminalSettings,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = ChoiceMenu::new(window, cx);
        let font = ChoiceMenu::new(window, cx);
        let font_size = cx.new(|cx| {
            InputState::new(window, cx)
                // Smaller ones as well, because they are how the others begin.
                .validate(|text, _| text.parse().is_ok_and(|size: u8| size <= FontSize::MAX))
                .step(1.)
                .min(FontSize::MIN.into())
                .max(FontSize::MAX.into())
        });
        let mut form = Self {
            _subscriptions: [
                cx.observe_in(&vault, window, |form, _, window, cx| {
                    form.refresh(window, cx);
                }),
                cx.subscribe_in(&theme.menu, window, |form, _, event, window, cx| {
                    if let SelectEvent::Confirm(Some(theme)) = event {
                        form.choose(|own| own.theme = *theme, window, cx);
                    }
                }),
                cx.subscribe_in(&font.menu, window, |form, _, event, window, cx| {
                    if let SelectEvent::Confirm(Some(font)) = event {
                        form.choose(|own| own.font = font.clone(), window, cx);
                    }
                }),
                cx.subscribe_in(&font_size, window, |form, field, event, window, cx| {
                    let typed = field.read(cx).value().parse().ok();
                    match (event, typed.and_then(FontSize::new)) {
                        // Without a size of its own, the field only shows the global one.
                        (InputEvent::Change, Some(typed)) if form.own.font_size.is_some() => {
                            form.choose(|own| own.font_size = Some(typed), window, cx);
                        }
                        (InputEvent::Blur, None) => form.show_font_size(window, cx),
                        _ => {}
                    }
                }),
            ],
            vault,
            scope,
            own,
            global: TerminalSettings::default(),
            preview: cx.new(|cx| TerminalView::preview(SAMPLE, window, cx)),
            theme,
            font,
            font_size,
            families: Vec::new(),
            measuring: None,
        };
        form.refresh(window, cx);
        form.show_font_size(window, cx);
        form
    }

    fn measure_fonts(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let measured = cx.global::<InstalledFonts>().fixed_width(cx);
        cx.spawn_in(window, async move |form, cx| {
            let families = measured.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.families = families;
                form.refresh(window, cx);
            });
        })
    }

    pub fn chosen(&self) -> &OwnTerminalSettings {
        &self.own
    }

    /// Shows these instead, for example because another device has changed them.
    pub fn show(&mut self, own: OwnTerminalSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.own != own {
            self.own = own;
            self.refresh(window, cx);
            self.show_font_size(window, cx);
        }
    }

    fn choose(
        &mut self,
        set: impl Fn(&mut OwnTerminalSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut own = self.own.clone();
        set(&mut own);
        if own == self.own {
            return;
        }
        self.own = own;
        let mut chosen = OwnTerminalSettings::default();
        set(&mut chosen);
        cx.emit(Chosen(chosen));
        self.refresh(window, cx);
    }

    fn settings(&self) -> TerminalSettings {
        self.own.over(&self.global)
    }

    /// Brings the preview and the menus up to date.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // While the Vault is locked, everything stays as it is.
        if let Some(contents) = self.vault.read(cx).contents() {
            self.global = contents.terminal.clone();
        }
        let settings = for_terminal(&self.settings(), cx);
        self.preview
            .update(cx, |preview, cx| preview.set_settings(settings, cx));
        let themes = THEMES.map(|theme| (theme, theme_name(theme).into()));
        let themes = self.choices(themes, theme_name(self.global.theme));
        self.theme.show(themes, &self.own.theme, window, cx);
        let fonts = self.choices(self.fonts(cx), &font_title(&self.global.font, cx));
        self.font.show(fonts, &self.own.font, window, cx);
        cx.notify();
    }

    /// CryTerm's own font first, then the one that is chosen if it cannot be chosen
    /// here, because it is not installed.
    fn fonts(&self, cx: &App) -> Vec<(TerminalFont, SharedString)> {
        let installed = self.families.iter().filter(|name| *name != TERMINAL_FONT);
        let installed = installed.map(|name| TerminalFont::Installed(name.to_string()));
        let mut fonts = vec![TerminalFont::JetBrainsMono];
        fonts.extend(installed);
        if let Some(chosen) = &self.own.font
            && !fonts.contains(chosen)
        {
            fonts.insert(1, chosen.clone());
        }
        let fonts = fonts.into_iter().map(|font| {
            let title = font_title(&font, cx);
            (font, title.into())
        });
        fonts.collect()
    }

    /// At a Host, the first one is to have none, and tells which `global` applies then.
    fn choices<T>(
        &self,
        values: impl IntoIterator<Item = (T, SharedString)>,
        global: &str,
    ) -> Vec<Choice<T>> {
        let none = (self.scope == Scope::Host).then(|| Choice {
            value: None,
            title: same_as_global(global).into(),
        });
        let values = values.into_iter().map(|(value, title)| Choice {
            value: Some(value),
            title,
        });
        none.into_iter().chain(values).collect()
    }

    fn show_font_size(&self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.settings().font_size.get().to_string();
        self.font_size
            .update(cx, |field, cx| field.set_value(size, window, cx));
    }

    fn font_size_choice(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let own = self.own.font_size;
        let choice = (self.scope == Scope::Host).then(|| {
            RadioGroup::vertical("font-size-choice")
                .child(
                    Radio::new("global-font-size")
                        .label(same_as_global(&font_size_name(self.global.font_size))),
                )
                .child(Radio::new("own-font-size").label("Own size"))
                .selected_index(Some(own.is_some().into()))
                .on_change(cx.listener(|form, index, window, cx| {
                    let size = (*index == 1).then_some(form.settings().font_size);
                    form.choose(|own| own.font_size = size, window, cx);
                    form.show_font_size(window, cx);
                }))
        });
        let field =
            own.is_some().then(|| {
                div().id("font-size").test_support().w(FIELD_WIDTH).child(
                    NumberInput::new(&self.font_size).accessibility_label("Font size in pixels"),
                )
            });
        labelled("Font size", div().children(choice)).children(field)
    }

    fn cursor_choice(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const SHAPES: [CursorShape; 3] =
            [CursorShape::Block, CursorShape::Bar, CursorShape::Underline];
        let scope = self.scope;
        let own = self.own.cursor;
        let shapes = SHAPES.map(|shape| cursor_shape_name(shape).to_owned());
        let choice = self.radio_group("cursor", shapes, &cursor_name(self.global.cursor));
        let chosen = own.and_then(|own| SHAPES.iter().position(|shape| *shape == own.shape));
        let choice = choice
            .selected_index(scope.index(chosen))
            .on_change(cx.listener(move |form, index: &usize, window, cx| {
                let index = scope.position(*index);
                let blinks = form.settings().cursor.blinks;
                let cursor = index.map(|index| CursorStyle {
                    shape: SHAPES[index],
                    blinks,
                });
                form.choose(|own| own.cursor = cursor, window, cx);
            }));
        let blinking = own.map(|own| {
            Checkbox::new("blinking")
                .label("Blinking")
                .checked(own.blinks)
                .on_change(cx.listener(move |form, blinks, window, cx| {
                    let cursor = CursorStyle {
                        blinks: *blinks,
                        ..own
                    };
                    form.choose(|own| own.cursor = Some(cursor), window, cx);
                }))
        });
        labelled("Cursor", choice).children(blinking)
    }

    fn backspace_choice(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const KINDS: [Backspace; 2] = [Backspace::Delete, Backspace::ControlH];
        let scope = self.scope;
        let kinds = KINDS.map(|kind| backspace_name(kind).to_owned());
        let choice = self.radio_group("backspace", kinds, backspace_name(self.global.backspace));
        let chosen = self.own.backspace;
        let chosen = chosen.and_then(|own| KINDS.iter().position(|kind| *kind == own));
        let choice = choice
            .selected_index(scope.index(chosen))
            .on_change(cx.listener(move |form, index: &usize, window, cx| {
                let index = scope.position(*index);
                form.choose(|own| own.backspace = index.map(|it| KINDS[it]), window, cx);
            }));
        labelled("Backspace sends", choice).child(
            div()
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::TEXT_MUTED)
                .child(
                    "Open sessions send the new character at once, but the host gets to know it \
                     only with the next connection.",
                ),
        )
    }

    /// At a Host, the first one is to have no value of its own.
    fn radio_group<const N: usize>(
        &self,
        id: &'static str,
        names: [String; N],
        global: &str,
    ) -> RadioGroup {
        let same =
            (self.scope == Scope::Host).then(|| Radio::new("same").label(same_as_global(global)));
        let radios = names
            .into_iter()
            .map(|name| Radio::new(SharedString::from(name.clone())).label(name));
        let radios = same.into_iter().chain(radios);
        radios.fold(RadioGroup::vertical(id), RadioGroup::child)
    }
}

fn same_as_global(name: &str) -> String {
    format!("{SAME_AS_IN_SETTINGS} ({name})")
}

fn font_title(font: &TerminalFont, cx: &App) -> String {
    let name = font_name(font);
    match cx.global::<InstalledFonts>().has(name) {
        true => name.to_owned(),
        false => format!("{name} (not installed on this device)"),
    }
}

const FIELD_WIDTH: Pixels = px(120.);
const PREVIEW_HEIGHT: Pixels = px(200.);

/// Fits into 40 columns, and ends like a prompt that waits for input.
const SAMPLE: &str = concat!(
    "\x1b[1;32mdana@atlas\x1b[m:\x1b[1;34m~/site\x1b[m$ ls -l\r\n",
    "drwxr-xr-x 2 dana 4096 \x1b[1;34massets\x1b[m\r\n",
    "-rwxr-xr-x 1 dana  812 \x1b[1;32mdeploy.sh\x1b[m\r\n",
    "-rw-r--r-- 1 dana 5120 \x02index.html\x03\r\n",
    "lrwxrwxrwx 1 dana   14 \x1b[1;36mlogs\x1b[m -> /var/log\r\n",
    "\x1b[40m   \x1b[41m   \x1b[42m   \x1b[43m   \x1b[44m   \x1b[45m   \x1b[46m   \x1b[47m   \x1b[m\r\n",
    "\x1b[100m   \x1b[101m   \x1b[102m   \x1b[103m   \x1b[104m   \x1b[105m   \x1b[106m   \x1b[107m   \x1b[m\r\n",
    "\x1b[1;32mdana@atlas\x1b[m:\x1b[1;34m~/site\x1b[m$ ",
);

impl EventEmitter<Chosen> for TerminalSettingsForm {}

impl Render for TerminalSettingsForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.measuring.is_none() {
            self.measuring = Some(self.measure_fonts(window, cx));
        }
        let preview = div()
            .h(PREVIEW_HEIGHT)
            .border_1()
            .border_color(tokens::BORDER)
            .child(self.preview.clone());
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(preview)
            .child(labelled(
                "Theme",
                Select::new(&self.theme.menu)
                    .id("choose-theme")
                    .accessibility_label("Theme")
                    .search_placeholder("Search"),
            ))
            .child(labelled(
                "Font",
                Select::new(&self.font.menu)
                    .id("choose-font")
                    .accessibility_label("Font")
                    .search_placeholder("Search"),
            ))
            .child(self.font_size_choice(cx))
            .child(self.cursor_choice(cx))
            .child(self.backspace_choice(cx))
    }
}
