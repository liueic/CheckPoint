mod studio;

use checkpoint_ai::embed_texts;
use checkpoint_core::{
    AiConfig, EmbeddingConfig, LocalStore, QuestionBank, QuestionBankMeta, RetrievedChunk,
    SourceLocationRef, StudySourceMeta, WebSearchConfig, WorkspaceMeta,
};
use checkpoint_ui::{
    ActionRow, CheckpointIcon, CheckpointIllustration, CheckpointThemeTokens, EmptyStateView,
    RoundedTier, SourceInspectorEvent, SourceInspectorView,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    spinner::Spinner,
    switch::Switch,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use studio::StudioState;

#[derive(Debug, Clone)]
pub enum SourcesEvent {
    RequestImportSources,
    RequestImportFolder,
    ToggleSourceEnabled { source_id: String, enabled: bool },
    DeleteSource { source_id: String, name: String },
    AskAiAboutSnippet { prompt: String },
    InspectSource(SourceLocationRef),
    GeneratedBankSaved(QuestionBank),
    QuestionsAppendedToBank { bank_id: String, added_count: usize },
    OpenSettings,
}

#[derive(Debug, Clone)]
enum EmbeddingRebuildStatus {
    Idle,
    Running {
        done: usize,
        total: usize,
        message: String,
    },
    Done(String),
    Failed(String),
}

pub struct SourcesView {
    pub(crate) store: Option<LocalStore>,
    pub(crate) workspace: Option<WorkspaceMeta>,
    pub(crate) sources: Vec<StudySourceMeta>,
    pub(crate) workspace_banks: Vec<QuestionBankMeta>,
    active_source_id: Option<String>,
    embedded_source_ids: HashSet<String>,
    embedding_model_mismatch: bool,
    embedding_status: EmbeddingRebuildStatus,
    embedding_cancel: Option<Arc<AtomicBool>>,
    _embedding_task: Option<Task<()>>,
    _embedding_probe_task: Option<Task<()>>,
    // Async hybrid local search
    search_input: Entity<InputState>,
    search_query: String,
    search_results: Vec<RetrievedChunk>,
    search_loading: bool,
    search_used_hybrid: bool,
    search_error: Option<String>,
    search_generation: u64,
    _search_task: Option<Task<()>>,
    // Embedded full virtualized document reader
    inspector: Entity<SourceInspectorView>,
    // Studio AI Quiz Generator & Draft Reviewer
    pub(crate) studio: StudioState,
    // Configs
    pub(crate) ai_config: AiConfig,
    pub(crate) web_config: WebSearchConfig,
    pub(crate) emb_config: EmbeddingConfig,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SourcesEvent> for SourcesView {}

impl SourcesView {
    pub fn new(
        ai_config: AiConfig,
        web_config: WebSearchConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("在当前学科资料中搜索知识点或关键词…")
        });
        let inspector = cx.new(SourceInspectorView::new);
        let studio = StudioState::new(window, cx);

        let search_sub =
            cx.subscribe_in(
                &search_input,
                window,
                |this, state, event, _, cx| match event {
                    InputEvent::Change => {
                        this.search_query = state.read(cx).value().to_string();
                        if this.search_query.trim().is_empty() {
                            this.clear_search_results(cx);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        this.run_local_search(cx);
                    }
                    _ => {}
                },
            );

        let inspector_sub = cx.subscribe(&inspector, |this, _, event, cx| match event {
            SourceInspectorEvent::AskAi(target) => {
                let prompt = match target.quote.as_deref().map(str::trim) {
                    Some(q) if !q.is_empty() => format!(
                        "请结合资料《{}》（{}）中的以下内容为我详细讲解：\n{}",
                        target.source_name, target.location, q
                    ),
                    _ => format!(
                        "请围绕资料《{}》（{}）中的内容为我详细讲解核心考点与易错点。",
                        target.source_name, target.location
                    ),
                };
                cx.emit(SourcesEvent::AskAiAboutSnippet { prompt });
            }
            SourceInspectorEvent::GenerateQuiz(target) => {
                let topic = if target.location.trim().is_empty() {
                    target.source_name.clone()
                } else {
                    format!("{} · {}", target.source_name, target.location)
                };
                this.open_generator_with_context(topic, cx);
            }
            SourceInspectorEvent::RevealInFinder(path) => {
                cx.reveal_path(path);
            }
        });

        Self {
            store: None,
            workspace: None,
            sources: Vec::new(),
            workspace_banks: Vec::new(),
            active_source_id: None,
            embedded_source_ids: HashSet::new(),
            embedding_model_mismatch: false,
            embedding_status: EmbeddingRebuildStatus::Idle,
            embedding_cancel: None,
            _embedding_task: None,
            _embedding_probe_task: None,
            search_input,
            search_query: String::new(),
            search_results: Vec::new(),
            search_loading: false,
            search_used_hybrid: false,
            search_error: None,
            search_generation: 0,
            _search_task: None,
            inspector,
            studio,
            ai_config,
            web_config,
            emb_config: EmbeddingConfig::default(),
            _subscriptions: vec![search_sub, inspector_sub],
        }
    }

    pub fn set_configs(
        &mut self,
        ai_config: AiConfig,
        web_config: WebSearchConfig,
        emb_config: EmbeddingConfig,
        cx: &mut Context<Self>,
    ) {
        let emb_changed = self.emb_config != emb_config || self.ai_config != ai_config;
        self.ai_config = ai_config;
        self.web_config = web_config;
        self.emb_config = emb_config;
        if emb_changed {
            self.refresh_embedding_status(cx);
        }
        cx.notify();
    }

    pub fn set_workspace(
        &mut self,
        store: LocalStore,
        workspace: Option<WorkspaceMeta>,
        sources: Vec<StudySourceMeta>,
        cx: &mut Context<Self>,
    ) {
        let changed_ws =
            self.workspace.as_ref().map(|w| &w.id) != workspace.as_ref().map(|w| &w.id);
        self.store = Some(store);
        self.workspace = workspace;
        self.sources = sources;

        if changed_ws {
            self.cancel_embedding_rebuild();
            self.embedding_status = EmbeddingRebuildStatus::Idle;
            self.embedded_source_ids.clear();
            self.embedding_model_mismatch = false;
            self.clear_search_results(cx);
            self.studio.reset_for_workspace_switch();
            self.active_source_id = None;
            self.inspector.update(cx, |view, cx| view.clear(cx));
        }

        self.ensure_active_source_selected(cx);
        self.refresh_embedding_status(cx);
        cx.notify();
    }

    pub fn set_workspace_banks(&mut self, banks: Vec<QuestionBankMeta>, cx: &mut Context<Self>) {
        self.workspace_banks = banks;
        cx.notify();
    }

    pub fn sync_sources(&mut self, sources: Vec<StudySourceMeta>, cx: &mut Context<Self>) {
        let valid_ids: HashSet<&str> = sources.iter().map(|s| s.id.as_str()).collect();
        self.embedded_source_ids
            .retain(|id| valid_ids.contains(id.as_str()));
        if self
            .active_source_id
            .as_deref()
            .is_some_and(|active| !valid_ids.contains(active))
        {
            self.active_source_id = None;
            self.inspector.update(cx, |view, cx| view.clear(cx));
        }
        self.sources = sources;
        self.ensure_active_source_selected(cx);
        self.refresh_embedding_status(cx);
        cx.notify();
    }

    pub fn open_chunk(&mut self, target: SourceLocationRef, cx: &mut Context<Self>) {
        self.active_source_id = Some(target.source_id.clone());
        if let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) {
            self.inspector.update(cx, |view, cx| {
                view.open_target(store, ws.id, target.into(), cx);
            });
        }
        cx.notify();
    }

    pub fn rebuild_embeddings(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            return;
        };
        if !self.emb_config.is_configured(&self.ai_config) {
            self.embedding_status = EmbeddingRebuildStatus::Failed(
                "请先在「设置」中开启并配置 Embedding 模型。".to_string(),
            );
            cx.notify();
            return;
        }

        self.cancel_embedding_rebuild();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.embedding_cancel = Some(cancel_flag.clone());
        self.embedding_status = EmbeddingRebuildStatus::Running {
            done: 0,
            total: self.sources.len(),
            message: "正在读取学科资料…".to_string(),
        };
        cx.notify();

        let ws_id = ws.id.clone();
        let ai_cfg = self.ai_config.clone();
        let emb_cfg = self.emb_config.clone();
        let model_name = emb_cfg.model.trim().to_string();

        let task = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn({
                    let store = store.clone();
                    let ws_id = ws_id.clone();
                    async move { store.load_all_sources(&ws_id) }
                })
                .await;

            let all_sources = match loaded {
                Ok(list) => list,
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        view.embedding_cancel = None;
                        view.embedding_status =
                            EmbeddingRebuildStatus::Failed(format!("读取资料失败：{err}"));
                        cx.notify();
                    });
                    return;
                }
            };

            let total = all_sources.len();
            if total == 0 {
                let _ = this.update(cx, |view, cx| {
                    view.embedding_cancel = None;
                    view.embedding_status =
                        EmbeddingRebuildStatus::Done("当前学科暂无资料可索引。".to_string());
                    cx.notify();
                });
                return;
            }

            let mut indexed_chunks = 0usize;
            for (idx, src) in all_sources.into_iter().enumerate() {
                if cancel_flag.load(Ordering::SeqCst) {
                    let _ = this.update(cx, |view, cx| {
                        view.embedding_cancel = None;
                        view.embedding_status =
                            EmbeddingRebuildStatus::Failed("已取消语义向量重建。".to_string());
                        cx.notify();
                    });
                    return;
                }

                let src_name = src.meta.name.clone();
                let src_id = src.meta.id.clone();
                let _ = this.update(cx, |view, cx| {
                    view.embedding_status = EmbeddingRebuildStatus::Running {
                        done: idx,
                        total,
                        message: format!("正在向量化《{src_name}》…"),
                    };
                    cx.notify();
                });

                let embed_res: anyhow::Result<usize> = cx
                    .background_spawn({
                        let store = store.clone();
                        let ws_id = ws_id.clone();
                        let emb_cfg = emb_cfg.clone();
                        let ai_cfg = ai_cfg.clone();
                        let model_name = model_name.clone();
                        let cancel = cancel_flag.clone();
                        async move {
                            if src.chunks.is_empty() {
                                return Ok(0);
                            }
                            let texts: Vec<String> =
                                src.chunks.iter().map(|c| c.text.clone()).collect();
                            let vectors = embed_texts(&emb_cfg, &ai_cfg, &texts, Some(&cancel))?;
                            let pairs: Vec<(String, Vec<f32>)> = src
                                .chunks
                                .into_iter()
                                .zip(vectors)
                                .map(|(c, v)| (c.id, v))
                                .collect();
                            let count = pairs.len();
                            store.save_source_embeddings(&ws_id, &src_id, &model_name, pairs)?;
                            Ok(count)
                        }
                    })
                    .await;

                match embed_res {
                    Ok(chunk_cnt) => {
                        indexed_chunks += chunk_cnt;
                        let _ = this.update(cx, |view, cx| {
                            view.embedded_source_ids.insert(src.meta.id.clone());
                            view.embedding_model_mismatch = false;
                            cx.notify();
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |view, cx| {
                            view.embedding_cancel = None;
                            view.embedding_status = EmbeddingRebuildStatus::Failed(format!(
                                "《{src_name}》向量化失败：{err}"
                            ));
                            cx.notify();
                        });
                        return;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.embedding_cancel = None;
                view.embedding_model_mismatch = false;
                view.embedding_status = EmbeddingRebuildStatus::Done(format!(
                    "已完成 {total} 份资料（{indexed_chunks} 个片段）的语义索引。"
                ));
                cx.notify();
            });
        });

        self._embedding_task = Some(task);
    }

    fn cancel_embedding_rebuild(&mut self) {
        if let Some(flag) = self.embedding_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self._embedding_task = None;
    }

    fn refresh_embedding_status(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            self.embedded_source_ids.clear();
            self.embedding_model_mismatch = false;
            return;
        };
        if !self.emb_config.is_configured(&self.ai_config) {
            self.embedded_source_ids.clear();
            self.embedding_model_mismatch = false;
            self._embedding_probe_task = None;
            return;
        }

        let ws_id = ws.id.clone();
        let model = self.emb_config.model.trim().to_string();
        let source_ids: Vec<String> = self.sources.iter().map(|s| s.id.clone()).collect();

        let task = cx.spawn(async move |this, cx| {
            let (indexed_ids, matches_model) = cx
                .background_spawn(async move {
                    let mut indexed = HashSet::new();
                    for sid in &source_ids {
                        if store.has_source_embeddings(&ws_id, sid, &model) {
                            indexed.insert(sid.clone());
                        }
                    }
                    let matches = store.embedding_model_matches(&ws_id, &model);
                    (indexed, matches)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.workspace.as_ref().is_some_and(|w| w.id == ws.id) {
                    view.embedded_source_ids = indexed_ids;
                    view.embedding_model_mismatch = !matches_model && !view.sources.is_empty();
                    cx.notify();
                }
            });
        });
        self._embedding_probe_task = Some(task);
    }

    fn select_source(&mut self, source_id: &str, cx: &mut Context<Self>) {
        self.active_source_id = Some(source_id.to_string());
        if let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) {
            let sid = source_id.to_string();
            self.inspector.update(cx, |view, cx| {
                view.open_source(store, ws.id, sid, cx);
            });
        }
        cx.notify();
    }

    fn ensure_active_source_selected(&mut self, cx: &mut Context<Self>) {
        if self.active_source_id.is_none()
            && let Some(first) = self.sources.first().cloned()
        {
            self.select_source(&first.id, cx);
        }
    }

    fn clear_search_results(&mut self, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        self._search_task = None;
        self.search_loading = false;
        self.search_results.clear();
        self.search_error = None;
        self.search_used_hybrid = false;
        cx.notify();
    }

    fn run_local_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_query.trim().to_string();
        if query.is_empty() {
            self.clear_search_results(cx);
            return;
        }
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            return;
        };

        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        self.search_loading = true;
        self.search_error = None;
        cx.notify();

        let ws_id = ws.id.clone();
        let ai_cfg = self.ai_config.clone();
        let emb_cfg = self.emb_config.clone();

        let task = cx.spawn(async move |this, cx| {
            let res: anyhow::Result<(Vec<RetrievedChunk>, bool)> = cx
                .background_spawn(async move {
                    if emb_cfg.is_configured(&ai_cfg)
                        && store.embedding_model_matches(&ws_id, &emb_cfg.model)
                        && let Ok(mut vecs) =
                            embed_texts(&emb_cfg, &ai_cfg, std::slice::from_ref(&query), None)
                        && let Some(q_vec) = vecs.pop()
                    {
                        let hits = store.hybrid_search_workspace_sources(
                            &ws_id,
                            &query,
                            Some(&q_vec),
                            false,
                            15,
                        )?;
                        return Ok((hits, true));
                    }
                    let hits = store.search_workspace_sources(&ws_id, &query, false, 15)?;
                    Ok((hits, false))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.search_generation != generation {
                    return;
                }
                view.search_loading = false;
                match res {
                    Ok((hits, used_hybrid)) => {
                        view.search_results = hits;
                        view.search_used_hybrid = used_hybrid;
                        view.search_error = None;
                    }
                    Err(err) => {
                        view.search_results.clear();
                        view.search_used_hybrid = false;
                        view.search_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        });
        self._search_task = Some(task);
    }

    fn toggle_all_sources_enabled(&mut self, cx: &mut Context<Self>) {
        if self.sources.is_empty() {
            return;
        }
        let all_enabled = self.sources.iter().all(|s| s.enabled_for_ai);
        let target = !all_enabled;
        let ids: Vec<String> = self
            .sources
            .iter()
            .filter(|s| s.enabled_for_ai != target)
            .map(|s| s.id.clone())
            .collect();
        for s in &mut self.sources {
            s.enabled_for_ai = target;
        }
        for source_id in ids {
            cx.emit(SourcesEvent::ToggleSourceEnabled {
                source_id,
                enabled: target,
            });
        }
        cx.notify();
    }

    fn reveal_source_in_finder(&self, source_id: &str, cx: &mut Context<Self>) {
        if let (Some(store), Some(ws)) = (&self.store, &self.workspace)
            && let Ok(Some(path)) = store.source_archived_file_path(&ws.id, source_id)
        {
            cx.reveal_path(&path);
        }
    }

    fn render_left_library(&mut self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);
        let ws_name = self
            .workspace
            .as_ref()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "学习资料".to_string());
        let total_count = self.sources.len();
        let enabled_count = self.sources.iter().filter(|s| s.enabled_for_ai).count();
        let all_enabled = total_count > 0 && enabled_count == total_count;
        let emb_configured = self.emb_config.is_configured(&self.ai_config);
        let indexed_count = self.embedded_source_ids.len();
        let is_rebuilding = matches!(
            self.embedding_status,
            EmbeddingRebuildStatus::Running { .. }
        );

        let header = v_flex()
            .w_full()
            .px_3p5()
            .py_3()
            .gap_2p5()
            .border_b_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                Icon::new(CheckpointIcon::NotebookStudio)
                                    .small()
                                    .text_color(tokens.cobalt_text),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(format!("{ws_name} · 资料库")),
                            ),
                    )
                    .child(
                        Tag::secondary()
                            .rounded_full()
                            .child(format!("{enabled_count}/{total_count}")),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .flex_wrap()
                    .child(
                        Button::new("src-import-files")
                            .outline()
                            .xsmall()
                            .icon(LucideIcon::Upload)
                            .label("导入资料…")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(SourcesEvent::RequestImportSources);
                            })),
                    )
                    .child(
                        Button::new("src-import-folder")
                            .outline()
                            .xsmall()
                            .icon(LucideIcon::FolderOpen)
                            .label("导入文件夹…")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(SourcesEvent::RequestImportFolder);
                            })),
                    )
                    .when(total_count > 0, |row| {
                        row.child(
                            Button::new("src-toggle-all")
                                .ghost()
                                .xsmall()
                                .label(if all_enabled {
                                    "取消全选"
                                } else {
                                    "全选"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_all_sources_enabled(cx);
                                })),
                        )
                    }),
            )
            .when(emb_configured, |box_el| {
                let status_line = match &self.embedding_status {
                    EmbeddingRebuildStatus::Running {
                        done,
                        total,
                        message,
                    } => Some((false, format!("{done}/{total} · {message}"))),
                    EmbeddingRebuildStatus::Done(msg) => Some((false, msg.clone())),
                    EmbeddingRebuildStatus::Failed(err) => Some((true, err.clone())),
                    EmbeddingRebuildStatus::Idle => None,
                };
                box_el.child(
                    v_flex()
                        .w_full()
                        .pt_1p5()
                        .border_t_1()
                        .border_color(theme.border)
                        .gap_1p5()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if self.embedding_model_mismatch {
                                            theme.warning
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .truncate()
                                        .child(if self.embedding_model_mismatch {
                                            "向量模型已变更，需重建".to_string()
                                        } else {
                                            format!("语义向量 {indexed_count}/{total_count}")
                                        }),
                                )
                                .child(if is_rebuilding {
                                    Button::new("src-cancel-embeddings")
                                        .ghost()
                                        .xsmall()
                                        .icon(LucideIcon::Square)
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_embedding_rebuild();
                                            this.embedding_status = EmbeddingRebuildStatus::Failed(
                                                "已取消语义向量重建。".to_string(),
                                            );
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                } else {
                                    Button::new("src-rebuild-embeddings")
                                        .ghost()
                                        .xsmall()
                                        .icon(LucideIcon::RotateCcw)
                                        .label("重建语义向量")
                                        .disabled(total_count == 0)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rebuild_embeddings(cx);
                                        }))
                                        .into_any_element()
                                }),
                        )
                        .when_some(status_line, |el, (is_err, msg)| {
                            el.child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .when(is_rebuilding, |r| r.child(Spinner::new().xsmall()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(if is_err {
                                                theme.danger
                                            } else {
                                                tokens.cobalt_text
                                            })
                                            .child(msg),
                                    ),
                            )
                        }),
                )
            });

        let list_body = if self.sources.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyStateView::new(
                        CheckpointIllustration::EmptySources,
                        "还没有学习资料",
                        "导入 PDF、Word、PPT、Markdown 或 TXT，支持勾选作为 AI 助教与自动出题依据。",
                    )
                    .compact(true),
                )
                .into_any_element()
        } else {
            let entity = cx.entity();
            let mut rows = v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .p_2()
                .gap_1();

            for meta in self.sources.clone() {
                let sid = meta.id.clone();
                let sname = meta.name.clone();
                let is_active = self.active_source_id.as_deref() == Some(sid.as_str());
                let is_indexed = emb_configured && self.embedded_source_ids.contains(&sid);
                let icon = CheckpointIcon::for_source_kind(meta.kind);

                let sid_click = sid.clone();
                let sid_switch = sid.clone();
                let sid_menu_read = sid.clone();
                let sname_menu_quiz = sname.clone();
                let sid_menu_finder = sid.clone();
                let sid_menu_del = sid.clone();
                let sname_menu_del = sname.clone();
                let e_read = entity.clone();
                let e_quiz = entity.clone();
                let e_finder = entity.clone();
                let e_del = entity.clone();

                let row = h_flex()
                    .id(SharedString::from(format!("src-item-{sid}")))
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .pr_1p5()
                    .rounded(theme.radius)
                    .when(is_active, |el| el.bg(tokens.selected_option_bg))
                    .child(
                        ActionRow::new(SharedString::from(format!("src-row-{sid}")))
                            .selected(is_active)
                            .rounded_tier(RoundedTier::Medium)
                            .aria_label(format!(
                                "{}，{}，{} 个片段",
                                meta.name,
                                meta.kind.label(),
                                meta.chunk_count
                            ))
                            .flex_1()
                            .min_w_0()
                            .px_2p5()
                            .py_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_source(&sid_click, cx);
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_start()
                                    .gap_2()
                                    .child(Icon::new(icon).size_4().mt(px(2.)).text_color(
                                        if is_active {
                                            tokens.cobalt_text
                                        } else {
                                            theme.muted_foreground
                                        },
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate()
                                                    .text_color(if is_active {
                                                        tokens.cobalt_text
                                                    } else {
                                                        theme.foreground
                                                    })
                                                    .child(meta.name.clone()),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .flex_wrap()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child(format!(
                                                                "{} · {} 段",
                                                                meta.kind.label(),
                                                                meta.chunk_count
                                                            )),
                                                    )
                                                    .when(is_indexed, |r| {
                                                        r.child(
                                                            div()
                                                                .px_1p5()
                                                                .py(px(1.))
                                                                .rounded(theme.radius * 0.5)
                                                                .bg(tokens.citation_bg)
                                                                .text_xs()
                                                                .text_color(tokens.cobalt_text)
                                                                .child("语义"),
                                                        )
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        Switch::new(SharedString::from(format!("src-en-{sid}")))
                            .checked(meta.enabled_for_ai)
                            .tooltip("是否纳入 AI 助教与出题参考")
                            .on_change(cx.listener(move |this, val, _, cx| {
                                if let Some(item) =
                                    this.sources.iter_mut().find(|s| s.id == sid_switch)
                                {
                                    item.enabled_for_ai = *val;
                                }
                                cx.emit(SourcesEvent::ToggleSourceEnabled {
                                    source_id: sid_switch.clone(),
                                    enabled: *val,
                                });
                                cx.notify();
                            })),
                    )
                    .context_menu(move |menu, _, _| {
                        let r_sid = sid_menu_read.clone();
                        let q_name = sname_menu_quiz.clone();
                        let f_sid = sid_menu_finder.clone();
                        let d_sid = sid_menu_del.clone();
                        let d_name = sname_menu_del.clone();
                        let er = e_read.clone();
                        let eq = e_quiz.clone();
                        let ef = e_finder.clone();
                        let ed = e_del.clone();

                        menu.item(
                            PopupMenuItem::new("阅读全文")
                                .icon(LucideIcon::BookOpen)
                                .on_click(move |_, _, cx| {
                                    let sid = r_sid.clone();
                                    er.update(cx, |view, cx| view.select_source(&sid, cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("基于此资料出题")
                                .icon(CheckpointIcon::QuizSpark)
                                .on_click(move |_, _, cx| {
                                    let name = q_name.clone();
                                    eq.update(cx, |view, cx| {
                                        view.open_generator_with_context(name, cx);
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("在访达中打开")
                                .icon(LucideIcon::FolderOpen)
                                .on_click(move |_, _, cx| {
                                    let sid = f_sid.clone();
                                    ef.update(cx, |view, cx| {
                                        view.reveal_source_in_finder(&sid, cx);
                                    });
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("删除资料…")
                                .icon(LucideIcon::Trash)
                                .on_click(move |_, _, cx| {
                                    let sid = d_sid.clone();
                                    let name = d_name.clone();
                                    ed.update(cx, |_, cx| {
                                        cx.emit(SourcesEvent::DeleteSource {
                                            source_id: sid,
                                            name,
                                        });
                                    });
                                }),
                        )
                    });

                rows = rows.child(row);
            }
            rows.into_any_element()
        };

        v_flex()
            .w(rems(18.5))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(header)
            .child(list_body)
            .into_any_element()
    }

    fn render_search_results(&mut self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        if self.search_results.is_empty() && self.search_error.is_none() && !self.search_loading {
            return None;
        }
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);

        let mut panel = v_flex()
            .w_full()
            .max_h(rems(16.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface);

        let top_row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when(self.search_loading, |row| {
                        row.child(Spinner::new().xsmall())
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(if self.search_loading {
                                "正在检索资料…".to_string()
                            } else if self.search_error.is_some() {
                                "检索失败".to_string()
                            } else {
                                format!("检索命中（{} 条片段）", self.search_results.len())
                            }),
                    )
                    .when(!self.search_loading && self.search_error.is_none(), |row| {
                        row.child(Tag::secondary().rounded_full().child(
                            if self.search_used_hybrid {
                                "混合语义检索"
                            } else {
                                "本地关键词检索"
                            },
                        ))
                    }),
            )
            .child(
                Button::new("src-search-clear")
                    .ghost()
                    .xsmall()
                    .icon(LucideIcon::X)
                    .label("收起结果")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_search_results(cx);
                    })),
            );

        panel = panel.child(top_row);

        let mut list = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_3()
            .gap_2();

        if let Some(err) = self.search_error.clone() {
            list = list.child(div().text_sm().text_color(theme.danger).child(err));
        } else {
            for hit in self.search_results.clone() {
                let preview = truncate_snippet(&hit.text, 240);
                let loc = hit.location_ref();
                let prompt = format!(
                    "请结合资料《{}》（{}）中的以下内容为我详细讲解：\n{}",
                    hit.source_name, hit.location, preview
                );
                let cid = hit.chunk_id.clone();

                list = list.child(
                    v_flex()
                        .w_full()
                        .p_3()
                        .gap_1p5()
                        .rounded(theme.radius)
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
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
                                            Tag::secondary()
                                                .rounded(theme.radius * 0.5)
                                                .child(hit.location.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .truncate()
                                                .text_color(theme.foreground)
                                                .child(hit.source_name.clone()),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .flex_shrink_0()
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "hit-open-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .icon(CheckpointIcon::SourceHighlight)
                                            .label("定位原文")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_chunk(loc.clone(), cx);
                                                cx.emit(SourcesEvent::InspectSource(loc.clone()));
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "hit-ask-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .icon(LucideIcon::Sparkles)
                                            .label("问 AI")
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(SourcesEvent::AskAiAboutSnippet {
                                                    prompt: prompt.clone(),
                                                });
                                            })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(rems(1.5))
                                .text_color(theme.foreground)
                                .child(preview),
                        ),
                );
            }
        }

        Some(panel.child(list).into_any_element())
    }

    fn render_main_column(&mut self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let gen_open = self.studio.open;

        let toolbar = {
            let theme = cx.theme();
            let tokens = CheckpointThemeTokens::global(cx);
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_4()
                .py_2p5()
                .border_b_1()
                .border_color(theme.border)
                .bg(tokens.subtle_surface)
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&self.search_input)
                            .small()
                            .cleanable(true)
                            .aria_label("检索当前学科资料")
                            .prefix(Icon::new(LucideIcon::Search).small()),
                    ),
                )
                .child(
                    Button::new("src-search-btn")
                        .outline()
                        .small()
                        .label("检索")
                        .loading(self.search_loading)
                        .disabled(self.sources.is_empty() || self.search_loading)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_local_search(cx);
                        })),
                )
                .child(if gen_open {
                    Button::new("src-ai-gen")
                        .outline()
                        .selected(true)
                        .small()
                        .icon(CheckpointIcon::QuizSpark)
                        .label("收起出题台")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.studio.open = false;
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    Button::new("src-ai-gen")
                        .primary()
                        .small()
                        .icon(CheckpointIcon::QuizSpark)
                        .label("AI 生成题库")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_generator(cx);
                        }))
                        .into_any_element()
                })
        };

        let body = if gen_open {
            self.render_studio_panel(cx)
        } else {
            let search_panel = self.render_search_results(cx);
            let reader_area = if self.sources.is_empty() {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(EmptyStateView::new(
                        CheckpointIllustration::EmptySources,
                        "导入学习资料，开启研学笔记本",
                        "支持 PDF、Word、PPT、Excel、Markdown 与 TXT；点击左侧资料即可全文阅读，点击右上角即可基于资料自动出题。",
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.inspector.clone())
                    .into_any_element()
            };
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .when_some(search_panel, |col, panel| col.child(panel))
                .child(reader_area)
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(toolbar)
            .child(body)
            .into_any_element()
    }
}

impl Render for SourcesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.studio.flush_pending_inputs(window, cx);

        let left = self.render_left_library(cx);
        let main = self.render_main_column(cx);

        h_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(left)
            .child(main)
    }
}

fn truncate_snippet(text: &str, max_chars: usize) -> String {
    let mut iter = text.trim().chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_snippet_respects_unicode_boundaries() {
        assert_eq!(truncate_snippet("  短文本  ", 10), "短文本");
        assert_eq!(truncate_snippet("一二三四五六七", 4), "一二三四…");
    }
}
