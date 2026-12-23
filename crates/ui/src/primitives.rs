use crate::assets::{CheckpointIcon, CheckpointIllustration, illustration};
use crate::tokens::CheckpointThemeTokens;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, ThemeStyled as _, h_flex,
    tooltip::Tooltip, v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement,
    Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, StyleRefinement,
    Styled, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};
use std::rc::Rc;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Corner rounding tiers mapped to the active GPUI Kit theme radius.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoundedTier {
    None,
    Small,
    #[default]
    Medium,
    Large,
    Full,
}

impl RoundedTier {
    fn resolve(self, cx: &App) -> Pixels {
        let base = cx.theme().radius;
        match self {
            Self::None => px(0.),
            Self::Small => base * 0.5,
            Self::Medium => base,
            Self::Large => base * 1.5,
            Self::Full => cx.theme().radius_full(),
        }
    }
}

/// Accessible, keyboard-focusable interactive row primitive.
///
/// Uses a keyed `FocusHandle` with `tab_stop(true)` (when enabled) and chains
/// `.id(id).test_support().track_focus(&fh)` + `.on_click(...)` without a custom
/// `key_context`, so GPUI natively activates `on_click` on keyboard Enter/Space
/// release and `TestWindowExt::click` works reliably.
#[derive(IntoElement)]
pub struct ActionRow {
    id: ElementId,
    selected: bool,
    disabled: bool,
    rounded_tier: RoundedTier,
    aria_label: Option<SharedString>,
    aria_expanded: Option<bool>,
    role: Role,
    on_click: Option<ClickHandler>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl ActionRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            selected: false,
            disabled: false,
            rounded_tier: RoundedTier::default(),
            aria_label: None,
            aria_expanded: None,
            role: Role::Button,
            on_click: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn rounded_tier(mut self, tier: RoundedTier) -> Self {
        self.rounded_tier = tier;
        self
    }

    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    pub fn aria_expanded(mut self, expanded: bool) -> Self {
        self.aria_expanded = Some(expanded);
        self
    }

    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl Styled for ActionRow {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ActionRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ActionRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus_state = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
        let focus_handle = focus_state.read(cx).clone();
        let is_focused = focus_handle.is_focused(window);
        let focus_visible = is_focused && window.last_input_was_keyboard();

        let tokens = CheckpointThemeTokens::global(cx);
        let radius = self.rounded_tier.resolve(cx);
        let hover_bg = if self.selected {
            tokens.selected_option_bg
        } else {
            cx.theme().list_hover
        };

        let on_click = (!self.disabled).then_some(self.on_click).flatten();

        div()
            .id(self.id)
            .test_support()
            .role(self.role)
            .when_some(self.aria_label, |el, label| el.aria_label(label))
            .when_some(self.aria_expanded, |el, expanded| {
                el.aria_expanded(expanded)
            })
            .when(self.selected, |el| el.aria_selected(true))
            .when(!self.disabled || is_focused, |el| {
                el.track_focus(&focus_handle.tab_stop(!self.disabled))
            })
            .rounded(radius)
            .when(!self.disabled, |el| {
                el.when(self.selected, |el| el.bg(tokens.selected_option_bg))
                    .hover(move |s| s.bg(hover_bg))
            })
            .when(self.disabled, |el| el.opacity(0.55).cursor_default())
            .refine_style(&self.style)
            .when(focus_visible && !self.disabled, |el| {
                el.focus_ring_style(window, cx)
            })
            .when_some(on_click, |el, handler| {
                el.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .children(self.children)
    }
}

/// Compact pill chip displaying an inline citation such as `[S1] 讲义.pdf · P12 ↗`.
#[derive(IntoElement)]
pub struct CitationChip {
    id: ElementId,
    label: SharedString,
    source_name: SharedString,
    location: SharedString,
    quote: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl CitationChip {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        source_name: impl Into<SharedString>,
        location: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            source_name: source_name.into(),
            location: location.into(),
            quote: None,
            on_click: None,
        }
    }

    pub fn quote(mut self, quote: impl Into<SharedString>) -> Self {
        let q: SharedString = quote.into();
        if !q.trim().is_empty() {
            self.quote = Some(q);
        }
        self
    }

    pub fn maybe_quote(self, quote: Option<impl Into<SharedString>>) -> Self {
        if let Some(q) = quote {
            return self.quote(q);
        }
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for CitationChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = CheckpointThemeTokens::global(cx);
        let focus_state = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
        let focus_handle = focus_state.read(cx).clone();
        let focus_visible = focus_handle.is_focused(window) && window.last_input_was_keyboard();

        let summary = if self.location.trim().is_empty() {
            self.source_name.clone()
        } else {
            SharedString::from(format!("{} · {}", self.source_name, self.location))
        };

        let tooltip_text: SharedString = match self.quote.as_deref().map(str::trim) {
            Some(q) if !q.is_empty() => {
                let excerpt = truncate_chars(q, 140);
                format!("[{}] {}\n“{}”", self.label, summary, excerpt).into()
            }
            _ => format!("[{}] {}", self.label, summary).into(),
        };

        let aria = format!("引用 {}：{}", self.label, summary);
        let hover_bg = tokens.citation_highlight_bg;
        let hover_border = tokens.citation_highlight_border;
        let interactive = self.on_click.is_some();

        h_flex()
            .id(self.id)
            .test_support()
            .role(Role::Button)
            .aria_label(aria)
            .when(interactive, |el| {
                el.track_focus(&focus_handle.tab_stop(true))
                    .cursor_pointer()
            })
            .items_center()
            .gap_1()
            .px_2()
            .py(px(2.))
            .max_w(px(260.))
            .rounded_full_style(cx)
            .bg(tokens.citation_bg)
            .border_1()
            .border_color(tokens.citation_border)
            .text_xs()
            .text_color(tokens.cobalt_text)
            .when(interactive, |el| {
                el.hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .when(focus_visible, |el| el.focus_ring_style(window, cx))
            })
            .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
            .when_some(self.on_click, |el, handler| {
                el.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .child(
                Icon::new(CheckpointIcon::CitationPin)
                    .xsmall()
                    .text_color(tokens.cobalt_text),
            )
            .child(
                div()
                    .font_semibold()
                    .flex_shrink_0()
                    .child(format!("[{}]", self.label)),
            )
            .child(div().truncate().child(summary))
            .child(div().flex_shrink_0().opacity(0.8).child("↗"))
    }
}

/// Friendly minimalist empty-state view with bespoke line-art SVG illustration.
#[derive(IntoElement)]
pub struct EmptyStateView {
    kind: CheckpointIllustration,
    title: SharedString,
    subtitle: SharedString,
    action: Option<AnyElement>,
    compact: bool,
}

impl EmptyStateView {
    pub fn new(
        kind: CheckpointIllustration,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            subtitle: subtitle.into(),
            action: None,
            compact: false,
        }
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }
}

impl RenderOnce for EmptyStateView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = CheckpointThemeTokens::global(cx);
        let theme = cx.theme();
        let (w, h) = if self.compact {
            (px(96.), px(76.))
        } else {
            (px(120.), px(96.))
        };

        v_flex()
            .w_full()
            .items_center()
            .justify_center()
            .text_center()
            .gap_3()
            .px_6()
            .when(self.compact, |el| el.py_6())
            .when(!self.compact, |el| el.py_12())
            .child(
                illustration(self.kind)
                    .w(w)
                    .h(h)
                    .text_color(tokens.cobalt_text.alpha(0.75)),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .max_w(px(360.))
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(self.title),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(self.subtitle),
                    ),
            )
            .when_some(self.action, |el, action| {
                el.child(div().pt_1().child(action))
            })
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
