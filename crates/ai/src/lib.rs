pub mod embeddings;
pub mod question_gen;
pub mod web_search;

pub use checkpoint_core::CitationRecord;
pub type AiCitation = CitationRecord;

pub use embeddings::{embed_texts, test_embedding_connection};
pub use question_gen::{
    GeneratedQuizDraft, QuizGenEvent, QuizGenHandle, QuizGenerationRequest, extract_json_array,
    extract_json_payload, generate_questions, start_quiz_generation_pipeline,
};
pub use web_search::{WebSearchResult, format_web_results_context, run_web_search};

use anyhow::{Context, Result, anyhow};
use async_channel::{Receiver, Sender};
use checkpoint_core::{AiChatMessage, AiConfig, AiRole, Question, RetrievedChunk, WebSearchConfig};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MAX_RETRIES: usize = 2;
const RETRY_BASE_DELAY_MS: u64 = 600;
const MAX_LOCAL_CHUNK_CHARS: usize = 700;
const MAX_LOCAL_CONTEXT_CHARS: usize = 12_000;
const MAX_HISTORY_TURNS: usize = 12;
const MAX_HISTORY_MSG_CHARS: usize = 2_400;
const MAX_HISTORY_TOTAL_CHARS: usize = 12_000;
const MAX_TOTAL_PROMPT_CHARS: usize = 32_000;

static SHARED_AGENT: OnceLock<ureq::Agent> = OnceLock::new();

/// Shared pooled HTTP client with segmented timeouts (no hard wall-clock cap that kills active SSE streams).
pub fn shared_agent() -> &'static ureq::Agent {
    SHARED_AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(45)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

#[derive(Debug, Clone)]
pub struct QuestionAiContext {
    pub question: Question,
    pub user_selected: Vec<String>,
    pub has_submitted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ChatGrounding {
    pub workspace_name: Option<String>,
    pub local_chunks: Vec<RetrievedChunk>,
    pub web_search: Option<WebSearchConfig>,
    pub strict_source_only: bool,
}

#[derive(Debug, Clone)]
pub enum AiStreamEvent {
    Status(String),
    ReasoningDelta(String),
    Delta(String),
    Done {
        finish_reason: Option<String>,
        referenced_citations: Vec<CitationRecord>,
        unreferenced_citations: Vec<CitationRecord>,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct AiStreamHandle {
    pub receiver: Receiver<AiStreamEvent>,
    cancel_flag: Arc<AtomicBool>,
}

impl AiStreamHandle {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ApiMessage>,
    temperature: f32,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct ApiMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ApiErrorPayload {
    #[serde(default)]
    pub(crate) message: Option<String>,
    #[serde(default, rename = "type")]
    pub(crate) error_type: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<serde_json::Value>,
}

impl ApiErrorPayload {
    pub(crate) fn format_message(&self) -> String {
        let msg = self
            .message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let ty = self
            .error_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let code = self.code.as_ref().and_then(|v| match v {
            serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        match (msg, ty, code) {
            (Some(m), _, Some(c)) => format!("{m}（code: {c}）"),
            (Some(m), Some(t), None) => format!("{m}（{t}）"),
            (Some(m), None, None) => m.to_string(),
            (None, Some(t), Some(c)) => format!("{t}（code: {c}）"),
            (None, Some(t), None) => t.to_string(),
            (None, None, Some(c)) => format!("错误码 {c}"),
            (None, None, None) => "未知服务端错误".to_string(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    error: Option<ApiErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Option<StreamDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NonStreamResponse {
    #[serde(default)]
    choices: Vec<NonStreamChoice>,
    #[serde(default)]
    error: Option<ApiErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct NonStreamChoice {
    #[serde(default)]
    message: Option<NonStreamMessage>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NonStreamMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
}

fn is_retryable_status(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
}

fn sleep_cancellable(duration: Duration, cancel: Option<&AtomicBool>) -> bool {
    let slice = Duration::from_millis(50);
    let mut elapsed = Duration::ZERO;
    while elapsed < duration {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return false;
        }
        let step = (duration - elapsed).min(slice);
        std::thread::sleep(step);
        elapsed += step;
    }
    !cancel.is_some_and(|c| c.load(Ordering::SeqCst))
}

/// Sends a JSON POST request using `shared_agent()`, retrying up to `MAX_RETRIES` times with
/// brief exponential backoff on HTTP 429 / 5xx before streaming starts.
pub(crate) fn send_json_with_retry<T: Serialize>(
    url: &str,
    api_key: &str,
    body: &T,
    accept: Option<&str>,
    cancel: Option<&AtomicBool>,
    mut on_retry: Option<&mut dyn FnMut(u16, usize)>,
) -> Result<ureq::http::Response<ureq::Body>> {
    let agent = shared_agent();
    let trimmed_key = api_key.trim();

    for attempt in 0..=MAX_RETRIES {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(anyhow!("请求已取消"));
        }

        let mut req = agent.post(url).header("Content-Type", "application/json");
        if let Some(acc) = accept {
            req = req.header("Accept", acc);
        }
        if !trimmed_key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {trimmed_key}"));
        }

        let response = req
            .send_json(body)
            .with_context(|| format!("连接接口失败：{url}"))?;

        let status = response.status().as_u16();
        if is_retryable_status(status) && attempt < MAX_RETRIES {
            let next_retry = attempt + 1;
            if let Some(cb) = on_retry.as_mut() {
                cb(status, next_retry);
            }
            let delay = Duration::from_millis(RETRY_BASE_DELAY_MS * (1u64 << attempt));
            if !sleep_cancellable(delay, cancel) {
                return Err(anyhow!("请求已取消"));
            }
            continue;
        }

        return Ok(response);
    }

    unreachable!("retry loop always returns on final attempt")
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else if max_chars <= 1 {
        text.chars().take(max_chars).collect()
    } else {
        let mut out: String = text.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

pub fn build_question_context_prompt(ctx: &QuestionAiContext) -> String {
    let q = &ctx.question;
    let mut lines = Vec::new();
    lines.push("【当前题目上下文】".to_string());
    lines.push(format!(
        "题号：{} | 题型：{} | 章节：{} | 难度：{}",
        q.id,
        q.question_type.label(),
        q.chapter,
        q.difficulty
    ));
    if !q.topic.trim().is_empty() {
        lines.push(format!("考点：{}", q.topic));
    }
    if !q.tags.is_empty() {
        lines.push(format!("标签：{}", q.tags.join("、")));
    }
    lines.push(format!("题干：{}", q.stem));
    let opts = q.ordered_options();
    if !opts.is_empty() {
        lines.push("选项：".to_string());
        for (k, v) in opts {
            lines.push(format!("  {k}. {v}"));
        }
    }

    if !ctx.user_selected.is_empty() {
        lines.push(format!("用户当前作答：{}", ctx.user_selected.join("、")));
    }
    if ctx.has_submitted {
        lines.push(format!("标准答案：{}", q.answer_display()));
        if !q.explanation.trim().is_empty() {
            lines.push(format!("参考解析：{}", q.explanation));
        }
    } else {
        lines.push("提示：用户尚未提交作答，除非用户主动要求，否则请先引导思考，不要直接泄露答案，或在回答末尾折叠提示。".to_string());
    }
    if !q.source.trim().is_empty() {
        lines.push(format!("出处：{}", q.source));
    }
    lines.join("\n")
}

pub fn quick_prompts() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "解析易混点",
            "请结合本题详细拆解各个选项的对错原因，重点指出容易混淆的概念和干扰项设错手法。",
        ),
        (
            "口诀记忆",
            "请帮我把本题涉及的核心考点提炼成简短好记的关键词或记忆口诀。",
        ),
        (
            "变式训练",
            "请围绕本题的同一知识点，额外出一道难度相近的选择题让我巩固，并附上简明解析。",
        ),
        (
            "通俗讲解",
            "请用最通俗易懂的语言解释本题背后的知识点逻辑，帮我真正理解而不是死记硬背。",
        ),
    ]
}

pub fn general_quick_prompts() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "提炼重点",
            "请基于当前学科的已勾选复习资料，帮我提炼最核心的 5 个考点与定义。",
        ),
        (
            "易混对比",
            "请找出本学科资料中最容易混淆的概念，并用简洁表格对比它们的区别。",
        ),
        ("复习提纲", "请按逻辑顺序帮我梳理一份考前速记复习提纲。"),
    ]
}

fn format_local_chunks_context(chunks: &[RetrievedChunk], strict_source_only: bool) -> String {
    if chunks.is_empty() {
        return String::new();
    }
    let header = if strict_source_only {
        "【当前学科本地资料摘录（严格模式：仅限依据以下 [S编号] 资料作答，所有关键结论必须在句末用 [S编号] 标注出处）】"
    } else {
        "【当前学科本地资料摘录（回答时请优先引用，并用 [S编号] 标注出处；若资料未提及请明确说明）】"
    };
    let mut lines = vec![header.to_string()];
    let mut used_chars = header.chars().count();

    for (ix, chunk) in chunks.iter().enumerate() {
        let remaining = MAX_LOCAL_CONTEXT_CHARS.saturating_sub(used_chars);
        if remaining < 80 {
            break;
        }
        let chunk_budget = MAX_LOCAL_CHUNK_CHARS.min(remaining.saturating_sub(48));
        let excerpt = truncate_chars(chunk.text.trim(), chunk_budget);
        let entry = format!(
            "[S{}] 《{}》 · {}\n{}",
            ix + 1,
            chunk.source_name,
            chunk.location,
            excerpt
        );
        used_chars += entry.chars().count() + 2;
        lines.push(entry);
    }
    lines.join("\n\n")
}

fn build_strict_grounding_instruction(has_any_sources: bool) -> String {
    if has_any_sources {
        "【严格溯源防幻觉模式已开启】\n\
1. 你必须严格仅根据本次提供的 [S#] 本地资料摘录与 [W#] 联网搜索结果回答问题，严禁补充未出现在上述来源中的外部事实、数据、定义或推测。\n\
2. 每一条核心结论或事实陈述后都必须明确标注对应的来源编号，例如 [S1] 或 [S1, S2] 或 [W1]。\n\
3. 如果当前提供的资料没有覆盖用户问题的全部或部分内容，必须直接、坦诚地说明「当前已勾选的资料中未包含该问题的相关依据」，切勿编造或强行猜测。"
            .to_string()
    } else {
        "【严格溯源防幻觉模式已开启】\n\
当前未检索到任何与问题匹配的 [S#] 本地资料摘录或 [W#] 联网结果。你必须明确告知用户「当前资料中未找到与该问题直接相关的依据」，建议用户勾选或导入相关资料后再提问，严禁凭空编造答案。"
            .to_string()
    }
}

fn build_messages(
    config: &AiConfig,
    question_ctx: Option<&QuestionAiContext>,
    grounding_blocks: &[String],
    history: &[AiChatMessage],
    user_prompt: &str,
) -> Vec<ApiMessage> {
    let mut messages = Vec::new();
    let mut sys_parts = Vec::new();
    if !config.system_prompt.trim().is_empty() {
        sys_parts.push(config.system_prompt.trim().to_string());
    }
    if let Some(qctx) = question_ctx {
        sys_parts.push(build_question_context_prompt(qctx));
    }
    for block in grounding_blocks {
        if !block.trim().is_empty() {
            sys_parts.push(block.clone());
        }
    }
    let system_content = sys_parts.join("\n\n");
    let system_chars = system_content.chars().count();
    if !system_content.is_empty() {
        messages.push(ApiMessage {
            role: "system".to_string(),
            content: system_content,
        });
    }

    let user_chars = user_prompt.chars().count();
    let remaining_for_history = MAX_TOTAL_PROMPT_CHARS
        .saturating_sub(system_chars)
        .saturating_sub(user_chars)
        .min(MAX_HISTORY_TOTAL_CHARS);

    // Keep the most recent turns within both turn count and character budget.
    let start = history.len().saturating_sub(MAX_HISTORY_TURNS);
    let mut selected_history: Vec<ApiMessage> = Vec::new();
    let mut used_history_chars = 0usize;

    for msg in history[start..].iter().rev() {
        let trimmed = truncate_chars(msg.content.trim(), MAX_HISTORY_MSG_CHARS);
        let len = trimmed.chars().count();
        if len == 0 {
            continue;
        }
        if used_history_chars + len > remaining_for_history && !selected_history.is_empty() {
            break;
        }
        if used_history_chars + len > remaining_for_history {
            let room = remaining_for_history.saturating_sub(used_history_chars);
            if room >= 120 {
                selected_history.push(ApiMessage {
                    role: match msg.role {
                        AiRole::User => "user".to_string(),
                        AiRole::Assistant => "assistant".to_string(),
                    },
                    content: truncate_chars(&trimmed, room),
                });
            }
            break;
        }
        used_history_chars += len;
        selected_history.push(ApiMessage {
            role: match msg.role {
                AiRole::User => "user".to_string(),
                AiRole::Assistant => "assistant".to_string(),
            },
            content: trimmed,
        });
    }
    selected_history.reverse();
    messages.extend(selected_history);

    messages.push(ApiMessage {
        role: "user".to_string(),
        content: user_prompt.to_string(),
    });
    messages
}

/// Extracts cited source labels (`S1`, `W2`, etc.) from response text in order of first appearance.
/// Recognizes `[S1]`, `[W1]`, `[S1, S2]`, `[S1、W1]`, `【S1】`, `【S1, S2】` and deduplicates.
pub fn extract_cited_labels(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0usize;

    while i < len {
        let close_bracket = match chars[i] {
            '[' => Some(']'),
            '【' => Some('】'),
            _ => None,
        };
        let Some(closing) = close_bracket else {
            i += 1;
            continue;
        };

        // Scan forward up to 64 chars for the matching closing bracket without nesting.
        let search_end = (i + 1 + 64).min(len);
        let mut end_idx = None;
        for (j, &ch) in chars.iter().enumerate().take(search_end).skip(i + 1) {
            if ch == closing {
                end_idx = Some(j);
                break;
            }
            if ch == '[' || ch == '【' || ch == '\n' {
                break;
            }
        }

        if let Some(j) = end_idx {
            let inner: String = chars[(i + 1)..j].iter().collect();
            if let Some(labels) = parse_citation_bracket_inner(&inner) {
                for label in labels {
                    if seen.insert(label.clone()) {
                        result.push(label);
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }

    result
}

fn parse_citation_bracket_inner(inner: &str) -> Option<Vec<String>> {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parsed = Vec::new();
    for raw_token in
        trimmed.split(|c: char| matches!(c, ',' | '，' | '、' | ';' | '；') || c.is_whitespace())
    {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        let mut token_chars = token.chars();
        let prefix = token_chars.next()?;
        if !matches!(prefix, 'S' | 's' | 'W' | 'w') {
            return None;
        }
        let digits: String = token_chars.collect();
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let num: usize = digits.parse().ok()?;
        if num == 0 {
            return None;
        }
        parsed.push(format!("{}{}", prefix.to_ascii_uppercase(), num));
    }

    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

/// Splits candidate citations into `(referenced, unreferenced)` based on markers actually cited
/// in `response_text`. `referenced` preserves the order of first appearance (deduplicated).
pub fn split_citations_by_usage(
    response_text: &str,
    candidates: Vec<CitationRecord>,
) -> (Vec<CitationRecord>, Vec<CitationRecord>) {
    if candidates.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let cited_labels = extract_cited_labels(response_text);
    let mut label_to_idx: HashMap<String, usize> = HashMap::with_capacity(candidates.len());
    for (idx, c) in candidates.iter().enumerate() {
        label_to_idx
            .entry(c.label.to_ascii_uppercase())
            .or_insert(idx);
    }

    let mut used = vec![false; candidates.len()];
    let mut referenced = Vec::new();
    for label in cited_labels {
        if let Some(&idx) = label_to_idx.get(&label)
            && !used[idx]
        {
            used[idx] = true;
            referenced.push(candidates[idx].clone());
        }
    }

    let mut unreferenced = Vec::new();
    for (idx, c) in candidates.into_iter().enumerate() {
        if !used[idx] {
            unreferenced.push(c);
        }
    }

    (referenced, unreferenced)
}

pub fn start_streaming_chat(
    config: AiConfig,
    question_ctx: Option<QuestionAiContext>,
    history: Vec<AiChatMessage>,
    user_prompt: String,
) -> AiStreamHandle {
    start_streaming_chat_with_grounding(
        config,
        question_ctx,
        ChatGrounding::default(),
        history,
        user_prompt,
    )
}

pub fn start_streaming_chat_with_grounding(
    config: AiConfig,
    question_ctx: Option<QuestionAiContext>,
    grounding: ChatGrounding,
    history: Vec<AiChatMessage>,
    user_prompt: String,
) -> AiStreamHandle {
    let (tx, rx) = async_channel::unbounded();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancel_flag.clone();

    std::thread::spawn(move || {
        if let Err(err) = run_stream_request(
            &config,
            question_ctx.as_ref(),
            &grounding,
            &history,
            &user_prompt,
            &tx,
            &cancel_worker,
        ) && !cancel_worker.load(Ordering::SeqCst)
        {
            let _ = tx.send_blocking(AiStreamEvent::Error(err.to_string()));
        }
    });

    AiStreamHandle {
        receiver: rx,
        cancel_flag,
    }
}

fn run_stream_request(
    config: &AiConfig,
    question_ctx: Option<&QuestionAiContext>,
    grounding: &ChatGrounding,
    history: &[AiChatMessage],
    user_prompt: &str,
    tx: &Sender<AiStreamEvent>,
    cancel_flag: &AtomicBool,
) -> Result<()> {
    if !config.is_configured() {
        return Err(anyhow!(
            "请先在「设置」中配置 AI 接口地址（Base URL）和模型名称"
        ));
    }

    let mut grounding_blocks = Vec::new();
    let mut candidate_citations: Vec<CitationRecord> = Vec::new();

    if let Some(ws_name) = &grounding.workspace_name
        && !ws_name.trim().is_empty()
    {
        grounding_blocks.push(format!("当前学习学科：{ws_name}"));
    }

    if !grounding.local_chunks.is_empty() {
        for (ix, chunk) in grounding.local_chunks.iter().enumerate() {
            candidate_citations.push(CitationRecord {
                label: format!("S{}", ix + 1),
                source_id: Some(chunk.source_id.clone()),
                chunk_id: Some(chunk.chunk_id.clone()),
                source_name: chunk.source_name.clone(),
                location: chunk.location.clone(),
                quote: truncate_chars(chunk.text.trim(), 220),
                url: None,
            });
        }
        grounding_blocks.push(format_local_chunks_context(
            &grounding.local_chunks,
            grounding.strict_source_only,
        ));
    }

    if let Some(web_cfg) = &grounding.web_search {
        let _ = tx.send_blocking(AiStreamEvent::Status("正在联网搜索相关资料…".to_string()));
        let search_query = match question_ctx {
            Some(qctx) => {
                let stem_part: String = qctx.question.stem.chars().take(40).collect();
                format!("{stem_part} {user_prompt}")
            }
            None => user_prompt.to_string(),
        };
        let web_results = run_web_search(web_cfg, &search_query)?;
        for (ix, item) in web_results.iter().enumerate() {
            candidate_citations.push(CitationRecord {
                label: format!("W{}", ix + 1),
                source_id: None,
                chunk_id: None,
                source_name: item.title.trim().to_string(),
                location: item.url.trim().to_string(),
                quote: truncate_chars(item.snippet.trim(), 220),
                url: Some(item.url.trim().to_string()),
            });
        }
        if !web_results.is_empty() {
            grounding_blocks.push(format_web_results_context(&web_results));
        }
    }

    if grounding.strict_source_only {
        grounding_blocks.push(build_strict_grounding_instruction(
            !candidate_citations.is_empty(),
        ));
    }

    if cancel_flag.load(Ordering::SeqCst) {
        return Ok(());
    }

    let url = config.chat_completions_url();
    let body = ChatCompletionRequest {
        model: config.model.trim().to_string(),
        messages: build_messages(
            config,
            question_ctx,
            &grounding_blocks,
            history,
            user_prompt,
        ),
        temperature: config.temperature,
        stream: true,
    };

    let mut notify_retry = |status: u16, attempt: usize| {
        let _ = tx.send_blocking(AiStreamEvent::Status(format!(
            "接口暂时繁忙（HTTP {status}），正在进行第 {attempt} 次重试…"
        )));
    };

    let mut response = send_json_with_retry(
        &url,
        &config.api_key,
        &body,
        Some("text/event-stream"),
        Some(cancel_flag),
        Some(&mut notify_retry),
    )
    .with_context(|| format!("连接 AI 接口失败：{url}"))?;

    let status = response.status().as_u16();
    if status >= 400 {
        let err_text = response
            .body_mut()
            .read_to_string()
            .unwrap_or_else(|_| "无法读取错误响应".to_string());
        let snippet: String = err_text.chars().take(300).collect();
        return Err(anyhow!("AI 接口返回错误（HTTP {status}）：{snippet}"));
    }

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    if content_type.contains("application/json") {
        let raw = response
            .body_mut()
            .read_to_string()
            .context("读取 AI 响应失败")?;
        let parsed: NonStreamResponse =
            serde_json::from_str(&raw).context("无法解析 AI JSON 响应")?;
        if let Some(err) = parsed.error {
            return Err(anyhow!("AI 接口返回错误：{}", err.format_message()));
        }
        let mut accumulated = String::new();
        let mut finish_reason = None;
        if let Some(choice) = parsed.choices.into_iter().next() {
            finish_reason = choice.finish_reason.filter(|s| !s.is_empty());
            if let Some(msg) = choice.message {
                if let Some(reasoning) = msg
                    .reasoning_content
                    .or(msg.reasoning)
                    .filter(|s| !s.is_empty())
                {
                    let _ = tx.send_blocking(AiStreamEvent::ReasoningDelta(reasoning));
                }
                if let Some(content) = msg.content.filter(|s| !s.is_empty()) {
                    accumulated.push_str(&content);
                    let _ = tx.send_blocking(AiStreamEvent::Delta(content));
                }
            }
        }
        let (referenced_citations, unreferenced_citations) =
            split_citations_by_usage(&accumulated, candidate_citations);
        let _ = tx.send_blocking(AiStreamEvent::Done {
            finish_reason,
            referenced_citations,
            unreferenced_citations,
        });
        return Ok(());
    }

    let mut accumulated = String::new();
    let mut finish_reason: Option<String> = None;

    let reader = BufReader::new(response.into_body().into_reader());
    for line in reader.lines() {
        if cancel_flag.load(Ordering::SeqCst) {
            return Ok(());
        }
        let line = line.context("读取 AI 流式数据中断")?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        let payload = if let Some(data) = trimmed.strip_prefix("data:") {
            data.trim()
        } else if trimmed.starts_with('{') {
            // Some OpenAI-compatible gateways emit raw JSON error payloads without a `data:` prefix.
            trimmed
        } else {
            continue;
        };

        if payload == "[DONE]" {
            break;
        }

        if let Ok(chunk) = serde_json::from_str::<StreamChunk>(payload) {
            if let Some(err) = chunk.error {
                return Err(anyhow!("AI 流式响应错误：{}", err.format_message()));
            }
            for choice in chunk.choices {
                if let Some(fr) = choice.finish_reason
                    && !fr.is_empty()
                {
                    finish_reason = Some(fr);
                }
                if let Some(delta) = choice.delta {
                    if let Some(reasoning) = delta
                        .reasoning_content
                        .or(delta.reasoning)
                        .filter(|s| !s.is_empty())
                        && tx
                            .send_blocking(AiStreamEvent::ReasoningDelta(reasoning))
                            .is_err()
                    {
                        return Ok(());
                    }
                    if let Some(text) = delta.content
                        && !text.is_empty()
                    {
                        accumulated.push_str(&text);
                        if tx.send_blocking(AiStreamEvent::Delta(text)).is_err() {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    if !cancel_flag.load(Ordering::SeqCst) {
        let (referenced_citations, unreferenced_citations) =
            split_citations_by_usage(&accumulated, candidate_citations);
        let _ = tx.send_blocking(AiStreamEvent::Done {
            finish_reason,
            referenced_citations,
            unreferenced_citations,
        });
    }
    Ok(())
}

pub fn test_connection(config: &AiConfig) -> Result<String> {
    if !config.is_configured() {
        return Err(anyhow!("请填写 Base URL 和模型名称"));
    }
    let url = config.chat_completions_url();
    let body = ChatCompletionRequest {
        model: config.model.trim().to_string(),
        messages: vec![ApiMessage {
            role: "user".to_string(),
            content: "请回复“连接正常”四个字。".to_string(),
        }],
        temperature: 0.0,
        stream: false,
    };

    let mut response = send_json_with_retry(&url, &config.api_key, &body, None, None, None)
        .with_context(|| format!("连接失败：{url}"))?;

    let status = response.status().as_u16();
    let raw = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        let snippet: String = raw.chars().take(240).collect();
        return Err(anyhow!("HTTP {status}：{snippet}"));
    }

    let parsed: NonStreamResponse =
        serde_json::from_str(&raw).context("接口已返回 200，但响应体不是标准 OpenAI 格式")?;
    if let Some(err) = parsed.error {
        return Err(anyhow!("接口返回错误：{}", err.format_message()));
    }
    let reply = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message)
        .and_then(|m| m.content)
        .unwrap_or_else(|| "连接正常".to_string());
    Ok(reply.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use checkpoint_core::QuestionType;
    use std::collections::BTreeMap;

    #[test]
    fn context_prompt_hides_answer_before_submission() {
        let mut options = BTreeMap::new();
        options.insert("A".into(), "十九大".into());
        options.insert("B".into(), "二十大".into());
        let q = Question {
            id: "XG001".into(),
            question_type: QuestionType::Single,
            chapter: "导论".into(),
            topic: "写入党章".into(),
            difficulty: "基础".into(),
            stem: "测试题干".into(),
            options,
            answer: vec!["A".into()],
            explanation: "解析内容".into(),
            source: "教材".into(),
            tags: vec!["高频".into()],
            source_refs: Vec::new(),
        };

        let before = build_question_context_prompt(&QuestionAiContext {
            question: q.clone(),
            user_selected: vec![],
            has_submitted: false,
        });
        assert!(!before.contains("标准答案"));

        let after = build_question_context_prompt(&QuestionAiContext {
            question: q,
            user_selected: vec!["B".into()],
            has_submitted: true,
        });
        assert!(after.contains("标准答案：A"));
        assert!(after.contains("用户当前作答：B"));
    }

    #[test]
    fn splits_referenced_and_unreferenced_citations_in_order() {
        let candidates = vec![
            CitationRecord {
                label: "S1".into(),
                source_id: Some("src1".into()),
                chunk_id: Some("c1".into()),
                source_name: "讲义.pdf".into(),
                location: "第 12 页".into(),
                quote: "左子树小于根".into(),
                url: None,
            },
            CitationRecord {
                label: "S2".into(),
                source_id: Some("src2".into()),
                chunk_id: Some("c2".into()),
                source_name: "笔记.md".into(),
                location: "二叉树遍历".into(),
                quote: "中序遍历有序".into(),
                url: None,
            },
            CitationRecord {
                label: "S3".into(),
                source_id: Some("src3".into()),
                chunk_id: Some("c3".into()),
                source_name: "习题.md".into(),
                location: "第 3 节".into(),
                quote: "未引用内容".into(),
                url: None,
            },
            CitationRecord {
                label: "W1".into(),
                source_id: None,
                chunk_id: None,
                source_name: "Wikipedia BST".into(),
                location: "https://example.org/bst".into(),
                quote: "Binary search tree property".into(),
                url: Some("https://example.org/bst".into()),
            },
        ];

        let reply = "根据定义，中序遍历会按升序输出【S2】，并且左子树均小于根节点 [S1, W1]。再次强调 [S2] 与 [S99] 无效编号和普通[说明文本]。";
        let (referenced, unreferenced) = split_citations_by_usage(reply, candidates);

        let ref_labels: Vec<&str> = referenced.iter().map(|c| c.label.as_str()).collect();
        let unref_labels: Vec<&str> = unreferenced.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(ref_labels, vec!["S2", "S1", "W1"]);
        assert_eq!(unref_labels, vec!["S3"]);
    }

    #[test]
    fn parses_reasoning_content_and_finish_reason_in_stream_chunk() {
        let payload = r#"{"choices":[{"delta":{"reasoning_content":"先分析左子树","content":"答案是 B"},"finish_reason":"stop"}]}"#;
        let parsed: StreamChunk = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed.choices.len(), 1);
        let choice = &parsed.choices[0];
        assert_eq!(choice.finish_reason.as_deref(), Some("stop"));
        let delta = choice.delta.as_ref().unwrap();
        assert_eq!(delta.reasoning_content.as_deref(), Some("先分析左子树"));
        assert_eq!(delta.content.as_deref(), Some("答案是 B"));

        let alt_reasoning =
            r#"{"choices":[{"delta":{"reasoning":"使用 reasoning 字段","content":"OK"}}]}"#;
        let parsed_alt: StreamChunk = serde_json::from_str(alt_reasoning).unwrap();
        let alt_delta = parsed_alt.choices[0].delta.as_ref().unwrap();
        assert_eq!(alt_delta.reasoning.as_deref(), Some("使用 reasoning 字段"));

        let err_payload =
            r#"{"error":{"message":"rate limit exceeded","type":"rate_limit_error","code":"429"}}"#;
        let parsed_err: StreamChunk = serde_json::from_str(err_payload).unwrap();
        assert!(parsed_err.error.is_some());
        assert!(
            parsed_err
                .error
                .unwrap()
                .format_message()
                .contains("rate limit exceeded")
        );
    }

    #[test]
    fn trims_oldest_history_turns_to_respect_char_budget() {
        let config = AiConfig::default();
        let mut history = Vec::new();
        for i in 0..20 {
            history.push(AiChatMessage::new(
                AiRole::User,
                format!("第 {i} 轮历史问题：{}", "长文本".repeat(600)),
            ));
        }
        let msgs = build_messages(&config, None, &[], &history, "最新问题");
        // System + trimmed history + latest user prompt.
        assert!(msgs.len() < 14);
        assert_eq!(msgs.last().unwrap().content, "最新问题");
        // Most recent history message (19) should be kept while oldest (0) is dropped.
        assert!(msgs.iter().any(|m| m.content.contains("第 19 轮")));
        assert!(!msgs.iter().any(|m| m.content.contains("第 0 轮")));
    }

    #[test]
    fn strict_grounding_instruction_injected() {
        let with_sources = build_strict_grounding_instruction(true);
        assert!(with_sources.contains("[S#]"));
        assert!(with_sources.contains("未包含该问题的相关依据"));

        let without_sources = build_strict_grounding_instruction(false);
        assert!(without_sources.contains("未找到与该问题直接相关的依据"));
    }
}
