use cryterm_ui::{TruncatedText, tokens};
use cryterm_vault::Contents;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, SharedString, Subscription, TestSupportExt,
    Window,
    component::{
        Sizable,
        button::Button,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    VaultState,
    risky_input::{BUILT_IN, Rule, check_pattern},
    vault_form::named_problem,
};

/// Lists what CryTerm asks about on production Hosts, and changes the user's own part
/// of it.
pub(crate) struct ProductionSettings {
    vault: Entity<VaultState>,
    pattern: Entity<InputState>,
    problem: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

impl ProductionSettings {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pattern = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Such as “git push * --force” or “deploy*”")
        });
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.subscribe_in(
                    &pattern,
                    window,
                    |settings, _, event, window, cx| match event {
                        InputEvent::PressEnter { .. } => settings.add(window, cx),
                        InputEvent::Change if settings.problem.take().is_some() => cx.notify(),
                        _ => {}
                    },
                ),
            ],
            vault,
            pattern,
            problem: None,
        }
    }

    fn own<'a>(&self, cx: &'a App) -> &'a [String] {
        let contents = self.vault.read(cx).contents();
        contents.map_or(&[], |contents| &contents.risky_patterns)
    }

    /// The window tells if this cannot be written.
    fn change(&self, change: impl FnOnce(&mut Vec<String>) + Send + 'static, cx: &mut App) {
        let change = move |contents: &mut Contents| change(&mut contents.risky_patterns);
        self.vault
            .update(cx, |vault, cx| vault.change(change, cx))
            .detach();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match check_pattern(&self.pattern.read(cx).value(), self.own(cx)) {
            Ok(pattern) => {
                self.change(|patterns| patterns.push(pattern), cx);
                self.pattern
                    .update(cx, |field, cx| field.set_value("", window, cx));
                self.problem = None;
            }
            Err(problem) => self.problem = Some(problem),
        }
        self.pattern.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }
}

impl Render for ProductionSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let built_in = BUILT_IN.iter().map(|(area, rules)| {
            let rules = rules.iter().map(Rule::text).collect::<Vec<_>>().join(" · ");
            div()
                .id(*area)
                .test_support()
                .role(Role::Label)
                .aria_label(format!("{area}: {rules}"))
                .flex()
                .gap(tokens::SPACE_M)
                .child(div().w(px(120.)).flex_shrink_0().child(*area))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(tokens::TEXT_MUTED)
                        .child(rules),
                )
        });
        let own = self.own(cx).iter().map(|pattern| {
            let to_remove = pattern.clone();
            div()
                .id(SharedString::from(pattern))
                .test_support()
                .flex()
                .items_center()
                .gap(tokens::SPACE_M)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(TruncatedText::new("pattern", pattern)),
                )
                .child(
                    Button::new("remove-pattern")
                        .small()
                        .label("Remove")
                        .accessibility_label(format!("Remove the pattern {pattern}"))
                        .on_click(cx.listener(move |settings, _, _, cx| {
                            let pattern = to_remove.clone();
                            settings
                                .change(move |patterns| patterns.retain(|it| *it != pattern), cx);
                        })),
                )
        });
        let own: Vec<_> = own.collect();
        div()
            .id("risky-patterns")
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .children(built_in)
            .children(own)
            .child(
                div()
                    .flex()
                    .gap(tokens::SPACE_S)
                    .child(
                        Input::new(&self.pattern)
                            .id("risky-pattern")
                            .aria_label("Another pattern")
                            .flex_1(),
                    )
                    .child(
                        Button::new("add-pattern")
                            .label("Add")
                            .on_click(cx.listener(|settings, _, window, cx| {
                                settings.add(window, cx);
                            })),
                    ),
            )
            .children(
                self.problem
                    .map(|text| named_problem("pattern-problem", text)),
            )
    }
}
