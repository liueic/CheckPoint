use checkpoint_ai::{
    AiStreamEvent, AiStreamHandle, ChatGrounding, QuestionAiContext, embed_texts,
    general_quick_prompts, quick_prompts, start_streaming_chat_with_grounding,
};
use checkpoint_core::{
    AiChatMessage, AiConfig, AiRole, ChatThread, CitationRecord, EmbeddingConfig, LocalStore,
    WebSearchConfig, new_notebook_thread_id, safe_question_thread_id,
};
use checkpoint_ui::{
    CheckpointIcon, CheckpointIllustration, CheckpointThemeTokens, CitationChip, EmptyStateView,
};
use chrono::Utc;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    message_scroller::{MessageScroller, MessageScrollerState},
    shimmer::ShimmerText,
    tag::Tag,
    text::TextView,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Focusable as _,
    IntoElement, ParentElement as _, Render, SharedString, StyleRefinement, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px, rems,
};
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const STREAM_THROTTLE_INTERVAL: Duration = Duration::from_millis(60);
const LOCAL_RETRIEVAL_LIMIT: usize = 6;

#[derive(Debug, Clone)]
pub enum AssistantEvent {
    InspectCitation(CitationRecord),
    GenerateQuizFromReply { topic: String, context: String },
    OpenSettings,
}

pub struct AssistantView {
    config: AiConfig,
    web_config: WebSearchConfig,
    embedding_config: EmbeddingConfig,
    store: Option<LocalStore>,
    workspace_id: Option<String>,
    workspace_name: Option<String>,
    enabled_source_count: usize,
    use_local_sources: bool,
    strict_source_only: bool,
    use_web_search: bool,
    bank_id: Option<String>,
    question_ctx: Option<QuestionAiContext>,
    workspace_threads: Vec<ChatThread>,
    active_thread_id: Option<String>,
    active_thread_title: String,
    messages: Vec<AiChatMessage>,
    expanded_reasoning: HashSet<String>,
    streaming_reasoning_expanded: bool,
    last_unreferenced_citations: Vec<CitationRecord>,
    last_unreferenced_msg_id: Option<String>,
    show_unreferenced_citations: bool,
    last_truncated_msg_id: Option<String>,
    copied_msg_id: Option<String>,
    streaming_status: Option<String>,
    streaming_reasoning: String,
    streaming_buffer: String,
    streaming: bool,
    stream_seq: u64,
    last_stream_notify: Option<Instant>,
    error_message: Option<String>,
    retrieval_cancel: Option<Arc<AtomicBool>>,
    active_handle: Option<AiStreamHandle>,
    scroller_state: Entity<MessageScrollerState>,
    input: Entity<InputState>,
    _stream_task: Option<Task<()>>,
    _flush_task: Option<Task<()>>,
    _copy_reset_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AssistantEvent> for AssistantView {}

impl AssistantView {
    pub fn new(config: AiConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入问题，Enter 发送…"));
        let scroller_state = cx.new(|cx| MessageScrollerState::new(0, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: false,
                    ..
                }
            ) {
                this.send_from_input(window, cx);
            }
        });

        Self {
            config,
            web_config: WebSearchConfig::default(),
            embedding_config: EmbeddingConfig::default(),
            store: None,
            workspace_id: None,
            workspace_name: None,
            enabled_source_count: 0,
            use_local_sources: true,
            strict_source_only: false,
            use_web_search: false,
            bank_id: None,
            question_ctx: None,
            workspace_threads: Vec::new(),
            active_thread_id: Some(new_notebook_thread_id()),
            active_thread_title: "新对话".to_string(),
            messages: Vec::new(),
            expanded_reasoning: HashSet::new(),
            streaming_reasoning_expanded: false,
            last_unreferenced_citations: Vec::new(),
            last_unreferenced_msg_id: None,
            show_unreferenced_citations: false,
            last_truncated_msg_id: None,
            copied_msg_id: None,
            streaming_status: None,
            streaming_reasoning: String::new(),
            streaming_buffer: String::new(),
            streaming: false,
            stream_seq: 0,
            last_stream_notify: None,
            error_message: None,
            retrieval_cancel: None,
            active_handle: None,
            scroller_state,
            input,
            _stream_task: None,
            _flush_task: None,
            _copy_reset_task: None,
            _subscriptions: vec![sub],
        }
    }

    pub fn set_config(&mut self, config: AiConfig, cx: &mut Context<Self>) {
        self.config = config;
        cx.notify();
    }

    pub fn set_web_search_config(&mut self, web_config: WebSearchConfig, cx: &mut Context<Self>) {
        self.web_config = web_config;
        cx.notify();
    }

    pub fn set_embedding_config(&mut self, emb_config: EmbeddingConfig, cx: &mut Context<Self>) {
        self.embedding_config = emb_config;
        cx.notify();
    }

    pub fn set_workspace_context(
        &mut self,
        store: LocalStore,
        workspace_id: Option<String>,
        workspace_name: Option<String>,
        enabled_source_count: usize,
        cx: &mut Context<Self>,
    ) {
        let ws_changed = self.workspace_id != workspace_id || self.store.is_none();
        self.store = Some(store);
        self.workspace_id = workspace_id;
        self.workspace_name = workspace_name;
        self.enabled_source_count = enabled_source_count;

        if ws_changed {
            self.stop_streaming(cx);
            self.refresh_workspace_threads();
            if self.question_ctx.is_some() {
                self.load_question_thread_from_store(cx);
            } else {
                self.load_latest_notebook_thread_or_new(cx);
            }
        }
        cx.notify();
    }

    pub fn set_question_context(
        &mut self,
        bank_id: Option<String>,
        ctx: Option<QuestionAiContext>,
        cx: &mut Context<Self>,
    ) {
        let same_context = match (&self.question_ctx, &ctx) {
            (Some(a), Some(b)) => a.question.id == b.question.id && self.bank_id == bank_id,
            (None, None) => true,
            _ => false,
        };

        if same_context {
            self.question_ctx = ctx;
            cx.notify();
            return;
        }

        self.stop_streaming(cx);
        self.bank_id = bank_id;
        self.question_ctx = ctx;
        self.clear_transient_state();

        if self.question_ctx.is_some() {
            self.load_question_thread_from_store(cx);
        } else {
            self.refresh_workspace_threads();
            self.load_latest_notebook_thread_or_new(cx);
        }
        cx.notify();
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fh = self.input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
    }

    pub fn messages(&self) -> &[AiChatMessage] {
        &self.messages
    }

    pub fn active_thread_id(&self) -> Option<&str> {
        self.active_thread_id.as_deref()
    }

    pub fn is_streaming(&self) -> bool {
        self.streaming
    }

    pub fn strict_source_only(&self) -> bool {
        self.strict_source_only
    }

    pub fn has_question_context(&self) -> bool {
        self.question_ctx.is_some()
    }

    fn clear_transient_state(&mut self) {
        self.error_message = None;
        self.expanded_reasoning.clear();
        self.streaming_reasoning_expanded = false;
        self.last_unreferenced_citations.clear();
        self.last_unreferenced_msg_id = None;
        self.show_unreferenced_citations = false;
        self.last_truncated_msg_id = None;
    }

    fn scroller_row_count(&self) -> usize {
        self.messages.len()
            + usize::from(self.streaming)
            + usize::from(self.error_message.is_some())
    }

    fn reset_scroller(&self, scroll_to_end: bool, cx: &mut Context<Self>) {
        let count = self.scroller_row_count();
        self.scroller_state.update(cx, |state, cx| {
            state.reset(count, cx);
            if scroll_to_end && count > 0 {
                state.scroll_to_end(cx);
            }
        });
    }

    fn sync_scroller_count(&self, scroll_to_end: bool, cx: &mut Context<Self>) {
        let target = self.scroller_row_count();
        self.scroller_state.update(cx, |state, cx| {
            let current = state.item_count();
            let was_following = state.is_following_tail();
            if target > current {
                state.append(target - current, cx);
            } else if target < current {
                state.splice(target..current, 0, cx);
            } else if target > 0 {
                state.remeasure_items(target - 1..target, cx);
            }
            if (scroll_to_end || was_following) && target > 0 {
                state.scroll_to_end(cx);
            }
        });
    }

    fn remeasure_row(&self, row_ix: usize, cx: &mut Context<Self>) {
        self.scroller_state.update(cx, |state, cx| {
            if row_ix < state.item_count() {
                state.remeasure_items(row_ix..row_ix + 1, cx);
            }
        });
    }

    fn remeasure_streaming_row(&self, cx: &mut Context<Self>) {
        if !self.streaming {
            return;
        }
        let ix = self.messages.len();
        self.scroller_state.update(cx, |state, cx| {
            let count = state.item_count();
            if ix < count {
                let following = state.is_following_tail();
                state.remeasure_items(ix..ix + 1, cx);
                if following {
                    state.scroll_to_end(cx);
                }
            }
        });
    }

    fn notify_stream_throttled(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let should_notify_now = self.last_stream_notify.is_none_or(|prev| {
            now.saturating_duration_since(prev) >= STREAM_THROTTLE_INTERVAL
        });
        if should_notify_now {
            self.last_stream_notify = Some(now);
            self._flush_task = None;
            self.remeasure_streaming_row(cx);
            cx.notify();
        } else if self._flush_task.is_none() {
            let elapsed = self
                .last_stream_notify
                .map(|t| now.saturating_duration_since(t))
                .unwrap_or(Duration::ZERO);
            let wait = STREAM_THROTTLE_INTERVAL.saturating_sub(elapsed);
            let seq = self.stream_seq;
            self._flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |view, cx| {
                    view._flush_task = None;
                    if view.streaming && view.stream_seq == seq {
                        view.last_stream_notify = Some(Instant::now());
                        view.remeasure_streaming_row(cx);
                        cx.notify();
                    }
                });
            }));
        }
    }

    fn refresh_workspace_threads(&mut self) {
        if let (Some(store), Some(ws_id)) = (&self.store, &self.workspace_id) {
            self.workspace_threads = store.list_chat_threads(ws_id).unwrap_or_default();
        } else {
            self.workspace_threads.clear();
        }
    }

    fn load_question_thread_from_store(&mut self, cx: &mut Context<Self>) {
        let Some(qctx) = &self.question_ctx else {
            return;
        };
        let qid = qctx.question.id.clone();
        let bank_key = self.bank_id.as_deref().unwrap_or("default");
        let thread_id = safe_question_thread_id(bank_key, &qid);
        let default_title = format!("题目 {qid} 对话");

        let loaded_thread = if let (Some(store), Some(ws_id)) = (&self.store, &self.workspace_id) {
            match store.load_chat_thread(ws_id, &thread_id) {
                Ok(Some(thread)) => Some(thread),
                _ => {
                    // Graceful legacy fallback if progress still has unmigrated ai_chats.
                    self.bank_id.as_deref().and_then(|bid| {
                        let progress = store.load_progress_in_workspace(ws_id, bid);
                        let legacy = progress.ai_chats.get(&qid)?.clone();
                        if legacy.is_empty() {
                            return None;
                        }
                        let updated_at = legacy
                            .last()
                            .map(|m| m.created_at)
                            .unwrap_or_else(Utc::now);
                        Some(ChatThread {
                            id: thread_id.clone(),
                            workspace_id: ws_id.clone(),
                            title: default_title.clone(),
                            question_id: Some(qid.clone()),
                            messages: legacy,
                            updated_at,
                        })
                    })
                }
            }
        } else {
            None
        };

        self.active_thread_id = Some(thread_id);
        match loaded_thread {
            Some(thread) => {
                self.active_thread_title = if thread.title.trim().is_empty() {
                    default_title
                } else {
                    thread.title
                };
                self.messages = thread.messages;
            }
            None => {
                self.active_thread_title = default_title;
                self.messages.clear();
            }
        }
        self.reset_scroller(true, cx);
    }

    fn load_latest_notebook_thread_or_new(&mut self, cx: &mut Context<Self>) {
        if let Some(latest) = self
            .workspace_threads
            .iter()
            .find(|t| t.question_id.is_none())
            .cloned()
        {
            self.active_thread_id = Some(latest.id);
            self.active_thread_title = if latest.title.trim().is_empty() {
                "学科对话".to_string()
            } else {
                latest.title
            };
            self.messages = latest.messages;
        } else {
            self.active_thread_id = Some(new_notebook_thread_id());
            self.active_thread_title = "新对话".to_string();
            self.messages.clear();
        }
        self.reset_scroller(true, cx);
    }

    fn detach_question_context(&mut self, cx: &mut Context<Self>) {
        if self.question_ctx.is_none() {
            return;
        }
        self.stop_streaming(cx);
        self.question_ctx = None;
        self.bank_id = None;
        self.clear_transient_state();
        self.refresh_workspace_threads();
        self.load_latest_notebook_thread_or_new(cx);
        cx.notify();
    }

    fn start_new_notebook_thread(&mut self, cx: &mut Context<Self>) {
        self.stop_streaming(cx);
        self.question_ctx = None;
        self.bank_id = None;
        self.clear_transient_state();
        self.active_thread_id = Some(new_notebook_thread_id());
        self.active_thread_title = "新对话".to_string();
        self.messages.clear();
        self.reset_scroller(false, cx);
        cx.notify();
    }

    fn select_workspace_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if self.active_thread_id.as_deref() == Some(thread_id) && self.question_ctx.is_none() {
            return;
        }
        self.stop_streaming(cx);
        self.question_ctx = None;
        self.bank_id = None;
        self.clear_transient_state();

        let loaded = if let (Some(store), Some(ws_id)) = (&self.store, &self.workspace_id) {
            store.load_chat_thread(ws_id, thread_id).ok().flatten()
        } else {
            None
        }
        .or_else(|| {
            self.workspace_threads
                .iter()
                .find(|t| t.id == thread_id)
                .cloned()
        });

        if let Some(thread) = loaded {
            self.active_thread_id = Some(thread.id);
            self.active_thread_title = if thread.title.trim().is_empty() {
                "学科对话".to_string()
            } else {
                thread.title
            };
            self.messages = thread.messages;
            self.reset_scroller(true, cx);
        }
        cx.notify();
    }

    fn clear_or_delete_current_thread(&mut self, cx: &mut Context<Self>) {
        self.stop_streaming(cx);
        self.clear_transient_state();

        if let (Some(store), Some(ws_id), Some(tid)) =
            (&self.store, &self.workspace_id, self.active_thread_id.clone())
        {
            let _ = store.delete_chat_thread(ws_id, &tid);
            self.workspace_threads.retain(|t| t.id != tid);
        }

        if self.question_ctx.is_some() {
            self.messages.clear();
            self.reset_scroller(false, cx);
        } else {
            self.load_latest_notebook_thread_or_new(cx);
        }
        cx.notify();
    }

    fn persist_active_thread(&mut self) {
        let (Some(store), Some(ws_id)) = (&self.store, &self.workspace_id) else {
            return;
        };
        let thread_id = match (&self.question_ctx, &self.active_thread_id) {
            (Some(qctx), _) => {
                let bank_key = self.bank_id.as_deref().unwrap_or("default");
                let id = safe_question_thread_id(bank_key, &qctx.question.id);
                self.active_thread_id = Some(id.clone());
                id
            }
            (None, Some(id)) => id.clone(),
            (None, None) => {
                let id = new_notebook_thread_id();
                self.active_thread_id = Some(id.clone());
                id
            }
        };

        if self.messages.is_empty() {
            let _ = store.delete_chat_thread(ws_id, &thread_id);
            self.workspace_threads.retain(|t| t.id != thread_id);
            return;
        }

        if let Some(qctx) = &self.question_ctx {
            self.active_thread_title = format!("题目 {} 对话", qctx.question.id);
        } else if self.active_thread_title.trim().is_empty() || self.active_thread_title == "新对话"
        {
            if let Some(first_user) = self.messages.iter().find(|m| m.role == AiRole::User) {
                let first_line = first_user
                    .content
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("学科对话")
                    .trim();
                self.active_thread_title = truncate_label(first_line, 24);
            } else {
                self.active_thread_title = "学科对话".to_string();
            }
        }

        let thread = ChatThread {
            id: thread_id.clone(),
            workspace_id: ws_id.clone(),
            title: self.active_thread_title.clone(),
            question_id: self.question_ctx.as_ref().map(|q| q.question.id.clone()),
            messages: self.messages.clone(),
            updated_at: Utc::now(),
        };

        let _ = store.save_chat_thread(ws_id, &thread);
        self.workspace_threads.retain(|t| t.id != thread_id);
        self.workspace_threads.insert(0, thread);
    }

    fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.retrieval_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(handle) = self.active_handle.take() {
            handle.cancel();
        }
        self._stream_task = None;
        self._flush_task = None;
        self.last_stream_notify = None;
        self.streaming_status = None;
        self.stream_seq = self.stream_seq.wrapping_add(1);

        if self.streaming {
            self.streaming = false;
            let partial_content = std::mem::take(&mut self.streaming_buffer);
            let partial_reasoning = std::mem::take(&mut self.streaming_reasoning);
            if !partial_content.trim().is_empty() || !partial_reasoning.trim().is_empty() {
                let reasoning =
                    (!partial_reasoning.trim().is_empty()).then_some(partial_reasoning);
                self.commit_assistant_message(partial_content, reasoning, Vec::new());
            }
            self.sync_scroller_count(false, cx);
        } else {
            self.streaming_buffer.clear();
            self.streaming_reasoning.clear();
        }
    }

    fn commit_assistant_message(
        &mut self,
        content: String,
        reasoning: Option<String>,
        citations: Vec<CitationRecord>,
    ) -> String {
        let mut msg = AiChatMessage::new(AiRole::Assistant, content);
        msg.reasoning = reasoning;
        msg.citations = citations;
        let msg_id = msg.id.clone();
        self.messages.push(msg);
        self.persist_active_thread();
        msg_id
    }

    fn send_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.input.read(cx).value().trim().to_string();
        if prompt.is_empty() || self.streaming {
            return;
        }
        self.input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.send_prompt(prompt, cx);
    }

    pub fn send_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.streaming {
            return;
        }
        if !self.config.is_configured() {
            self.error_message =
                Some("尚未配置 AI 接口，请先在「设置」中填写 Base URL 与模型。".to_string());
            self.sync_scroller_count(true, cx);
            cx.notify();
            return;
        }
        if self.use_web_search && !self.web_config.is_configured() {
            self.error_message = Some(
                "已开启联网搜索，但尚未在「设置 → 联网搜索」中配置 Tavily / Brave / SearXNG。"
                    .to_string(),
            );
            self.sync_scroller_count(true, cx);
            cx.notify();
            return;
        }

        let history_before = self.messages.clone();
        self.error_message = None;
        self.last_unreferenced_citations.clear();
        self.last_unreferenced_msg_id = None;
        self.show_unreferenced_citations = false;
        self.last_truncated_msg_id = None;

        self.messages.push(AiChatMessage::new(AiRole::User, prompt.clone()));
        self.persist_active_thread();

        self.stream_seq = self.stream_seq.wrapping_add(1);
        let seq = self.stream_seq;
        self.streaming = true;
        self.streaming_buffer.clear();
        self.streaming_reasoning.clear();
        self.streaming_reasoning_expanded = false;
        self.last_stream_notify = None;
        self._flush_task = None;

        let should_retrieve_local = self.use_local_sources
            && self.enabled_source_count > 0
            && self.store.is_some()
            && self.workspace_id.is_some();

        self.streaming_status = Some(if should_retrieve_local {
            format!("正在检索本学科 {} 份资料…", self.enabled_source_count)
        } else if self.use_web_search {
            "正在联网搜索相关资料…".to_string()
        } else {
            "正在思考并组织解析…".to_string()
        });

        let retrieval_cancel = Arc::new(AtomicBool::new(false));
        self.retrieval_cancel = Some(retrieval_cancel.clone());
        self.sync_scroller_count(true, cx);

        let ai_config = self.config.clone();
        let emb_config = self.embedding_config.clone();
        let web_search = self.use_web_search.then(|| self.web_config.clone());
        let strict_source_only = self.strict_source_only;
        let workspace_name = self.workspace_name.clone();
        let question_ctx = self.question_ctx.clone();
        let store_opt = self.store.clone();
        let ws_id_opt = self.workspace_id.clone();

        let task = cx.spawn(async move |this, cx| {
            // Phase 1: Fully async hybrid retrieval (optional embedding + RRF / BM25) off UI thread.
            let local_chunks = if should_retrieve_local
                && let (Some(store), Some(ws_id)) = (store_opt, ws_id_opt)
            {
                let query = match &question_ctx {
                    Some(qctx) => format!("{} {}", qctx.question.stem, prompt),
                    None => prompt.clone(),
                };
                let emb_cfg = emb_config.clone();
                let chat_cfg = ai_config.clone();
                let cancel_flag = retrieval_cancel.clone();

                cx.background_executor()
                    .spawn(async move {
                        if cancel_flag.load(Ordering::SeqCst) {
                            return Vec::new();
                        }
                        let query_embedding = if emb_cfg.is_configured(&chat_cfg) {
                            embed_texts(
                                &emb_cfg,
                                &chat_cfg,
                                std::slice::from_ref(&query),
                                Some(&cancel_flag),
                            )
                            .ok()
                            .and_then(|mut vecs| vecs.pop())
                        } else {
                            None
                        };
                        if cancel_flag.load(Ordering::SeqCst) {
                            return Vec::new();
                        }
                        store
                            .hybrid_search_workspace_sources(
                                &ws_id,
                                &query,
                                query_embedding.as_deref(),
                                true,
                                LOCAL_RETRIEVAL_LIMIT,
                            )
                            .unwrap_or_default()
                    })
                    .await
            } else {
                Vec::new()
            };

            if retrieval_cancel.load(Ordering::SeqCst) {
                return;
            }

            // Phase 2: Start LLM stream after retrieval completes.
            let rx_opt = this
                .update(cx, |view, cx| {
                    if !view.streaming || view.stream_seq != seq {
                        return None;
                    }
                    view.retrieval_cancel = None;
                    view.streaming_status = Some(if web_search.is_some() {
                        "正在联网搜索相关资料…".to_string()
                    } else {
                        "正在思考并组织解析…".to_string()
                    });

                    let grounding = ChatGrounding {
                        workspace_name,
                        local_chunks,
                        web_search,
                        strict_source_only,
                    };
                    let handle = start_streaming_chat_with_grounding(
                        ai_config,
                        question_ctx,
                        grounding,
                        history_before,
                        prompt,
                    );
                    let rx = handle.receiver.clone();
                    view.active_handle = Some(handle);
                    view.remeasure_streaming_row(cx);
                    cx.notify();
                    Some(rx)
                })
                .ok()
                .flatten();

            let Some(rx) = rx_opt else {
                return;
            };

            // Phase 3: Consume stream events with 60ms throttled UI updates + immediate flush on Done/Error.
            while let Ok(event) = rx.recv().await {
                let keep_going = this
                    .update(cx, |view, cx| {
                        if !view.streaming || view.stream_seq != seq {
                            return false;
                        }
                        match event {
                            AiStreamEvent::Status(msg) => {
                                view.streaming_status = Some(msg);
                                view.remeasure_streaming_row(cx);
                                cx.notify();
                                true
                            }
                            AiStreamEvent::ReasoningDelta(chunk) => {
                                view.streaming_status = None;
                                view.streaming_reasoning.push_str(&chunk);
                                view.notify_stream_throttled(cx);
                                true
                            }
                            AiStreamEvent::Delta(chunk) => {
                                view.streaming_status = None;
                                view.streaming_buffer.push_str(&chunk);
                                view.notify_stream_throttled(cx);
                                true
                            }
                            AiStreamEvent::Done {
                                finish_reason,
                                referenced_citations,
                                unreferenced_citations,
                            } => {
                                view._flush_task = None;
                                view.last_stream_notify = None;
                                view.streaming = false;
                                view.streaming_status = None;
                                view.active_handle = None;
                                view.retrieval_cancel = None;

                                let content = std::mem::take(&mut view.streaming_buffer);
                                let reasoning_raw = std::mem::take(&mut view.streaming_reasoning);
                                let reasoning = (!reasoning_raw.trim().is_empty())
                                    .then_some(reasoning_raw);

                                if !content.trim().is_empty() || reasoning.is_some() {
                                    let msg_id = view.commit_assistant_message(
                                        content,
                                        reasoning,
                                        referenced_citations,
                                    );
                                    if !unreferenced_citations.is_empty() {
                                        view.last_unreferenced_citations = unreferenced_citations;
                                        view.last_unreferenced_msg_id = Some(msg_id.clone());
                                        view.show_unreferenced_citations = false;
                                    }
                                    if finish_reason.as_deref() == Some("length") {
                                        view.last_truncated_msg_id = Some(msg_id);
                                    }
                                }
                                view.sync_scroller_count(false, cx);
                                cx.notify();
                                false
                            }
                            AiStreamEvent::Error(err) => {
                                view._flush_task = None;
                                view.last_stream_notify = None;
                                view.streaming = false;
                                view.streaming_status = None;
                                view.active_handle = None;
                                view.retrieval_cancel = None;

                                let partial_content = std::mem::take(&mut view.streaming_buffer);
                                let partial_reasoning =
                                    std::mem::take(&mut view.streaming_reasoning);
                                if !partial_content.trim().is_empty()
                                    || !partial_reasoning.trim().is_empty()
                                {
                                    let reasoning = (!partial_reasoning.trim().is_empty())
                                        .then_some(partial_reasoning);
                                    view.commit_assistant_message(
                                        partial_content,
                                        reasoning,
                                        Vec::new(),
                                    );
                                }
                                view.error_message = Some(err);
                                view.sync_scroller_count(true, cx);
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);

                if !keep_going {
                    break;
                }
            }

            // Safety finalizer in case the stream channel closed unexpectedly without Done/Error.
            let _ = this.update(cx, |view, cx| {
                if view.streaming && view.stream_seq == seq {
                    view._flush_task = None;
                    view.last_stream_notify = None;
                    view.streaming = false;
                    view.streaming_status = None;
                    view.active_handle = None;
                    view.retrieval_cancel = None;
                    let content = std::mem::take(&mut view.streaming_buffer);
                    let reasoning_raw = std::mem::take(&mut view.streaming_reasoning);
                    if !content.trim().is_empty() || !reasoning_raw.trim().is_empty() {
                        let reasoning =
                            (!reasoning_raw.trim().is_empty()).then_some(reasoning_raw);
                        view.commit_assistant_message(content, reasoning, Vec::new());
                    }
                    view.sync_scroller_count(false, cx);
                    cx.notify();
                }
            });
        });

        self._stream_task = Some(task);
        cx.notify();
    }

    fn regenerate_from_assistant_index(&mut self, assistant_ix: usize, cx: &mut Context<Self>) {
        if self.streaming || assistant_ix >= self.messages.len() {
            return;
        }
        let prev_user = self.messages[..assistant_ix]
            .iter()
            .enumerate()
            .rev()
            .find(|(_, m)| m.role == AiRole::User)
            .map(|(ix, m)| (ix, m.content.clone()));

        let Some((user_ix, prompt)) = prev_user else {
            return;
        };
        self.messages.truncate(user_ix);
        self.clear_transient_state();
        self.persist_active_thread();
        self.reset_scroller(true, cx);
        self.send_prompt(prompt, cx);
    }

    fn copy_message_content(&mut self, msg_id: String, content: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        self.copied_msg_id = Some(msg_id.clone());
        self._copy_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_msg_id.as_deref() == Some(msg_id.as_str()) {
                    view.copied_msg_id = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn emit_generate_quiz_from_message(&self, assistant_ix: usize, cx: &mut Context<Self>) {
        let Some(msg) = self.messages.get(assistant_ix) else {
            return;
        };
        let prev_user = self.messages[..assistant_ix]
            .iter()
            .rev()
            .find(|m| m.role == AiRole::User)
            .map(|m| m.content.trim().to_string());

        let topic = prev_user
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| truncate_label(s.lines().next().unwrap_or(s), 40))
            .or_else(|| {
                self.question_ctx.as_ref().and_then(|qctx| {
                    let t = qctx.question.topic.trim();
                    if !t.is_empty() {
                        Some(t.to_string())
                    } else if !qctx.question.chapter.trim().is_empty() {
                        Some(qctx.question.chapter.trim().to_string())
                    } else {
                        None
                    }
                })
            })
            .or_else(|| self.workspace_name.clone())
            .unwrap_or_else(|| "AI 对话要点".to_string());

        let context = match prev_user {
            Some(q) if !q.is_empty() => format!("【提问】\n{q}\n\n【AI 解答】\n{}", msg.content),
            _ => msg.content.clone(),
        };

        cx.emit(AssistantEvent::GenerateQuizFromReply { topic, context });
    }

    fn toggle_reasoning_expanded(&mut self, msg_id: String, row_ix: usize, cx: &mut Context<Self>) {
        if !self.expanded_reasoning.remove(&msg_id) {
            self.expanded_reasoning.insert(msg_id);
        }
        self.remeasure_row(row_ix, cx);
        cx.notify();
    }

    fn toggle_unreferenced_citations(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        self.show_unreferenced_citations = !self.show_unreferenced_citations;
        self.remeasure_row(row_ix, cx);
        cx.notify();
    }

    fn current_thread_display_title(&self) -> String {
        if let Some(qctx) = &self.question_ctx {
            format!("题目 {}", qctx.question.id)
        } else if self.active_thread_title.trim().is_empty() {
            "新对话".to_string()
        } else {
            self.active_thread_title.clone()
        }
    }

    fn has_persisted_active_thread(&self) -> bool {
        let Some(tid) = self.active_thread_id.as_deref() else {
            return false;
        };
        self.workspace_threads.iter().any(|t| t.id == tid)
    }

    fn render_row(
        view: &Entity<Self>,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let state = view.read(cx);
        let msg_count = state.messages.len();
        let streaming = state.streaming;

        if row_ix < msg_count {
            let msg = state.messages[row_ix].clone();
            let has_prev_user = state.messages[..row_ix]
                .iter()
                .any(|m| m.role == AiRole::User);
            let reasoning_expanded = state.expanded_reasoning.contains(&msg.id);
            let is_copied = state.copied_msg_id.as_deref() == Some(msg.id.as_str());
            let is_truncated = state.last_truncated_msg_id.as_deref() == Some(msg.id.as_str());
            let unreferenced = if state.last_unreferenced_msg_id.as_deref()
                == Some(msg.id.as_str())
                && !state.last_unreferenced_citations.is_empty()
            {
                Some((
                    state.last_unreferenced_citations.clone(),
                    state.show_unreferenced_citations,
                ))
            } else {
                None
            };

            return div()
                .w_full()
                .min_w_0()
                .px_3p5()
                .child(render_message_row(
                    view,
                    row_ix,
                    msg,
                    streaming,
                    has_prev_user,
                    reasoning_expanded,
                    is_copied,
                    is_truncated,
                    unreferenced,
                    cx,
                ))
                .into_any_element();
        }

        if streaming && row_ix == msg_count {
            let status = state
                .streaming_status
                .clone()
                .unwrap_or_else(|| "正在思考并组织解析…".to_string());
            let reasoning = state.streaming_reasoning.clone();
            let reasoning_expanded = state.streaming_reasoning_expanded;
            let buffer = state.streaming_buffer.clone();
            let seq = state.stream_seq;

            return div()
                .w_full()
                .min_w_0()
                .px_3p5()
                .child(render_streaming_row(
                    view,
                    row_ix,
                    seq,
                    status,
                    reasoning,
                    reasoning_expanded,
                    buffer,
                    cx,
                ))
                .into_any_element();
        }

        if let Some(err) = state.error_message.clone() {
            return div()
                .w_full()
                .min_w_0()
                .px_3p5()
                .child(render_error_row(view, err, cx))
                .into_any_element();
        }

        div().into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_message_row(
    view: &Entity<AssistantView>,
    row_ix: usize,
    msg: AiChatMessage,
    streaming: bool,
    has_prev_user: bool,
    reasoning_expanded: bool,
    is_copied: bool,
    is_truncated: bool,
    unreferenced: Option<(Vec<CitationRecord>, bool)>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let tokens = CheckpointThemeTokens::global(cx);

    match msg.role {
        AiRole::User => h_flex()
            .w_full()
            .min_w_0()
            .pl_6()
            .justify_end()
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius_tokens().lg)
                    .bg(tokens.selected_option_bg)
                    .border_1()
                    .border_color(tokens.citation_border)
                    .text_color(theme.foreground)
                    .text_sm()
                    .line_height(rems(1.55))
                    .child(msg.content),
            )
            .into_any_element(),
        AiRole::Assistant => {
            let msg_id = msg.id.clone();
            let md_id = SharedString::from(format!("ai-md-{msg_id}"));
            let reasoning_opt = msg.reasoning.filter(|r| !r.trim().is_empty());
            let citations = msg.citations;
            let content_for_copy = msg.content.clone();

            let weak_for_reason = view.downgrade();
            let weak_for_copy = view.downgrade();
            let weak_for_regen = view.downgrade();
            let weak_for_quiz = view.downgrade();
            let weak_for_continue = view.downgrade();
            let weak_for_unref = view.downgrade();

            let mut card = v_flex()
                .w_full()
                .min_w_0()
                .py_1()
                .gap_2()
                .text_sm();

            // Collapsible DeepSeek / thinking model reasoning disclosure block.
            if let Some(reasoning) = reasoning_opt {
                let char_len = reasoning.chars().count();
                let toggle_id = SharedString::from(format!("ai-reason-toggle-{msg_id}"));
                let reason_md_id = SharedString::from(format!("ai-reason-md-{msg_id}"));
                let msg_id_for_toggle = msg_id.clone();

                let mut block = v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .rounded(theme.radius_tokens().md)
                    .bg(tokens.subtle_surface)
                    .border_1()
                    .border_color(theme.border.opacity(0.7))
                    .px_2p5()
                    .py_1p5()
                    .child(
                        Button::new(toggle_id)
                            .ghost()
                            .xsmall()
                            .icon(if reasoning_expanded {
                                LucideIcon::ChevronDown
                            } else {
                                LucideIcon::ChevronRight
                            })
                            .label(format!("思考过程（{char_len} 字）"))
                            .on_click(move |_, _, cx| {
                                let id = msg_id_for_toggle.clone();
                                let _ = weak_for_reason.update(cx, |v, cx| {
                                    v.toggle_reasoning_expanded(id, row_ix, cx);
                                });
                            }),
                    );

                if reasoning_expanded {
                    block = block.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pl_2p5()
                            .pb_1()
                            .border_l_2()
                            .border_color(tokens.cobalt_text.alpha(0.45))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(TextView::markdown(reason_md_id, reasoning).selectable(true)),
                    );
                }

                card = card.child(block);
            }

            // Main Markdown content keyed by stable msg.id.
            if !msg.content.trim().is_empty() {
                card = card.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .child(TextView::markdown(md_id, msg.content).selectable(true)),
                );
            }

            // Subtle truncation notice when finish_reason == "length".
            if is_truncated {
                card = card.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2p5()
                        .py_1p5()
                        .rounded(theme.radius_tokens().md)
                        .bg(theme.warning.opacity(0.10))
                        .border_1()
                        .border_color(theme.warning.opacity(0.32))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Icon::new(LucideIcon::CircleAlert)
                                        .xsmall()
                                        .text_color(theme.warning),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("输出已达长度上限，内容可能未完整。"),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("ai-continue-{msg_id}")))
                                .ghost()
                                .xsmall()
                                .label("继续生成")
                                .disabled(streaming)
                                .on_click(move |_, _, cx| {
                                    let _ = weak_for_continue.update(cx, |v, cx| {
                                        v.send_prompt(
                                            "请从刚才中断的地方继续补全剩余内容。".to_string(),
                                            cx,
                                        );
                                    });
                                }),
                        ),
                );
            }

            // Persisted clickable citations strip beneath this assistant reply.
            if !citations.is_empty() {
                card = card.child(render_citations_section(
                    view,
                    &msg_id,
                    "ref",
                    "参考来源",
                    &citations,
                    cx,
                ));
            }

            // Subtle collapsible "其他检索参考 (N)" for unreferenced citations on the latest turn.
            if let Some((unref_list, expanded)) = unreferenced {
                let count = unref_list.len();
                let mut unref_box = v_flex().w_full().min_w_0().gap_1p5().child(
                    h_flex().child(
                        Button::new("ai-toggle-unreferenced")
                            .ghost()
                            .xsmall()
                            .icon(if expanded {
                                LucideIcon::ChevronDown
                            } else {
                                LucideIcon::ChevronRight
                            })
                            .label(format!("其他检索参考 ({count})"))
                            .on_click(move |_, _, cx| {
                                let _ = weak_for_unref.update(cx, |v, cx| {
                                    v.toggle_unreferenced_citations(row_ix, cx);
                                });
                            }),
                    ),
                );
                if expanded {
                    unref_box = unref_box.child(render_citation_pills(
                        view,
                        &msg_id,
                        "unref",
                        &unref_list,
                    ));
                }
                card = card.child(unref_box);
            }

            // Quiet message action strip: 复制 / 重新生成 / 据此出题
            let msg_id_for_copy = msg_id.clone();
            let action_bar = h_flex()
                .w_full()
                .items_center()
                .gap_1()
                .pt_1()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    Button::new(SharedString::from(format!("ai-copy-{msg_id}")))
                        .ghost()
                        .xsmall()
                        .icon(if is_copied {
                            LucideIcon::Check
                        } else {
                            LucideIcon::Copy
                        })
                        .label(if is_copied { "已复制" } else { "复制" })
                        .tooltip("复制回答内容")
                        .on_click(move |_, _, cx| {
                            let id = msg_id_for_copy.clone();
                            let text = content_for_copy.clone();
                            let _ = weak_for_copy.update(cx, |v, cx| {
                                v.copy_message_content(id, text, cx);
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("ai-regen-{msg_id}")))
                        .ghost()
                        .xsmall()
                        .icon(LucideIcon::RotateCcw)
                        .label("重新生成")
                        .tooltip("重新生成该条回答")
                        .disabled(streaming || !has_prev_user)
                        .on_click(move |_, _, cx| {
                            let _ = weak_for_regen.update(cx, |v, cx| {
                                v.regenerate_from_assistant_index(row_ix, cx);
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("ai-quiz-{msg_id}")))
                        .ghost()
                        .xsmall()
                        .icon(CheckpointIcon::QuizSpark)
                        .label("据此出题")
                        .tooltip("基于本条回答内容生成练习题")
                        .on_click(move |_, _, cx| {
                            let _ = weak_for_quiz.update(cx, |v, cx| {
                                v.emit_generate_quiz_from_message(row_ix, cx);
                            });
                        }),
                );

            card.child(action_bar).into_any_element()
        }
    }
}

fn render_citations_section(
    view: &Entity<AssistantView>,
    msg_id: &str,
    scope: &str,
    heading: &str,
    citations: &[CitationRecord],
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .pt_1()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(heading.to_string()),
        )
        .child(render_citation_pills(view, msg_id, scope, citations))
}

fn render_citation_pills(
    view: &Entity<AssistantView>,
    msg_id: &str,
    scope: &str,
    citations: &[CitationRecord],
) -> impl IntoElement {
    let mut pills = h_flex().w_full().min_w_0().gap_1p5().flex_wrap();
    for (ix, cite) in citations.iter().enumerate() {
        if cite.source_id.is_some() {
            let weak = view.downgrade();
            let cite_owned = cite.clone();
            let chip_id = SharedString::from(format!("cite-local-{scope}-{msg_id}-{ix}"));
            pills = pills.child(
                CitationChip::new(
                    chip_id,
                    cite.label.clone(),
                    cite.source_name.clone(),
                    cite.location.clone(),
                )
                .quote(cite.quote.clone())
                .on_click(move |_, _, cx| {
                    let target = cite_owned.clone();
                    let _ = weak.update(cx, |_, cx| {
                        cx.emit(AssistantEvent::InspectCitation(target));
                    });
                }),
            );
        } else if let Some(url) = cite.url.clone() {
            let btn_id = SharedString::from(format!("cite-web-{scope}-{msg_id}-{ix}"));
            let label = format!("[{}] {}", cite.label, truncate_label(&cite.source_name, 18));
            pills = pills.child(
                Button::new(btn_id)
                    .outline()
                    .xsmall()
                    .icon(LucideIcon::Globe)
                    .label(label)
                    .tooltip(url.clone())
                    .on_click(move |_, _, cx| {
                        cx.open_url(&url);
                    }),
            );
        } else {
            let chip_id = SharedString::from(format!("cite-other-{scope}-{msg_id}-{ix}"));
            pills = pills.child(
                CitationChip::new(
                    chip_id,
                    cite.label.clone(),
                    cite.source_name.clone(),
                    cite.location.clone(),
                )
                .quote(cite.quote.clone()),
            );
        }
    }
    pills
}

#[allow(clippy::too_many_arguments)]
fn render_streaming_row(
    view: &Entity<AssistantView>,
    row_ix: usize,
    stream_seq: u64,
    status_text: String,
    reasoning: String,
    reasoning_expanded: bool,
    buffer: String,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let tokens = CheckpointThemeTokens::global(cx);
    let weak = view.downgrade();
    let has_reasoning = !reasoning.trim().is_empty();
    let has_content = !buffer.trim().is_empty();

    let mut card = v_flex()
        .w_full()
        .min_w_0()
        .py_1()
        .gap_2()
        .text_sm();

    if !has_content && !has_reasoning {
        card = card.child(
            h_flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(
                    Icon::new(CheckpointIcon::QuizSpark)
                        .xsmall()
                        .text_color(tokens.cobalt_text),
                )
                .child(ShimmerText::new(status_text).id("ai-thinking")),
        );
    }

    if has_reasoning {
        let char_len = reasoning.chars().count();
        let label = if has_content {
            format!("思考过程（{char_len} 字）")
        } else {
            format!("正在深度思考（{char_len} 字）…")
        };
        let mut r_block = v_flex()
            .w_full()
            .min_w_0()
            .gap_1p5()
            .rounded(theme.radius_tokens().md)
            .bg(tokens.subtle_surface)
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .px_2p5()
            .py_1p5()
            .child(
                Button::new(("ai-stream-reason-toggle", stream_seq))
                    .ghost()
                    .xsmall()
                    .icon(if reasoning_expanded {
                        LucideIcon::ChevronDown
                    } else {
                        LucideIcon::ChevronRight
                    })
                    .label(label)
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.streaming_reasoning_expanded = !v.streaming_reasoning_expanded;
                            v.remeasure_row(row_ix, cx);
                            cx.notify();
                        });
                    }),
            );
        if reasoning_expanded {
            r_block = r_block.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pl_2p5()
                    .pb_1()
                    .border_l_2()
                    .border_color(tokens.cobalt_text.alpha(0.45))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        TextView::markdown(("ai-stream-reason-md", stream_seq), reasoning)
                            .selectable(true),
                    ),
            );
        }
        card = card.child(r_block);
    }

    if has_content {
        card = card.child(
            div()
                .w_full()
                .min_w_0()
                .child(TextView::markdown(("ai-stream-md", stream_seq), buffer).selectable(true)),
        );
    }

    card
}

fn render_error_row(view: &Entity<AssistantView>, err: String, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let weak = view.downgrade();

    v_flex()
        .w_full()
        .min_w_0()
        .p_3p5()
        .gap_2p5()
        .rounded(theme.radius_tokens().lg)
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .bg(theme.danger.opacity(0.08))
        .child(
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    Icon::new(LucideIcon::CircleAlert)
                        .small()
                        .text_color(theme.danger),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(err),
                ),
        )
        .child(
            h_flex().child(
                Button::new("ai-err-settings")
                    .outline()
                    .small()
                    .label("前往设置")
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |_, cx| {
                            cx.emit(AssistantEvent::OpenSettings);
                        });
                    }),
            ),
        )
}

impl Render for AssistantView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);
        let in_question_mode = self.question_ctx.is_some();
        let can_clear = !self.messages.is_empty() || self.has_persisted_active_thread();

        let left_header = if let Some(qctx) = &self.question_ctx {
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .child(
                    Tag::secondary()
                        .rounded(theme.radius_tokens().sm)
                        .child(qctx.question.id.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(truncate_label(&qctx.question.stem, 28)),
                )
                .into_any_element()
        } else {
            let view_for_menu = cx.entity().clone();
            let threads_snapshot = self.workspace_threads.clone();
            let active_tid = self.active_thread_id.clone();
            let title_display = truncate_label(&self.current_thread_display_title(), 16);

            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1()
                .child(
                    Icon::new(CheckpointIcon::NotebookStudio)
                        .small()
                        .text_color(tokens.cobalt_text),
                )
                .child(
                    Button::new("ai-thread-switcher")
                        .ghost()
                        .small()
                        .label(title_display)
                        .icon(LucideIcon::ChevronDown)
                        .accessibility_label("切换对话会话")
                        .dropdown_menu(move |mut menu, _, _| {
                            let v_new = view_for_menu.clone();
                            menu = menu.item(
                                PopupMenuItem::new("新建对话")
                                    .icon(LucideIcon::Plus)
                                    .on_click(move |_, _, cx| {
                                        v_new.update(cx, |this, cx| {
                                            this.start_new_notebook_thread(cx);
                                        });
                                    }),
                            );

                            let notebook_threads: Vec<&ChatThread> = threads_snapshot
                                .iter()
                                .filter(|t| t.question_id.is_none())
                                .collect();
                            let question_threads: Vec<&ChatThread> = threads_snapshot
                                .iter()
                                .filter(|t| t.question_id.is_some())
                                .take(10)
                                .collect();

                            if !notebook_threads.is_empty() {
                                menu = menu.separator().item(PopupMenuItem::label("学科笔记本对话"));
                                for thread in notebook_threads {
                                    let tid = thread.id.clone();
                                    let is_active = active_tid.as_deref() == Some(tid.as_str());
                                    let label = format!(
                                        "{} ({})",
                                        truncate_label(&thread.title, 20),
                                        thread.messages.len()
                                    );
                                    let v_sel = view_for_menu.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(label)
                                            .icon(LucideIcon::MessageSquare)
                                            .checked(is_active)
                                            .on_click(move |_, _, cx| {
                                                let id = tid.clone();
                                                v_sel.update(cx, |this, cx| {
                                                    this.select_workspace_thread(&id, cx);
                                                });
                                            }),
                                    );
                                }
                            }

                            if !question_threads.is_empty() {
                                menu = menu.separator().item(PopupMenuItem::label("题目历史对话"));
                                for thread in question_threads {
                                    let tid = thread.id.clone();
                                    let is_active = active_tid.as_deref() == Some(tid.as_str());
                                    let label = format!(
                                        "{} ({})",
                                        truncate_label(&thread.title, 20),
                                        thread.messages.len()
                                    );
                                    let v_sel = view_for_menu.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(label)
                                            .icon(LucideIcon::BookOpen)
                                            .checked(is_active)
                                            .on_click(move |_, _, cx| {
                                                let id = tid.clone();
                                                v_sel.update(cx, |this, cx| {
                                                    this.select_workspace_thread(&id, cx);
                                                });
                                            }),
                                    );
                                }
                            }

                            menu
                        }),
                )
                .into_any_element()
        };

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_1p5()
            .px_3p5()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(left_header)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_0p5()
                    .when(in_question_mode, |this| {
                        this.child(
                            Button::new("ai-detach-question")
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::X)
                                .label("学科对话")
                                .tooltip("脱离当前题目，切换到学科笔记本多会话对话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.detach_question_context(cx);
                                })),
                        )
                    })
                    .when(!in_question_mode, |this| {
                        this.child(
                            Button::new("ai-new-thread")
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::Plus)
                                .label("新对话")
                                .tooltip("新建学科对话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_new_notebook_thread(cx);
                                })),
                        )
                    })
                    .when(can_clear, |this| {
                        this.child(
                            Button::new("ai-clear-chat")
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::Trash)
                                .accessibility_label(if in_question_mode {
                                    "清空当前题目对话"
                                } else {
                                    "删除当前对话"
                                })
                                .tooltip(if in_question_mode {
                                    "清空当前题目对话"
                                } else {
                                    "删除当前对话"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_or_delete_current_thread(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("ai-open-settings")
                            .ghost()
                            .xsmall()
                            .icon(LucideIcon::Settings)
                            .accessibility_label("配置 AI、Embedding 与联网搜索")
                            .tooltip(if self.config.model.is_empty() {
                                "配置 AI、Embedding 与联网搜索".to_string()
                            } else {
                                format!("当前模型：{} · 点击配置", self.config.model)
                            })
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(AssistantEvent::OpenSettings);
                            })),
                    ),
            );

        // Compact single-line NotebookLM grounding strip
        let grounding_bar = h_flex()
            .w_full()
            .items_center()
            .gap_1p5()
            .flex_wrap()
            .px_3p5()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .bg(tokens.subtle_surface)
            .child(
                Button::new("ai-toggle-local")
                    .outline()
                    .xsmall()
                    .selected(self.use_local_sources)
                    .aria_selected(self.use_local_sources)
                    .icon(LucideIcon::FileText)
                    .label(format!("资料 ({})", self.enabled_source_count))
                    .tooltip("开启后自动在后台混合检索本学科已勾选的 PDF / Office / Markdown 资料并标注引用")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.use_local_sources = !this.use_local_sources;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("ai-toggle-strict")
                    .outline()
                    .xsmall()
                    .selected(self.strict_source_only)
                    .aria_selected(self.strict_source_only)
                    .icon(CheckpointIcon::SourceHighlight)
                    .label("仅依资料")
                    .tooltip("开启严格防幻觉模式：仅依据本学科资料或联网结果作答并强制标注出处，资料未覆盖时直接说明，绝不编造")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.strict_source_only = !this.strict_source_only;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("ai-toggle-web")
                    .outline()
                    .xsmall()
                    .selected(self.use_web_search)
                    .aria_selected(self.use_web_search)
                    .icon(LucideIcon::Globe)
                    .label("联网")
                    .tooltip("开启后使用设置的 Tavily / Brave / SearXNG 检索最新资料")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.use_web_search = !this.use_web_search;
                        cx.notify();
                    })),
            );

        // Quick prompt chips shown cleanly inside the empty state (never wasting vertical space mid-chat)
        let presets = if in_question_mode {
            quick_prompts()
        } else {
            general_quick_prompts()
        };
        let mut quick_bar = h_flex()
            .w_full()
            .justify_center()
            .gap_1p5()
            .flex_wrap()
            .px_4();
        for (ix, (label, prompt)) in presets.iter().enumerate() {
            let prompt_str = (*prompt).to_string();
            quick_bar = quick_bar.child(
                Button::new(SharedString::from(format!("ai-quick-{ix}")))
                    .outline()
                    .small()
                    .label(*label)
                    .disabled(self.streaming)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_prompt(prompt_str.clone(), cx);
                    })),
            );
        }

        // Transcript area: EmptyStateView + quick prompts when blank, MessageScroller otherwise
        let transcript = if self.scroller_row_count() == 0 {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    EmptyStateView::new(
                        CheckpointIllustration::EmptySources,
                        if in_question_mode {
                            "围绕当前题目开始提问"
                        } else {
                            "学科研学对话笔记本"
                        },
                        if in_question_mode {
                            "已关联当前题目上下文，可结合本学科资料或联网检索获得带出处的解答。"
                        } else {
                            "支持多会话持久化记录、严格防幻觉引用溯源与一键据此出题。"
                        },
                    )
                    .compact(true),
                )
                .child(quick_bar)
                .into_any_element()
        } else {
            let view_entity = cx.entity().clone();
            let mut row_style = StyleRefinement::default();
            row_style.padding.bottom = Some(rems(0.75).into());

            let mut list_style = StyleRefinement::default();
            list_style.padding.top = Some(px(12.).into());
            list_style.padding.bottom = Some(px(12.).into());

            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .child(
                    MessageScroller::new(
                        "ai-message-scroller",
                        self.scroller_state.clone(),
                        move |ix, window, cx| Self::render_row(&view_entity, ix, window, cx),
                    )
                    .with_jump_button_label("回到最新")
                    .with_bottom_fade(theme.background)
                    .with_list_style(list_style)
                    .with_row_style(row_style),
                )
                .into_any_element()
        };

        // Composer footer (preserves "ai-send" and "ai-stop" IDs)
        let composer = h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3p5()
            .py_2p5()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.input).small().aria_label("向 AI 助教提问")),
            )
            .child(if self.streaming {
                Button::new("ai-stop")
                    .danger()
                    .small()
                    .icon(LucideIcon::Square)
                    .accessibility_label("停止生成")
                    .tooltip("停止生成")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_streaming(cx);
                        cx.notify();
                    }))
            } else {
                Button::new("ai-send")
                    .primary()
                    .small()
                    .icon(LucideIcon::Send)
                    .accessibility_label("发送问题")
                    .tooltip("发送 (Enter)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_from_input(window, cx);
                    }))
            });

        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(grounding_bar)
            .child(transcript)
            .child(composer)
    }
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use checkpoint_core::Question;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Bounds, TestAppContext, WindowBounds, WindowOptions, size};
    use std::cell::RefCell;
    use std::rc::Rc;
    use tempfile::TempDir;

    fn sample_question() -> Question {
        serde_json::from_str(
            r#"{
                "id": "Q101",
                "type": "single",
                "chapter": "二叉树",
                "topic": "中序遍历",
                "difficulty": "中等",
                "stem": "对二叉搜索树进行哪种遍历可以得到递增序列？",
                "options": { "A": "前序", "B": "中序", "C": "后序", "D": "层序" },
                "answer": ["B"],
                "explanation": "二叉搜索树中序遍历按左根右访问得到升序。"
            }"#,
        )
        .expect("parse sample question")
    }

    #[gpui_kit::test]
    async fn assistant_threads_grounding_citations_and_actions(cx: &mut TestAppContext) {
        let dir = TempDir::new().expect("temp dir");
        let store = LocalStore::open_at(dir.path().to_path_buf()).expect("open store");
        let ws = store.create_workspace("数据结构", "").expect("create ws");

        // Pre-populate a workspace notebook thread with citations & reasoning.
        let mut assistant_msg = AiChatMessage::new(
            AiRole::Assistant,
            "二叉搜索树的中序遍历为递增序列 [S1]。",
        );
        assistant_msg.reasoning = Some("先回忆 BST 的大小性质，再验证左-根-右访问顺序。".into());
        assistant_msg.citations = vec![CitationRecord {
            label: "S1".into(),
            source_id: Some("src-1".into()),
            chunk_id: Some("chunk-1".into()),
            source_name: "讲义.pdf".into(),
            location: "第 12 页".into(),
            quote: "BST 左子树均小于根，右子树均大于根。".into(),
            url: None,
        }];
        let assistant_msg_id = assistant_msg.id.clone();

        let nb_thread = ChatThread {
            id: new_notebook_thread_id(),
            workspace_id: ws.id.clone(),
            title: "二叉树讨论".into(),
            question_id: None,
            messages: vec![
                AiChatMessage::new(AiRole::User, "为什么中序遍历有序？"),
                assistant_msg,
            ],
            updated_at: Utc::now(),
        };
        store
            .save_chat_thread(&ws.id, &nb_thread)
            .expect("save nb thread");

        // Pre-populate a question thread.
        let q = sample_question();
        let q_tid = safe_question_thread_id("bank-1", &q.id);
        let q_thread = ChatThread {
            id: q_tid.clone(),
            workspace_id: ws.id.clone(),
            title: "题目 Q101 对话".into(),
            question_id: Some(q.id.clone()),
            messages: vec![AiChatMessage::new(AiRole::User, "这题怎么理解？")],
            updated_at: Utc::now(),
        };
        store
            .save_chat_thread(&ws.id, &q_thread)
            .expect("save q thread");

        cx.update(|cx| {
            gpui_kit::init(cx);
        });

        let events: Rc<RefCell<Vec<AssistantEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let events_sub = events.clone();

        let (handle, view) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            Default::default(),
                            size(px(420.), px(760.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        let entity = cx.new(|cx| AssistantView::new(AiConfig::default(), window, cx));
                        cx.subscribe(&entity, move |_, ev: &AssistantEvent, _| {
                            events_sub.borrow_mut().push(ev.clone());
                        })
                        .detach();
                        entity
                    },
                )
            })
            .await
            .expect("open window");

        let store_for_ctx = store.clone();
        let ws_id = ws.id.clone();
        let q_for_ctx = q.clone();

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.set_workspace_context(store_for_ctx, Some(ws_id), Some("数据结构".into()), 3, cx);
            });
            window.render_frame(cx);

            // Notebook mode loads latest notebook thread automatically.
            assert_eq!(view.read(cx).messages().len(), 2);
            assert!(window.try_find("ai-toggle-local").is_some());
            assert!(window.try_find("ai-toggle-strict").is_some());
            assert!(window.try_find("ai-toggle-web").is_some());
            assert!(window.try_find("ai-send").is_some());
            assert!(window.try_find("ai-thread-switcher").is_some());
            assert!(window.try_find("ai-new-thread").is_some());

            // Toggle strict grounding mode.
            assert!(!view.read(cx).strict_source_only());
            window.click("ai-toggle-strict", cx);
            window.render_frame(cx);
            assert!(view.read(cx).strict_source_only());

            // Click persisted local CitationChip -> emits InspectCitation.
            let chip_id = SharedString::from(format!("cite-local-ref-{assistant_msg_id}-0"));
            assert!(window.try_find(chip_id.clone()).is_some());
            window.click(chip_id, cx);
            window.render_frame(cx);

            // Toggle collapsible reasoning block.
            let reason_btn = SharedString::from(format!("ai-reason-toggle-{assistant_msg_id}"));
            assert!(window.try_find(reason_btn.clone()).is_some());
            window.click(reason_btn, cx);
            window.render_frame(cx);

            // Click "据此出题" -> emits GenerateQuizFromReply.
            let quiz_btn = SharedString::from(format!("ai-quiz-{assistant_msg_id}"));
            assert!(window.try_find(quiz_btn.clone()).is_some());
            window.click(quiz_btn, cx);
            window.render_frame(cx);

            // Attach question context -> switches to question's ChatThread.
            view.update(cx, |v, cx| {
                v.set_question_context(
                    Some("bank-1".into()),
                    Some(QuestionAiContext {
                        question: q_for_ctx,
                        user_selected: vec!["B".into()],
                        has_submitted: true,
                    }),
                    cx,
                );
            });
            window.render_frame(cx);
            assert!(view.read(cx).has_question_context());
            assert_eq!(view.read(cx).active_thread_id(), Some(q_tid.as_str()));
            assert_eq!(view.read(cx).messages().len(), 1);

            // Click detach question button -> returns cleanly to workspace notebook mode.
            assert!(window.try_find("ai-detach-question").is_some());
            window.click("ai-detach-question", cx);
            window.render_frame(cx);
            assert!(!view.read(cx).has_question_context());
            assert_eq!(view.read(cx).messages().len(), 2);

            // Create a brand new notebook thread.
            window.click("ai-new-thread", cx);
            window.render_frame(cx);
            assert_eq!(view.read(cx).messages().len(), 0);
        })
        .unwrap();

        let captured = events.borrow();
        assert!(
            captured
                .iter()
                .any(|e| matches!(e, AssistantEvent::InspectCitation(c) if c.label == "S1")),
            "clicking CitationChip should emit InspectCitation"
        );
        assert!(
            captured
                .iter()
                .any(|e| matches!(e, AssistantEvent::GenerateQuizFromReply { .. })),
            "clicking 据此出题 should emit GenerateQuizFromReply"
        );
    }
}
