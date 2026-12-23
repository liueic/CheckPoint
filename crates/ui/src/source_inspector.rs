use crate::assets::{CheckpointIcon, CheckpointIllustration};
use crate::primitives::EmptyStateView;
use crate::tokens::CheckpointThemeTokens;
use checkpoint_core::{LocalStore, SourceChunk, SourceLocationRef, StudySource};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{ContextMenuExt as _, PopupMenuItem},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    App, Context, EventEmitter, InteractiveElement as _, IntoElement, ListAlignment, ListState,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use std::path::PathBuf;

/// Target location in a study source to inspect and highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInspectorTarget {
    pub source_id: String,
    pub chunk_id: String,
    pub source_name: String,
    pub location: String,
    pub quote: Option<String>,
}

impl From<SourceLocationRef> for SourceInspectorTarget {
    fn from(value: SourceLocationRef) -> Self {
        Self {
            source_id: value.source_id,
            chunk_id: value.chunk_id,
            source_name: value.source_name,
            location: value.location,
            quote: value.quote,
        }
    }
}

impl From<&SourceLocationRef> for SourceInspectorTarget {
    fn from(value: &SourceLocationRef) -> Self {
        Self {
            source_id: value.source_id.clone(),
            chunk_id: value.chunk_id.clone(),
            source_name: value.source_name.clone(),
            location: value.location.clone(),
            quote: value.quote.clone(),
        }
    }
}

impl From<SourceInspectorTarget> for SourceLocationRef {
    fn from(value: SourceInspectorTarget) -> Self {
        Self {
            source_id: value.source_id,
            chunk_id: value.chunk_id,
            source_name: value.source_name,
            location: value.location,
            quote: value.quote,
        }
    }
}

impl From<&SourceInspectorTarget> for SourceLocationRef {
    fn from(value: &SourceInspectorTarget) -> Self {
        Self {
            source_id: value.source_id.clone(),
            chunk_id: value.chunk_id.clone(),
            source_name: value.source_name.clone(),
            location: value.location.clone(),
            quote: value.quote.clone(),
        }
    }
}

/// Actions emitted from [`SourceInspectorView`] for the host workspace to handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceInspectorEvent {
    AskAi(SourceInspectorTarget),
    GenerateQuiz(SourceInspectorTarget),
    RevealInFinder(PathBuf),
}

/// Virtualized variable-height full-text source reader with citation highlight & reveal scrolling.
pub struct SourceInspectorView {
    store: Option<LocalStore>,
    workspace_id: Option<String>,
    source: Option<StudySource>,
    original_file_path: Option<PathBuf>,
    highlighted_chunk_id: Option<String>,
    highlight_quote: Option<String>,
    loading: bool,
    error: Option<String>,
    list_state: ListState,
    load_generation: u64,
    _load_task: Option<Task<()>>,
}

impl EventEmitter<SourceInspectorEvent> for SourceInspectorView {}

impl SourceInspectorView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            store: None,
            workspace_id: None,
            source: None,
            original_file_path: None,
            highlighted_chunk_id: None,
            highlight_quote: None,
            loading: false,
            error: None,
            list_state: ListState::new(0, ListAlignment::Top, px(240.)),
            load_generation: 0,
            _load_task: None,
        }
    }

    pub fn active_source_id(&self) -> Option<&str> {
        self.source.as_ref().map(|s| s.meta.id.as_str())
    }

    pub fn highlighted_chunk_id(&self) -> Option<&str> {
        self.highlighted_chunk_id.as_deref()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self._load_task = None;
        self.source = None;
        self.original_file_path = None;
        self.highlighted_chunk_id = None;
        self.highlight_quote = None;
        self.loading = false;
        self.error = None;
        self.list_state.reset(0);
        cx.notify();
    }

    /// Loads `target.source_id` on a background thread, highlights `target.chunk_id`, and scrolls
    /// directly to reveal the matching chunk.
    pub fn open_target(
        &mut self,
        store: LocalStore,
        ws_id: String,
        target: SourceInspectorTarget,
        cx: &mut Context<Self>,
    ) {
        self.store = Some(store.clone());
        self.highlighted_chunk_id = Some(target.chunk_id.clone());
        self.highlight_quote = target.quote.clone();
        self.error = None;

        let already_loaded = self.workspace_id.as_deref() == Some(ws_id.as_str())
            && self
                .source
                .as_ref()
                .is_some_and(|src| src.meta.id == target.source_id);

        if already_loaded {
            self.loading = false;
            if let Some(src) = &self.source
                && let Some(ix) = find_chunk_index(&src.chunks, &target.chunk_id, &target.location)
            {
                self.list_state.scroll_to_reveal_item(ix);
            }
            cx.notify();
            return;
        }

        self.workspace_id = Some(ws_id.clone());
        self.load_source_async(
            store,
            ws_id,
            target.source_id,
            Some((target.chunk_id, target.location)),
            cx,
        );
    }

    /// Loads the full study source from the top with no highlighted chunk.
    pub fn open_source(
        &mut self,
        store: LocalStore,
        ws_id: String,
        source_id: String,
        cx: &mut Context<Self>,
    ) {
        self.store = Some(store.clone());
        self.highlighted_chunk_id = None;
        self.highlight_quote = None;
        self.error = None;

        let already_loaded = self.workspace_id.as_deref() == Some(ws_id.as_str())
            && self
                .source
                .as_ref()
                .is_some_and(|src| src.meta.id == source_id);

        if already_loaded {
            self.loading = false;
            if let Some(src) = &self.source
                && !src.chunks.is_empty()
            {
                self.list_state.scroll_to_reveal_item(0);
            }
            cx.notify();
            return;
        }

        self.workspace_id = Some(ws_id.clone());
        self.load_source_async(store, ws_id, source_id, None, cx);
    }

    fn load_source_async(
        &mut self,
        store: LocalStore,
        ws_id: String,
        source_id: String,
        reveal_target: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.loading = true;
        self.source = None;
        self.original_file_path = None;
        self.list_state.reset(0);
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let source = store.load_source(&ws_id, &source_id)?;
                    let orig_path = resolve_original_file_path(&store, &ws_id, &source);
                    anyhow::Ok((source, orig_path))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.load_generation != generation {
                    return;
                }
                view.loading = false;
                match loaded {
                    Ok((source, orig_path)) => {
                        let count = source.chunks.len();
                        let target_ix = reveal_target
                            .as_ref()
                            .and_then(|(cid, loc)| find_chunk_index(&source.chunks, cid, loc));
                        view.source = Some(source);
                        view.original_file_path = orig_path;
                        view.error = None;
                        view.list_state.reset(count);
                        if let Some(ix) = target_ix {
                            view.list_state.scroll_to_reveal_item(ix);
                        }
                    }
                    Err(err) => {
                        view.source = None;
                        view.original_file_path = None;
                        view.error = Some(err.to_string());
                        view.list_state.reset(0);
                    }
                }
                cx.notify();
            });
        });

        self._load_task = Some(task);
    }

    fn emit_ask_ai(&mut self, target: SourceInspectorTarget, cx: &mut Context<Self>) {
        cx.emit(SourceInspectorEvent::AskAi(target));
    }

    fn emit_generate_quiz(&mut self, target: SourceInspectorTarget, cx: &mut Context<Self>) {
        cx.emit(SourceInspectorEvent::GenerateQuiz(target));
    }

    fn emit_reveal_in_finder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.emit(SourceInspectorEvent::RevealInFinder(path));
    }
}

impl Render for SourceInspectorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);

        if self.loading {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .bg(theme.background)
                .child(Spinner::new().large())
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("正在加载资料原文…"),
                )
                .into_any_element();
        }

        if let Some(err) = self.error.clone() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .child(EmptyStateView::new(
                    CheckpointIllustration::EmptySources,
                    "无法加载资料原文",
                    err,
                ))
                .into_any_element();
        }

        let Some(source) = self.source.as_ref() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .child(EmptyStateView::new(
                    CheckpointIllustration::EmptySources,
                    "选择资料或点击引用以溯源阅读",
                    "点击 AI 回复或解析中的 [S1] 引用芯片，将自动滚动并高亮命中段落。",
                ))
                .into_any_element();
        };

        let source_icon = CheckpointIcon::for_source_kind(source.meta.kind);
        let source_title: SharedString = source.meta.name.clone().into();
        let kind_label = source.meta.kind.label();
        let chunk_count = source.chunks.len();
        let char_count = source.meta.char_count;
        let orig_path = self.original_file_path.clone();

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2p5()
                    .child(
                        Icon::new(source_icon)
                            .size_4()
                            .text_color(tokens.cobalt_text),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(source_title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "{kind_label} · {chunk_count} 个片段 · {char_count} 字"
                                    )),
                            ),
                    ),
            )
            .when_some(orig_path, |el, path| {
                let entity = cx.entity().downgrade();
                el.child(
                    Button::new("src-inspector-reveal-finder")
                        .ghost()
                        .xsmall()
                        .icon(LucideIcon::FolderOpen)
                        .label("在访达中打开")
                        .on_click(move |_, _, cx| {
                            let path = path.clone();
                            let _ = entity.update(cx, |view, cx| {
                                view.emit_reveal_in_finder(path, cx);
                            });
                        }),
                )
            });

        if chunk_count == 0 {
            return v_flex()
                .size_full()
                .bg(theme.background)
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(EmptyStateView::new(
                            CheckpointIllustration::EmptySources,
                            "该资料没有可阅读文本片段",
                            "可能为纯图片扫描件或空文档。",
                        )),
                )
                .into_any_element();
        }

        let entity_weak = cx.entity().downgrade();
        let list_view = list(self.list_state.clone(), move |ix, _window, cx: &mut App| {
            let Some(entity) = entity_weak.upgrade() else {
                return div().into_any_element();
            };

            let (chunk, is_highlighted, highlight_quote) = {
                let view = entity.read(cx);
                let Some(src) = view.source.as_ref() else {
                    return div().into_any_element();
                };
                let Some(chunk) = src.chunks.get(ix) else {
                    return div().into_any_element();
                };
                let is_hi = view
                    .highlighted_chunk_id
                    .as_deref()
                    .is_some_and(|cid| cid == chunk.id);
                let quote = if is_hi {
                    view.highlight_quote.clone()
                } else {
                    None
                };
                (chunk.clone(), is_hi, quote)
            };

            render_chunk_row(
                ix,
                chunk,
                is_highlighted,
                highlight_quote,
                entity_weak.clone(),
                cx,
            )
            .into_any_element()
        })
        .flex_1()
        .w_full()
        .py_2();

        v_flex()
            .size_full()
            .bg(theme.background)
            .child(header)
            .child(list_view)
            .into_any_element()
    }
}

fn render_chunk_row(
    ix: usize,
    chunk: SourceChunk,
    is_highlighted: bool,
    highlight_quote: Option<String>,
    entity: gpui_kit::WeakEntity<SourceInspectorView>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let tokens = CheckpointThemeTokens::global(cx);

    let target = SourceInspectorTarget {
        source_id: chunk.source_id.clone(),
        chunk_id: chunk.id.clone(),
        source_name: chunk.source_name.clone(),
        location: chunk.location.clone(),
        quote: highlight_quote.clone(),
    };

    let ask_target = target.clone();
    let quiz_target = target.clone();
    let menu_ask_target = target.clone();
    let menu_quiz_target = target;

    let entity_ask = entity.clone();
    let entity_quiz = entity.clone();
    let entity_menu = entity;

    let card_id = SharedString::from(format!("src-chunk-{}", chunk.id));
    let ask_btn_id = SharedString::from(format!("src-chunk-ask-{}", chunk.id));
    let quiz_btn_id = SharedString::from(format!("src-chunk-quiz-{}", chunk.id));

    let chunk_badge = if chunk.location.trim().is_empty() {
        format!("片段 #{}", ix + 1)
    } else {
        format!("#{} · {}", ix + 1, chunk.location)
    };

    let card = v_flex()
        .id(card_id)
        .w_full()
        .gap_2()
        .px_3p5()
        .py_3()
        .rounded(theme.radius)
        .border_1()
        .when(is_highlighted, |el| {
            el.bg(tokens.citation_highlight_bg)
                .border_l(px(3.))
                .border_color(tokens.citation_highlight_border)
        })
        .when(!is_highlighted, |el| {
            el.bg(theme.background)
                .border_color(theme.border)
                .hover(|s| s.bg(tokens.subtle_surface))
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded(theme.radius * 0.5)
                                .bg(if is_highlighted {
                                    tokens.citation_bg
                                } else {
                                    theme.secondary
                                })
                                .text_xs()
                                .font_medium()
                                .text_color(if is_highlighted {
                                    tokens.cobalt_text
                                } else {
                                    theme.muted_foreground
                                })
                                .child(chunk_badge),
                        )
                        .when(is_highlighted, |el| {
                            el.child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(tokens.cobalt_text)
                                    .child(
                                        Icon::new(CheckpointIcon::SourceHighlight)
                                            .xsmall()
                                            .text_color(tokens.cobalt_text),
                                    )
                                    .child("命中出处"),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .child(
                            Button::new(ask_btn_id)
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::MessageSquare)
                                .label("问 AI")
                                .on_click(move |_, _, cx| {
                                    let t = ask_target.clone();
                                    let _ = entity_ask.update(cx, |view, cx| {
                                        view.emit_ask_ai(t, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new(quiz_btn_id)
                                .ghost()
                                .xsmall()
                                .icon(CheckpointIcon::QuizSpark)
                                .label("基于此段出题")
                                .on_click(move |_, _, cx| {
                                    let t = quiz_target.clone();
                                    let _ = entity_quiz.update(cx, |view, cx| {
                                        view.emit_generate_quiz(t, cx);
                                    });
                                }),
                        ),
                ),
        )
        .when_some(
            highlight_quote.filter(|q| !q.trim().is_empty()),
            |el, quote| {
                el.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_1p5()
                        .rounded(theme.radius * 0.5)
                        .bg(tokens.citation_bg)
                        .border_l_2()
                        .border_color(tokens.citation_highlight_border)
                        .text_xs()
                        .text_color(tokens.cobalt_text)
                        .child(format!("引文摘录：“{}”", quote.trim())),
                )
            },
        )
        .child(
            div()
                .w_full()
                .text_sm()
                .line_height(gpui_kit::relative(1.6))
                .text_color(theme.foreground)
                .child(chunk.text),
        )
        .context_menu(move |menu, _window, _cx| {
            let ask_t = menu_ask_target.clone();
            let quiz_t = menu_quiz_target.clone();
            let e_ask = entity_menu.clone();
            let e_quiz = entity_menu.clone();

            menu.item(
                PopupMenuItem::new("问 AI（围绕此段）")
                    .icon(LucideIcon::MessageSquare)
                    .on_click(move |_, _, cx| {
                        let t = ask_t.clone();
                        let _ = e_ask.update(cx, |view, cx| view.emit_ask_ai(t, cx));
                    }),
            )
            .item(
                PopupMenuItem::new("基于此段出题")
                    .icon(CheckpointIcon::QuizSpark)
                    .on_click(move |_, _, cx| {
                        let t = quiz_t.clone();
                        let _ = e_quiz.update(cx, |view, cx| view.emit_generate_quiz(t, cx));
                    }),
            )
        });

    div().w_full().px_4().py_1p5().child(card)
}

fn find_chunk_index(chunks: &[SourceChunk], chunk_id: &str, location: &str) -> Option<usize> {
    if !chunk_id.is_empty()
        && let Some(ix) = chunks.iter().position(|c| c.id == chunk_id)
    {
        return Some(ix);
    }
    if !location.trim().is_empty()
        && let Some(ix) = chunks
            .iter()
            .position(|c| c.location.trim() == location.trim())
    {
        return Some(ix);
    }
    None
}

fn resolve_original_file_path(
    store: &LocalStore,
    workspace_id: &str,
    source: &StudySource,
) -> Option<PathBuf> {
    let ws_dir = store.workspace_dir(workspace_id).ok()?;
    let files_dir = ws_dir.join("sources").join("files");
    if !source.meta.archived_filename.is_empty() {
        let archived = files_dir.join(&source.meta.archived_filename);
        if archived.exists() {
            return Some(archived);
        }
    }
    let prefix = format!("{}_", &source.meta.id[..source.meta.id.len().min(8)]);
    let exact = files_dir.join(format!("{prefix}{}", source.meta.original_file_name));
    if exact.exists() {
        return Some(exact);
    }
    let entries = std::fs::read_dir(&files_dir).ok()?;
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str()
            && name.starts_with(&prefix)
        {
            return Some(entry.path());
        }
    }
    None
}
