use crate::{SourcesEvent, SourcesView};
use checkpoint_ai::{
    GeneratedQuizDraft, QuizGenEvent, QuizGenHandle, QuizGenerationRequest, embed_texts,
    run_web_search, start_quiz_generation_pipeline,
};
use checkpoint_core::{Question, QuestionBank, QuestionType, RetrievedChunk, SourceLocationRef};
use checkpoint_ui::{CheckpointIcon, CheckpointThemeTokens, CitationChip};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, ThemeStyled as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    shimmer::ShimmerText,
    spinner::Spinner,
    switch::Switch,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Task, Window, div, prelude::FluentBuilder as _, px, rems,
};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub(crate) enum StudioStage {
    Config,
    Generating {
        step: u8,
        total: u8,
        message: String,
    },
    Review(GeneratedQuizDraft),
}

pub(crate) struct StudioState {
    pub(crate) open: bool,
    pub(crate) topic_input: Entity<InputState>,
    pub(crate) bank_name_input: Entity<InputState>,
    pub(crate) pending_topic: Option<String>,
    pub(crate) pending_bank_name: Option<String>,
    pub(crate) single_count: usize,
    pub(crate) multiple_count: usize,
    pub(crate) judge_count: usize,
    pub(crate) fill_blank_count: usize,
    pub(crate) short_answer_count: usize,
    pub(crate) difficulty: String,
    pub(crate) use_sources: bool,
    pub(crate) use_web: bool,
    pub(crate) stage: StudioStage,
    pub(crate) error: Option<String>,
    pub(crate) selected_draft_indices: HashSet<usize>,
    pub(crate) saving: bool,
    pub(crate) active_handle: Option<QuizGenHandle>,
    pub(crate) _task: Option<Task<()>>,
}

impl StudioState {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<SourcesView>) -> Self {
        let topic_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("可选：输入考点范围（留空则基于已勾选资料综合出题）")
        });
        let bank_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选：新题库名称"));

        Self {
            open: false,
            topic_input,
            bank_name_input,
            pending_topic: None,
            pending_bank_name: None,
            single_count: 5,
            multiple_count: 2,
            judge_count: 3,
            fill_blank_count: 0,
            short_answer_count: 0,
            difficulty: "中等".to_string(),
            use_sources: true,
            use_web: false,
            stage: StudioStage::Config,
            error: None,
            selected_draft_indices: HashSet::new(),
            saving: false,
            active_handle: None,
            _task: None,
        }
    }

    pub(crate) fn total_requested(&self) -> usize {
        self.single_count
            + self.multiple_count
            + self.judge_count
            + self.fill_blank_count
            + self.short_answer_count
    }

    pub(crate) fn is_generating(&self) -> bool {
        matches!(self.stage, StudioStage::Generating { .. })
    }

    pub(crate) fn cancel_active(&mut self) {
        if let Some(handle) = self.active_handle.take() {
            handle.cancel();
        }
        self._task = None;
    }

    pub(crate) fn reset_for_workspace_switch(&mut self) {
        self.cancel_active();
        self.stage = StudioStage::Config;
        self.error = None;
        self.selected_draft_indices.clear();
        self.saving = false;
    }

    pub(crate) fn flush_pending_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<SourcesView>,
    ) {
        if let Some(topic) = self.pending_topic.take() {
            self.topic_input
                .update(cx, |state, cx| state.set_value(topic, window, cx));
        }
        if let Some(name) = self.pending_bank_name.take() {
            self.bank_name_input
                .update(cx, |state, cx| state.set_value(name, window, cx));
        }
    }
}

impl SourcesView {
    pub fn open_generator(&mut self, cx: &mut Context<Self>) {
        self.studio.open = true;
        if !self.studio.is_generating() {
            self.studio.error = None;
        }
        cx.notify();
    }

    pub fn open_generator_with_context(&mut self, topic: String, cx: &mut Context<Self>) {
        self.studio.open = true;
        self.studio.pending_topic = Some(topic);
        self.studio.error = None;
        if matches!(self.studio.stage, StudioStage::Review(_)) {
            self.studio.stage = StudioStage::Config;
            self.studio.selected_draft_indices.clear();
        }
        cx.notify();
    }

    pub(crate) fn cancel_quiz_generation(&mut self, cx: &mut Context<Self>) {
        self.studio.cancel_active();
        self.studio.stage = StudioStage::Config;
        self.studio.error = Some("已取消本次出题任务。".to_string());
        cx.notify();
    }

    pub(crate) fn discard_draft(&mut self, cx: &mut Context<Self>) {
        self.studio.stage = StudioStage::Config;
        self.studio.selected_draft_indices.clear();
        self.studio.error = None;
        self.studio.saving = false;
        cx.notify();
    }

    pub(crate) fn start_quiz_generation(&mut self, cx: &mut Context<Self>) {
        if self.studio.is_generating() {
            return;
        }
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            return;
        };
        if !self.ai_config.is_configured() {
            self.studio.error = Some("请先在「设置」中配置 AI 接口地址与模型名称。".to_string());
            cx.notify();
            return;
        }

        let topic = self.studio.topic_input.read(cx).value().trim().to_string();
        let use_sources = self.studio.use_sources;
        let use_web = self.studio.use_web;
        let total = self.studio.total_requested();

        if total == 0 {
            self.studio.error = Some("请至少设置 1 道要生成的题目。".to_string());
            cx.notify();
            return;
        }
        if use_web && !self.web_config.is_configured() {
            self.studio.error =
                Some("已开启联网搜索，但尚未在「设置 → 联网搜索」中配置接口。".to_string());
            cx.notify();
            return;
        }

        let enabled_sources: Vec<_> = self
            .sources
            .iter()
            .filter(|s| s.enabled_for_ai)
            .cloned()
            .collect();
        if topic.is_empty() && (!use_sources || enabled_sources.is_empty()) && !use_web {
            self.studio.error = Some("请输入出题考点，或先导入并勾选本学科学习资料。".to_string());
            cx.notify();
            return;
        }

        let ai_cfg = self.ai_config.clone();
        let emb_cfg = self.emb_config.clone();
        let web_cfg = self.web_config.clone();
        let single_count = self.studio.single_count;
        let multiple_count = self.studio.multiple_count;
        let judge_count = self.studio.judge_count;
        let fill_blank_count = self.studio.fill_blank_count;
        let short_answer_count = self.studio.short_answer_count;
        let difficulty = self.studio.difficulty.clone();

        let source_outlines: Vec<(String, Vec<String>)> = if use_sources {
            enabled_sources
                .iter()
                .map(|s| (s.name.clone(), s.outline.clone()))
                .collect()
        } else {
            Vec::new()
        };

        let ws_id = ws.id.clone();
        let ws_name = ws.name.clone();

        self.studio.cancel_active();
        self.studio.error = None;
        self.studio.selected_draft_indices.clear();
        self.studio.stage = StudioStage::Generating {
            step: 1,
            total: 3,
            message: "正在整理学科资料与已有题干…".to_string(),
        };
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let prep_res: anyhow::Result<QuizGenerationRequest> = cx
                .background_spawn({
                    let store = store.clone();
                    let ws_id = ws_id.clone();
                    let ws_name = ws_name.clone();
                    let topic = topic.clone();
                    let ai_cfg = ai_cfg.clone();
                    let emb_cfg = emb_cfg.clone();
                    let web_cfg = web_cfg.clone();
                    async move {
                        let existing_stems = collect_existing_stems(&store, &ws_id, 200);

                        let mut source_chunks: Vec<RetrievedChunk> = Vec::new();
                        if use_sources {
                            if !topic.is_empty() {
                                let query_vec = if emb_cfg.is_configured(&ai_cfg)
                                    && store.embedding_model_matches(&ws_id, &emb_cfg.model)
                                {
                                    embed_texts(
                                        &emb_cfg,
                                        &ai_cfg,
                                        std::slice::from_ref(&topic),
                                        None,
                                    )
                                    .ok()
                                    .and_then(|mut v| v.pop())
                                } else {
                                    None
                                };
                                source_chunks = store
                                    .hybrid_search_workspace_sources(
                                        &ws_id,
                                        &topic,
                                        query_vec.as_deref(),
                                        true,
                                        24,
                                    )
                                    .unwrap_or_default();
                            }
                            if source_chunks.is_empty() {
                                source_chunks = collect_balanced_source_chunks(&store, &ws_id, 40);
                            }
                        }

                        let web_results = if use_web {
                            let q = if topic.is_empty() {
                                format!("{ws_name} 核心考点")
                            } else {
                                format!("{ws_name} {topic}")
                            };
                            run_web_search(&web_cfg, &q)?
                        } else {
                            Vec::new()
                        };

                        Ok(QuizGenerationRequest {
                            workspace_name: ws_name,
                            topic,
                            single_count,
                            multiple_count,
                            judge_count,
                            fill_blank_count,
                            short_answer_count,
                            difficulty,
                            source_chunks,
                            source_outlines,
                            web_results,
                            existing_stems,
                        })
                    }
                })
                .await;

            let req = match prep_res {
                Ok(r) => r,
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        view.studio.stage = StudioStage::Config;
                        view.studio.error = Some(err.to_string());
                        view.studio.active_handle = None;
                        cx.notify();
                    });
                    return;
                }
            };

            let handle = start_quiz_generation_pipeline(ai_cfg, req);
            let rx = handle.receiver.clone();

            let registered = this
                .update(cx, |view, cx| {
                    view.studio.active_handle = Some(handle);
                    cx.notify();
                })
                .is_ok();
            if !registered {
                return;
            }

            while let Ok(event) = rx.recv().await {
                let keep_going = this
                    .update(cx, |view, cx| match event {
                        QuizGenEvent::Stage {
                            step,
                            total,
                            message,
                        } => {
                            view.studio.stage = StudioStage::Generating {
                                step,
                                total,
                                message,
                            };
                            cx.notify();
                            true
                        }
                        QuizGenEvent::DraftReady(draft) => {
                            let count = draft.questions.len();
                            view.studio.selected_draft_indices = (0..count).collect();
                            if view
                                .studio
                                .bank_name_input
                                .read(cx)
                                .value()
                                .trim()
                                .is_empty()
                            {
                                view.studio.pending_bank_name = Some(draft.suggested_title.clone());
                            }
                            view.studio.stage = StudioStage::Review(draft);
                            view.studio.error = None;
                            view.studio.active_handle = None;
                            cx.notify();
                            false
                        }
                        QuizGenEvent::Failed(err) => {
                            view.studio.stage = StudioStage::Config;
                            view.studio.error = Some(err);
                            view.studio.active_handle = None;
                            cx.notify();
                            false
                        }
                    })
                    .unwrap_or(false);

                if !keep_going {
                    break;
                }
            }
        });

        self.studio._task = Some(task);
    }

    fn selected_draft_questions(&self) -> Option<(String, Vec<Question>)> {
        let StudioStage::Review(draft) = &self.studio.stage else {
            return None;
        };
        let selected: Vec<Question> = draft
            .questions
            .iter()
            .enumerate()
            .filter(|(ix, _)| self.studio.selected_draft_indices.contains(ix))
            .map(|(_, q)| q.clone())
            .collect();
        Some((draft.suggested_title.clone(), selected))
    }

    pub(crate) fn commit_draft_as_new_bank(&mut self, cx: &mut Context<Self>) {
        if self.studio.saving {
            return;
        }
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            return;
        };
        let Some((suggested_title, chosen)) = self.selected_draft_questions() else {
            return;
        };
        if chosen.is_empty() {
            self.studio.error = Some("请至少勾选 1 道题目后再保存。".to_string());
            cx.notify();
            return;
        }

        let custom_name = self
            .studio
            .bank_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let bank_name = if !custom_name.is_empty() {
            custom_name
        } else if !suggested_title.trim().is_empty() {
            suggested_title
        } else {
            format!("AI 出题 · {}", ws.name)
        };

        self.studio.saving = true;
        self.studio.error = None;
        cx.notify();

        let ws_id = ws.id.clone();
        let task = cx.spawn(async move |this, cx| {
            let res: anyhow::Result<QuestionBank> = cx
                .background_spawn(async move {
                    store.save_questions_as_bank(
                        &ws_id,
                        bank_name,
                        "由 AI 出题工作台经人工审阅后保存".to_string(),
                        chosen,
                        None,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.studio.saving = false;
                match res {
                    Ok(bank) => {
                        view.studio.stage = StudioStage::Config;
                        view.studio.selected_draft_indices.clear();
                        view.studio.pending_bank_name = Some(String::new());
                        view.studio.error = None;
                        view.studio.open = false;
                        cx.emit(SourcesEvent::GeneratedBankSaved(bank));
                    }
                    Err(err) => {
                        view.studio.error = Some(format!("保存新题库失败：{err}"));
                    }
                }
                cx.notify();
            });
        });
        self.studio._task = Some(task);
    }

    pub(crate) fn commit_draft_append_to_bank(&mut self, bank_id: String, cx: &mut Context<Self>) {
        if self.studio.saving {
            return;
        }
        let (Some(store), Some(ws)) = (self.store.clone(), self.workspace.clone()) else {
            return;
        };
        let Some((_, chosen)) = self.selected_draft_questions() else {
            return;
        };
        if chosen.is_empty() {
            self.studio.error = Some("请至少勾选 1 道题目后再追加。".to_string());
            cx.notify();
            return;
        }

        let added_count = chosen.len();
        self.studio.saving = true;
        self.studio.error = None;
        cx.notify();

        let ws_id = ws.id.clone();
        let target_bank_id = bank_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    store.append_questions_to_bank_in_workspace(&ws_id, &target_bank_id, chosen)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.studio.saving = false;
                match res {
                    Ok(_) => {
                        view.studio.stage = StudioStage::Config;
                        view.studio.selected_draft_indices.clear();
                        view.studio.pending_bank_name = Some(String::new());
                        view.studio.error = None;
                        view.studio.open = false;
                        cx.emit(SourcesEvent::QuestionsAppendedToBank {
                            bank_id,
                            added_count,
                        });
                    }
                    Err(err) => {
                        view.studio.error = Some(format!("追加题目失败：{err}"));
                    }
                }
                cx.notify();
            });
        });
        self.studio._task = Some(task);
    }

    pub(crate) fn render_studio_panel(&mut self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let is_review = matches!(self.studio.stage, StudioStage::Review(_));

        let header = {
            let theme = cx.theme();
            let tokens = CheckpointThemeTokens::global(cx);
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(theme.border)
                .bg(tokens.subtle_surface)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            Icon::new(CheckpointIcon::QuizSpark)
                                .small()
                                .text_color(tokens.cobalt_text),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .truncate()
                                .text_color(theme.foreground)
                                .child(if is_review {
                                    "AI 出题草稿审阅台"
                                } else {
                                    "AI 出题工作台"
                                }),
                        ),
                )
                .child(
                    Button::new("gen-close")
                        .ghost()
                        .xsmall()
                        .icon(LucideIcon::X)
                        .accessibility_label("收起 AI 出题工作台")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.studio.open = false;
                            cx.notify();
                        })),
                )
        };

        let body = if is_review {
            self.render_draft_review_body(cx)
        } else {
            self.render_config_body(cx)
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .w_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_config_body(&mut self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);
        let is_running = self.studio.is_generating();
        let enabled_count = self.sources.iter().filter(|s| s.enabled_for_ai).count();
        let total = self.studio.total_requested();

        let stepper = |id_prefix: &'static str,
                       label: &'static str,
                       val: usize,
                       on_change: fn(&mut SourcesView, isize)| {
            h_flex()
                .justify_between()
                .items_center()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(tokens.subtle_surface)
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(label),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-dec")))
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::Minus)
                                .accessibility_label(format!("{label}减少 1 题"))
                                .disabled(val == 0 || is_running)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_change(this, -1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w(rems(1.5))
                                .text_center()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child(format!("{val}")),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-inc")))
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::Plus)
                                .accessibility_label(format!("{label}增加 1 题"))
                                .disabled(val >= 30 || is_running)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_change(this, 1);
                                    cx.notify();
                                })),
                        ),
                )
        };

        let progress_box = if let StudioStage::Generating {
            step,
            total: total_steps,
            message,
        } = &self.studio.stage
        {
            let step_val = *step;
            let total_steps_val = *total_steps;
            let msg = message.clone();
            let step_labels = [(1u8, "考点规划"), (2u8, "分批命题"), (3u8, "质检溯源")];

            Some(
                v_flex()
                    .w_full()
                    .p_3()
                    .gap_2p5()
                    .rounded(theme.radius)
                    .bg(tokens.citation_bg)
                    .border_1()
                    .border_color(tokens.citation_border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .children(step_labels.into_iter().map(|(idx, name)| {
                                let active = idx == step_val;
                                let done = idx < step_val;
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_full_style(cx)
                                    .bg(if active {
                                        theme.primary
                                    } else if done {
                                        tokens.citation_highlight_bg
                                    } else {
                                        theme.background
                                    })
                                    .text_xs()
                                    .text_color(if active {
                                        theme.primary_foreground
                                    } else if done {
                                        tokens.cobalt_text
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(format!("{idx}. {name}"))
                            })),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Spinner::new().xsmall())
                            .child(
                                ShimmerText::new(format!(
                                    "阶段 {step_val}/{total_steps_val} · {msg}"
                                ))
                                .id("gen-stage-shimmer")
                                .text_xs()
                                .text_color(tokens.cobalt_text),
                            ),
                    ),
            )
        } else {
            None
        };

        let error_box = self.studio.error.clone().map(|err| {
            v_flex()
                .w_full()
                .p_3()
                .gap_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.danger.alpha(0.45))
                .bg(theme.danger.alpha(0.08))
                .child(div().text_xs().text_color(theme.danger).child(err))
                .child(
                    h_flex().justify_end().child(
                        Button::new("gen-open-settings")
                            .ghost()
                            .xsmall()
                            .label("前往设置")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(SourcesEvent::OpenSettings);
                            })),
                    ),
                )
        });

        let form_scroll = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("考点范围与题库名称"),
                    )
                    .child(
                        Input::new(&self.studio.topic_input)
                            .small()
                            .disabled(is_running)
                            .aria_label("出题考点范围"),
                    )
                    .child(
                        Input::new(&self.studio.bank_name_input)
                            .small()
                            .disabled(is_running)
                            .aria_label("新题库名称"),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.muted_foreground)
                                    .child("题型与数量配额"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(tokens.cobalt_text)
                                    .child(format!("合计 {total} 题")),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(stepper(
                                "gen-s",
                                "单选题",
                                self.studio.single_count,
                                |v, d| {
                                    v.studio.single_count =
                                        (v.studio.single_count as isize + d).clamp(0, 30) as usize;
                                },
                            ))
                            .child(stepper(
                                "gen-m",
                                "多选题",
                                self.studio.multiple_count,
                                |v, d| {
                                    v.studio.multiple_count = (v.studio.multiple_count as isize + d)
                                        .clamp(0, 30)
                                        as usize;
                                },
                            ))
                            .child(stepper(
                                "gen-j",
                                "判断题",
                                self.studio.judge_count,
                                |v, d| {
                                    v.studio.judge_count =
                                        (v.studio.judge_count as isize + d).clamp(0, 30) as usize;
                                },
                            ))
                            .child(stepper(
                                "gen-fb",
                                "填空题",
                                self.studio.fill_blank_count,
                                |v, d| {
                                    v.studio.fill_blank_count =
                                        (v.studio.fill_blank_count as isize + d).clamp(0, 30)
                                            as usize;
                                },
                            ))
                            .child(stepper(
                                "gen-sa",
                                "简答 / 闪卡",
                                self.studio.short_answer_count,
                                |v, d| {
                                    v.studio.short_answer_count =
                                        (v.studio.short_answer_count as isize + d).clamp(0, 30)
                                            as usize;
                                },
                            )),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("目标难度"),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .children(["基础", "中等", "进阶"].into_iter().map(|diff| {
                                let active = self.studio.difficulty == diff;
                                Button::new(SharedString::from(format!("gen-diff-{diff}")))
                                    .small()
                                    .outline()
                                    .selected(active)
                                    .aria_selected(active)
                                    .label(diff)
                                    .disabled(is_running)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.studio.difficulty = diff.to_string();
                                        cx.notify();
                                    }))
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_2p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("命题依据"),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.foreground)
                                    .child(format!("参考已勾选资料（{enabled_count} 份）")),
                            )
                            .child(
                                Switch::new("gen-sw-sources")
                                    .checked(self.studio.use_sources)
                                    .disabled(is_running)
                                    .on_change(cx.listener(|this, val, _, cx| {
                                        this.studio.use_sources = *val;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.foreground)
                                    .child("联网检索补充背景"),
                            )
                            .child(
                                Switch::new("gen-sw-web")
                                    .checked(self.studio.use_web)
                                    .disabled(is_running)
                                    .on_change(cx.listener(|this, val, _, cx| {
                                        this.studio.use_web = *val;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(progress_box, |this, el| this.child(el))
            .when_some(error_box, |this, el| this.child(el));

        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface)
            .when(is_running, |row| {
                row.child(
                    Button::new("gen-cancel-btn")
                        .outline()
                        .small()
                        .icon(LucideIcon::Square)
                        .label("取消")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_quiz_generation(cx);
                        })),
                )
            })
            .child(
                Button::new("gen-submit-btn")
                    .primary()
                    .small()
                    .icon(CheckpointIcon::QuizSpark)
                    .label(format!("生成待审阅草稿（{total} 题）"))
                    .loading(is_running)
                    .disabled(is_running || total == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_quiz_generation(cx);
                    })),
            );

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(form_scroll)
            .child(footer)
            .into_any_element()
    }

    fn render_draft_review_body(&mut self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);
        let StudioStage::Review(draft) = &self.studio.stage else {
            return v_flex().into_any_element();
        };

        let total_generated = draft.questions.len();
        let selected_count = self.studio.selected_draft_indices.len();
        let dropped_duplicates = draft.dropped_duplicates;
        let skipped_invalid = draft.skipped_invalid;
        let warnings = draft.warnings.clone();
        let questions = draft.questions.clone();
        let saving = self.studio.saving;

        let summary_bar = v_flex()
            .w_full()
            .px_4()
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
                    .flex_wrap()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(format!(
                                        "生成 {total_generated} 题 · 已选 {selected_count} 题"
                                    )),
                            )
                            .when(dropped_duplicates > 0, |row| {
                                row.child(
                                    Tag::secondary()
                                        .rounded_full()
                                        .child(format!("去重 {dropped_duplicates}")),
                                )
                            })
                            .when(skipped_invalid > 0, |row| {
                                row.child(
                                    Tag::secondary()
                                        .rounded_full()
                                        .child(format!("跳过无效 {skipped_invalid}")),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("gen-draft-select-all")
                                    .ghost()
                                    .xsmall()
                                    .label("全选")
                                    .disabled(saving)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.studio.selected_draft_indices =
                                            (0..total_generated).collect();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("gen-draft-invert")
                                    .ghost()
                                    .xsmall()
                                    .label("反选")
                                    .disabled(saving)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next: HashSet<usize> = (0..total_generated)
                                            .filter(|ix| {
                                                !this.studio.selected_draft_indices.contains(ix)
                                            })
                                            .collect();
                                        this.studio.selected_draft_indices = next;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                Input::new(&self.studio.bank_name_input)
                    .small()
                    .disabled(saving)
                    .aria_label("保存后的新题库名称"),
            )
            .when(!warnings.is_empty(), |box_el| {
                let mut warn_list = v_flex()
                    .w_full()
                    .p_2()
                    .gap_1()
                    .rounded(theme.radius * 0.75)
                    .bg(theme.warning.alpha(0.10))
                    .border_1()
                    .border_color(theme.warning.alpha(0.35));
                for w in warnings.into_iter().take(4) {
                    warn_list = warn_list.child(
                        div()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(format!("提示：{w}")),
                    );
                }
                box_el.child(warn_list)
            })
            .when_some(self.studio.error.clone(), |box_el, err| {
                box_el.child(div().text_xs().text_color(theme.danger).child(err))
            });

        let mut cards = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_3()
            .gap_3();

        for (ix, q) in questions.into_iter().enumerate() {
            let checked = self.studio.selected_draft_indices.contains(&ix);
            let qid = q.id.clone();
            let norm_ans: HashSet<String> = q.normalized_answer().into_iter().collect();

            let mut card = v_flex()
                .w_full()
                .p_3()
                .gap_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(if checked {
                    tokens.citation_border
                } else {
                    theme.border
                })
                .bg(if checked {
                    theme.background
                } else {
                    tokens.subtle_surface.opacity(0.6)
                })
                .when(!checked, |el| el.opacity(0.62))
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
                                    Checkbox::new(SharedString::from(format!(
                                        "draft-chk-{qid}-{ix}"
                                    )))
                                    .checked(checked)
                                    .disabled(saving)
                                    .accessibility_label(format!(
                                        "保留第 {} 题：{}",
                                        ix + 1,
                                        q.stem.chars().take(24).collect::<String>()
                                    ))
                                    .on_click(cx.listener(move |this, next_checked, _, cx| {
                                        if *next_checked {
                                            this.studio.selected_draft_indices.insert(ix);
                                        } else {
                                            this.studio.selected_draft_indices.remove(&ix);
                                        }
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    Tag::secondary()
                                        .rounded(theme.radius * 0.5)
                                        .child(q.question_type.short_label()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(format!("#{} · {}", ix + 1, q.difficulty)),
                                ),
                        )
                        .when(!q.chapter.trim().is_empty(), |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .max_w(rems(9.0))
                                    .child(q.chapter.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .line_height(rems(1.45))
                        .text_color(theme.foreground)
                        .child(q.stem.clone()),
                );

            // Options or text answer
            if q.question_type.is_objective() && !q.options.is_empty() {
                let mut opts_box = v_flex().gap_1().pl_1();
                for (key, val) in q.ordered_options() {
                    let is_ans = norm_ans.contains(&key.trim().to_uppercase());
                    opts_box = opts_box.child(
                        h_flex()
                            .items_start()
                            .gap_1p5()
                            .px_2()
                            .py_0p5()
                            .rounded(theme.radius * 0.5)
                            .when(is_ans, |el| el.bg(tokens.selected_option_bg))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(if is_ans {
                                        tokens.cobalt_text
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(format!("{key}.")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(if is_ans {
                                        tokens.cobalt_text
                                    } else {
                                        theme.foreground
                                    })
                                    .child(val.to_string()),
                            ),
                    );
                }
                card = card.child(opts_box);
            } else {
                let ans_label = match q.question_type {
                    QuestionType::FillBlank => "参考填空",
                    QuestionType::ShortAnswer => "核心要点",
                    _ => "参考答案",
                };
                card = card.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(theme.radius * 0.5)
                        .bg(tokens.selected_option_bg)
                        .text_xs()
                        .text_color(tokens.cobalt_text)
                        .child(format!("{ans_label}：{}", q.answer_display())),
                );
            }

            if !q.explanation.trim().is_empty() {
                card = card.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(theme.radius * 0.5)
                        .bg(tokens.subtle_surface)
                        .text_xs()
                        .line_height(rems(1.4))
                        .text_color(theme.muted_foreground)
                        .child(format!("解析：{}", q.explanation.trim())),
                );
            }

            // Clickable CitationChips to verify source passages in SourceInspectorView
            if !q.source_refs.is_empty() {
                let mut chips_row = h_flex().w_full().gap_1p5().flex_wrap().pt_0p5();
                for (ref_ix, anchor) in q.source_refs.iter().enumerate() {
                    let loc = SourceLocationRef::from(anchor);
                    let chip_id = SharedString::from(format!("draft-cite-{qid}-{ix}-{ref_ix}"));
                    chips_row = chips_row.child(
                        CitationChip::new(
                            chip_id,
                            format!("S{}", ref_ix + 1),
                            anchor.source_name.clone(),
                            anchor.location.clone(),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_chunk(loc.clone(), cx);
                            cx.emit(SourcesEvent::InspectSource(loc.clone()));
                        })),
                    );
                }
                card = card.child(chips_row);
            }

            cards = cards.child(card);
        }

        let has_existing_banks = !self.workspace_banks.is_empty();
        let banks_for_menu = self.workspace_banks.clone();
        let entity_for_menu = cx.entity();

        let footer = v_flex()
            .w_full()
            .px_4()
            .py_3()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Button::new("gen-discard-draft")
                            .ghost()
                            .small()
                            .label("放弃草稿")
                            .disabled(saving)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.discard_draft(cx);
                            })),
                    )
                    .child(
                        Button::new("gen-save-new-bank")
                            .primary()
                            .small()
                            .icon(LucideIcon::Check)
                            .label(format!("保存为新题库（{selected_count} 题）"))
                            .loading(saving)
                            .disabled(selected_count == 0 || saving)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.commit_draft_as_new_bank(cx);
                            })),
                    ),
            )
            .when(has_existing_banks, |el| {
                el.child(
                    h_flex().w_full().justify_end().child(
                        Button::new("gen-append-bank")
                            .outline()
                            .small()
                            .icon(LucideIcon::FolderPlus)
                            .label("追加到现有题库")
                            .disabled(selected_count == 0 || saving)
                            .dropdown_menu(move |mut menu, _, _| {
                                for bank in &banks_for_menu {
                                    let bid = bank.id.clone();
                                    let entity = entity_for_menu.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(format!(
                                                "{}（{} 题）",
                                                bank.name, bank.question_count
                                            ))
                                            .icon(LucideIcon::BookOpen)
                                            .on_click(move |_, _, cx| {
                                                let bid = bid.clone();
                                                entity.update(cx, |view, cx| {
                                                    view.commit_draft_append_to_bank(bid, cx);
                                                });
                                            }),
                                        );
                                }
                                menu
                            }),
                    ),
                )
            });

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(summary_bar)
            .child(cards)
            .child(footer)
            .into_any_element()
    }
}

fn collect_existing_stems(
    store: &checkpoint_core::LocalStore,
    ws_id: &str,
    max_stems: usize,
) -> Vec<String> {
    let mut stems = Vec::new();
    let Ok(banks) = store.list_banks_in_workspace(ws_id) else {
        return stems;
    };
    for meta in banks {
        if let Ok(bank) = store.load_bank_in_workspace(ws_id, &meta.id) {
            for q in bank.questions {
                let s = q.stem.trim();
                if !s.is_empty() {
                    stems.push(s.to_string());
                    if stems.len() >= max_stems {
                        return stems;
                    }
                }
            }
        }
    }
    stems
}

fn collect_balanced_source_chunks(
    store: &checkpoint_core::LocalStore,
    ws_id: &str,
    max_chunks: usize,
) -> Vec<RetrievedChunk> {
    let all = store.load_all_sources(ws_id).unwrap_or_default();
    let enabled: Vec<_> = all
        .into_iter()
        .filter(|s| s.meta.enabled_for_ai && !s.chunks.is_empty())
        .collect();
    if enabled.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::with_capacity(max_chunks);
    let mut cursors = vec![0usize; enabled.len()];
    let mut made_progress = true;

    while result.len() < max_chunks && made_progress {
        made_progress = false;
        for (src_ix, src) in enabled.iter().enumerate() {
            if result.len() >= max_chunks {
                break;
            }
            let cur = cursors[src_ix];
            if cur < src.chunks.len() {
                let chunk = &src.chunks[cur];
                result.push(RetrievedChunk {
                    source_id: chunk.source_id.clone(),
                    source_name: chunk.source_name.clone(),
                    chunk_id: chunk.id.clone(),
                    location: chunk.location.clone(),
                    text: chunk.text.clone(),
                    score: 1.0,
                    page_or_slide: chunk.page_or_slide,
                    section_path: chunk.section_path.clone(),
                });
                cursors[src_ix] += 1;
                made_progress = true;
            }
        }
    }
    result
}
