use crate::web_search::{WebSearchResult, format_web_results_context};
use crate::{ApiErrorPayload, extract_cited_labels, send_json_with_retry, truncate_chars};
use anyhow::{Context, Result, anyhow, bail};
use async_channel::{Receiver, Sender};
use checkpoint_core::{AiConfig, ChunkAnchor, Question, QuestionType, RetrievedChunk};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MAX_BATCH_SIZE: usize = 10;
const MAX_CHUNKS_PER_BATCH: usize = 14;
const MAX_CHUNK_EXCERPT_CHARS: usize = 650;
const MAX_EXISTING_STEMS_IN_PROMPT: usize = 40;

#[derive(Debug, Clone)]
pub struct QuizGenerationRequest {
    pub workspace_name: String,
    pub topic: String,
    pub single_count: usize,
    pub multiple_count: usize,
    pub judge_count: usize,
    pub fill_blank_count: usize,
    pub short_answer_count: usize,
    pub difficulty: String,
    pub source_chunks: Vec<RetrievedChunk>,
    pub source_outlines: Vec<(String, Vec<String>)>,
    pub web_results: Vec<WebSearchResult>,
    pub existing_stems: Vec<String>,
}

impl QuizGenerationRequest {
    pub fn total_count(&self) -> usize {
        self.single_count
            + self.multiple_count
            + self.judge_count
            + self.fill_blank_count
            + self.short_answer_count
    }
}

#[derive(Debug, Clone)]
pub struct GeneratedQuizDraft {
    pub suggested_title: String,
    pub questions: Vec<Question>,
    pub dropped_duplicates: usize,
    pub skipped_invalid: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum QuizGenEvent {
    Stage {
        step: u8,
        total: u8,
        message: String,
    },
    DraftReady(GeneratedQuizDraft),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct QuizGenHandle {
    pub receiver: Receiver<QuizGenEvent>,
    cancel_flag: Arc<AtomicBool>,
}

impl QuizGenHandle {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Serialize)]
struct GenChatRequest {
    model: String,
    messages: Vec<GenMessage>,
    temperature: f32,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct GenMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct GenChatResponse {
    #[serde(default)]
    choices: Vec<GenChoice>,
    #[serde(default)]
    error: Option<ApiErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct GenChoice {
    #[serde(default)]
    message: Option<GenMessageContent>,
}

#[derive(Debug, Deserialize)]
struct GenMessageContent {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Clone)]
struct BatchQuota {
    single: usize,
    multiple: usize,
    judge: usize,
    fill_blank: usize,
    short_answer: usize,
    focus: Option<String>,
    keywords: Vec<String>,
}

impl BatchQuota {
    fn total(&self) -> usize {
        self.single + self.multiple + self.judge + self.fill_blank + self.short_answer
    }
}

#[derive(Debug, Deserialize)]
struct BlueprintItem {
    #[serde(default)]
    focus: String,
    #[serde(default)]
    keywords: Vec<String>,
}

/// Starts the 3-stage cancellable quiz generation pipeline in a background worker thread.
pub fn start_quiz_generation_pipeline(
    ai_config: AiConfig,
    req: QuizGenerationRequest,
) -> QuizGenHandle {
    let (tx, rx) = async_channel::unbounded();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancel_flag.clone();

    std::thread::spawn(move || {
        match run_pipeline_internal(&ai_config, &req, Some(&tx), Some(&cancel_worker)) {
            Ok(draft) => {
                if !cancel_worker.load(Ordering::SeqCst) {
                    let _ = tx.send_blocking(QuizGenEvent::DraftReady(draft));
                }
            }
            Err(err) => {
                if !cancel_worker.load(Ordering::SeqCst) {
                    let _ = tx.send_blocking(QuizGenEvent::Failed(err.to_string()));
                }
            }
        }
    });

    QuizGenHandle {
        receiver: rx,
        cancel_flag,
    }
}

/// Synchronous wrapper around the 3-stage quiz generation pipeline.
pub fn generate_questions(
    ai_config: &AiConfig,
    req: &QuizGenerationRequest,
) -> Result<Vec<Question>> {
    let draft = run_pipeline_internal(ai_config, req, None, None)?;
    Ok(draft.questions)
}

fn emit_stage(tx: Option<&Sender<QuizGenEvent>>, step: u8, total: u8, message: impl Into<String>) {
    if let Some(sender) = tx {
        let _ = sender.send_blocking(QuizGenEvent::Stage {
            step,
            total,
            message: message.into(),
        });
    }
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

fn run_pipeline_internal(
    ai_config: &AiConfig,
    req: &QuizGenerationRequest,
    tx: Option<&Sender<QuizGenEvent>>,
    cancel: Option<&AtomicBool>,
) -> Result<GeneratedQuizDraft> {
    if !ai_config.is_configured() {
        bail!("请先在「设置」中配置 AI 接口地址和模型名称。");
    }
    let total_requested = req.total_count();
    if total_requested == 0 {
        bail!("请至少选择 1 道要生成的题目。");
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut batches = split_into_batch_quotas(req);

    // Stage 1: Blueprint / Balanced Sampling
    if total_requested <= MAX_BATCH_SIZE {
        emit_stage(tx, 1, 3, "正在均衡整理多源考点…");
    } else {
        emit_stage(tx, 1, 3, "正在规划多源考点蓝图与分批配额…");
        if is_cancelled(cancel) {
            bail!("出题任务已取消");
        }
        match run_blueprint_stage(ai_config, req, batches.len(), cancel) {
            Ok(plan) => {
                for (batch, item) in batches.iter_mut().zip(plan) {
                    if !item.focus.trim().is_empty() {
                        batch.focus = Some(item.focus.trim().to_string());
                    }
                    batch.keywords = item
                        .keywords
                        .into_iter()
                        .map(|k| k.trim().to_string())
                        .filter(|k| !k.is_empty())
                        .collect();
                }
            }
            Err(err) => {
                warnings.push(format!("大纲蓝图规划降级为自动均衡抽样：{err}"));
                assign_deterministic_focuses(&mut batches, req);
            }
        }
    }

    if is_cancelled(cancel) {
        bail!("出题任务已取消");
    }

    // Stage 2: Batched Structured Generation
    let total_batches = batches.len();
    let mut raw_batch_outputs: Vec<(Vec<Value>, Vec<RetrievedChunk>)> =
        Vec::with_capacity(total_batches);
    let mut prompt_stems_history: Vec<String> = req.existing_stems.clone();

    for (batch_ix, batch) in batches.iter().enumerate() {
        if is_cancelled(cancel) {
            bail!("出题任务已取消");
        }
        let stage_msg = if total_batches == 1 {
            format!("正在依据资料生成 {} 道题目…", batch.total())
        } else {
            let focus_suffix = batch
                .focus
                .as_deref()
                .map(|f| format!("（{}）", truncate_chars(f, 20)))
                .unwrap_or_default();
            format!(
                "正在生成第 {}/{total_batches} 批题目（本批 {} 题）{focus_suffix}…",
                batch_ix + 1,
                batch.total()
            )
        };
        emit_stage(tx, 2, 3, stage_msg);

        let batch_chunks =
            select_chunks_for_batch(&req.source_chunks, batch, batch_ix, MAX_CHUNKS_PER_BATCH);

        match generate_single_batch(
            ai_config,
            req,
            batch,
            &batch_chunks,
            &prompt_stems_history,
            cancel,
        ) {
            Ok(items) => {
                for item in &items {
                    if let Some(stem) = item.get("stem").and_then(Value::as_str) {
                        let s = stem.trim();
                        if !s.is_empty() {
                            prompt_stems_history.push(s.to_string());
                        }
                    }
                }
                raw_batch_outputs.push((items, batch_chunks));
            }
            Err(err) => {
                if total_batches == 1 {
                    return Err(err);
                }
                warnings.push(format!("第 {} 批生成失败已跳过：{err}", batch_ix + 1));
            }
        }
    }

    if is_cancelled(cancel) {
        bail!("出题任务已取消");
    }

    // Stage 3: Per-Item Verification, Deduplication & ChunkAnchor Binding
    emit_stage(tx, 3, 3, "正在逐题校验、去重并绑定原文溯源锚点…");

    let mut validator = DraftValidator::new(&req.existing_stems, &req.difficulty);
    for (items, batch_chunks) in raw_batch_outputs {
        validator.ingest_batch(items, &batch_chunks);
    }

    warnings.extend(validator.warnings);
    let questions = validator.accepted;
    let dropped_duplicates = validator.dropped_duplicates;
    let skipped_invalid = validator.skipped_invalid;

    if questions.is_empty() {
        let detail = if !warnings.is_empty() {
            warnings.into_iter().take(3).collect::<Vec<_>>().join("；")
        } else {
            format!("重复丢弃 {dropped_duplicates} 题，格式无效 {skipped_invalid} 题")
        };
        bail!("未能生成有效题目：{detail}");
    }

    let suggested_title = build_suggested_title(&req.workspace_name, &req.topic);
    Ok(GeneratedQuizDraft {
        suggested_title,
        questions,
        dropped_duplicates,
        skipped_invalid,
        warnings,
    })
}

fn build_suggested_title(workspace_name: &str, topic: &str) -> String {
    let ws = workspace_name.trim();
    let tp = topic.trim();
    match (ws.is_empty(), tp.is_empty()) {
        (false, false) => format!("{ws} · {tp}"),
        (true, false) => tp.to_string(),
        (false, true) => format!("{ws} · AI 练习卷"),
        (true, true) => "AI 智能生成题库".to_string(),
    }
}

fn split_into_batch_quotas(req: &QuizGenerationRequest) -> Vec<BatchQuota> {
    let total = req.total_count();
    let num_batches = total.div_ceil(MAX_BATCH_SIZE).max(1);

    let single_dist = distribute_count(req.single_count, num_batches);
    let multiple_dist = distribute_count(req.multiple_count, num_batches);
    let judge_dist = distribute_count(req.judge_count, num_batches);
    let fill_dist = distribute_count(req.fill_blank_count, num_batches);
    let short_dist = distribute_count(req.short_answer_count, num_batches);

    let mut batches = Vec::with_capacity(num_batches);
    for i in 0..num_batches {
        let q = BatchQuota {
            single: single_dist[i],
            multiple: multiple_dist[i],
            judge: judge_dist[i],
            fill_blank: fill_dist[i],
            short_answer: short_dist[i],
            focus: None,
            keywords: Vec::new(),
        };
        if q.total() > 0 {
            batches.push(q);
        }
    }
    batches
}

fn distribute_count(count: usize, buckets: usize) -> Vec<usize> {
    let base = count / buckets;
    let rem = count % buckets;
    (0..buckets).map(|i| base + usize::from(i < rem)).collect()
}

fn assign_deterministic_focuses(batches: &mut [BatchQuota], req: &QuizGenerationRequest) {
    let mut outline_items: Vec<String> = Vec::new();
    for (src_name, sections) in &req.source_outlines {
        if sections.is_empty() {
            outline_items.push(src_name.clone());
        } else {
            for sec in sections {
                outline_items.push(format!("{src_name} · {sec}"));
            }
        }
    }
    if outline_items.is_empty() {
        return;
    }
    for (ix, batch) in batches.iter_mut().enumerate() {
        let focus = outline_items[ix % outline_items.len()].clone();
        batch.keywords = focus
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| s.chars().count() >= 2)
            .map(str::to_string)
            .collect();
        batch.focus = Some(focus);
    }
}

fn run_blueprint_stage(
    ai_config: &AiConfig,
    req: &QuizGenerationRequest,
    batch_count: usize,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<BlueprintItem>> {
    let mut outline_lines = Vec::new();
    for (name, items) in &req.source_outlines {
        let joined: String = items
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join(" / ");
        if joined.is_empty() {
            outline_lines.push(format!("- 《{name}》"));
        } else {
            outline_lines.push(format!("- 《{name}》：{joined}"));
        }
    }
    if outline_lines.is_empty() {
        let mut seen = HashSet::new();
        for c in &req.source_chunks {
            let label = format!("{} · {}", c.source_name, c.location);
            if seen.insert(label.clone()) {
                outline_lines.push(format!("- {label}"));
                if outline_lines.len() >= 24 {
                    break;
                }
            }
        }
    }

    let system_prompt = "你是一位高校考试命题规划专家。请严格只输出一个合法 JSON 数组，不要输出任何额外解释。\n\
数组长度必须等于要求的批次数，每项格式为：{\"focus\": \"该批次负责的章节/核心主题\", \"keywords\": [\"关键词1\", \"关键词2\"]}。\n\
请尽量让各批次覆盖不同资料与不同章节，避免考点重复。";

    let mut user_parts = vec![format!("学科：{}", req.workspace_name)];
    if !req.topic.trim().is_empty() {
        user_parts.push(format!("用户指定范围：{}", req.topic.trim()));
    }
    user_parts.push(format!(
        "请将本次共 {} 道题划分为 {batch_count} 个互不重叠的出题批次。",
        req.total_count()
    ));
    if !outline_lines.is_empty() {
        user_parts.push(format!("可用资料目录：\n{}", outline_lines.join("\n")));
    }

    let reply = call_chat_completion(
        ai_config,
        system_prompt,
        &user_parts.join("\n\n"),
        0.2,
        cancel,
    )?;
    let json_arr = extract_json_array(&reply)?;
    let items: Vec<BlueprintItem> =
        serde_json::from_str(&json_arr).context("解析大纲蓝图 JSON 失败")?;
    if items.is_empty() {
        bail!("蓝图数组为空");
    }
    Ok(items)
}

/// Deterministically samples chunks in balanced round-robin order across distinct sources,
/// optionally prioritizing chunks matching `batch.keywords` and rotating offset per batch.
pub fn balanced_sample_chunks(
    chunks: &[RetrievedChunk],
    max_chunks: usize,
    offset: usize,
) -> Vec<RetrievedChunk> {
    if chunks.is_empty() || max_chunks == 0 {
        return Vec::new();
    }
    let mut source_order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Vec<&RetrievedChunk>> = HashMap::new();
    for chunk in chunks {
        let entry = grouped.entry(chunk.source_id.clone()).or_insert_with(|| {
            source_order.push(chunk.source_id.clone());
            Vec::new()
        });
        entry.push(chunk);
    }

    let mut selected = Vec::with_capacity(max_chunks.min(chunks.len()));
    let num_sources = source_order.len();
    let mut cursors = vec![0usize; num_sources];

    let mut made_progress = true;
    while selected.len() < max_chunks && made_progress {
        made_progress = false;
        for step in 0..num_sources {
            if selected.len() >= max_chunks {
                break;
            }
            let src_ix = (step + offset) % num_sources;
            let src_id = &source_order[src_ix];
            let list = &grouped[src_id];
            let cur = cursors[src_ix];
            if cur < list.len() {
                // Rotate starting index inside each source based on batch offset when multiple batches share chunks.
                let idx = (cur + offset) % list.len();
                let candidate = list[idx];
                if !selected.iter().any(|s: &RetrievedChunk| {
                    s.chunk_id == candidate.chunk_id && s.source_id == candidate.source_id
                }) {
                    selected.push(candidate.clone());
                }
                cursors[src_ix] += 1;
                made_progress = true;
            }
        }
    }

    selected
}

fn select_chunks_for_batch(
    chunks: &[RetrievedChunk],
    batch: &BatchQuota,
    batch_ix: usize,
    max_chunks: usize,
) -> Vec<RetrievedChunk> {
    if chunks.is_empty() {
        return Vec::new();
    }
    if batch.keywords.is_empty() {
        return balanced_sample_chunks(chunks, max_chunks, batch_ix);
    }

    let lower_kws: Vec<String> = batch.keywords.iter().map(|k| k.to_lowercase()).collect();
    let mut prioritized: Vec<RetrievedChunk> = chunks.to_vec();
    prioritized.sort_by(|a, b| {
        let score_a = keyword_match_score(a, &lower_kws);
        let score_b = keyword_match_score(b, &lower_kws);
        score_b
            .cmp(&score_a)
            .then_with(|| b.score.total_cmp(&a.score))
    });
    balanced_sample_chunks(&prioritized, max_chunks, batch_ix)
}

fn keyword_match_score(chunk: &RetrievedChunk, lower_kws: &[String]) -> usize {
    let hay = format!(
        "{} {} {} {}",
        chunk.source_name,
        chunk.location,
        chunk.section_path.join(" "),
        chunk.text
    )
    .to_lowercase();
    lower_kws
        .iter()
        .filter(|kw| !kw.is_empty() && hay.contains(kw.as_str()))
        .count()
}

fn generate_single_batch(
    ai_config: &AiConfig,
    req: &QuizGenerationRequest,
    batch: &BatchQuota,
    batch_chunks: &[RetrievedChunk],
    existing_stems: &[String],
    cancel: Option<&AtomicBool>,
) -> Result<Vec<Value>> {
    let system_prompt = "你是一位严谨的高校考试命题专家。请严格只输出一个合法的 JSON 数组（不要包含任何解释性文字或 Markdown 标题），数组中每一项都必须符合以下字段：\n\
{\n  \"id\": \"AI001\",\n  \"type\": \"single\" | \"multiple\" | \"judge\" | \"fill_blank\" | \"short_answer\",\n  \"chapter\": \"所属章节或主题\",\n  \"topic\": \"核心考点\",\n  \"difficulty\": \"基础\" | \"中等\" | \"进阶\",\n  \"stem\": \"清晰的题干\",\n  \"options\": { \"A\": \"...\", \"B\": \"...\", \"C\": \"...\", \"D\": \"...\" },\n  \"answer\": [\"A\"],\n  \"explanation\": \"解析（如有参考资料，请在解析中用 [S编号] 注明出处）\",\n  \"source\": \"出处文件名与页码/章节\",\n  \"source_refs_labels\": [\"S1\"],\n  \"tags\": [\"关键词\"]\n}\n\
严格规范：\n\
1. 单选题 type=\"single\"，options 含 4 个选项（A-D），answer 含 1 个选项键。\n\
2. 多选题 type=\"multiple\"，options 含 4-5 个选项，answer 至少包含 2 个选项键。\n\
3. 判断题 type=\"judge\"，options 固定为 {\"A\": \"正确\", \"B\": \"错误\"}，answer 为 [\"A\"] 或 [\"B\"]。\n\
4. 填空题 type=\"fill_blank\"，题干中用 ____ 表示空格，options 为 {}，answer 为包含 1 个或多个等价标准答案字符串的数组（如 [\"半保留复制\"]）。\n\
5. 简答题 type=\"short_answer\"，options 为 {}，answer 为核心得分要点数组，explanation 为完整参考答案与分析。\n\
6. 选择题与判断题的 answer 中每个键都必须存在于 options 中。\n\
7. 若提供了 [S#] 本地资料摘录，必须优先严格依据资料命题，并在 source_refs_labels 中准确填写对应的 [\"S1\", ...] 编号。";

    let mut user_parts = Vec::new();
    user_parts.push(format!("学科：{}", req.workspace_name));
    if !req.topic.trim().is_empty() {
        user_parts.push(format!("指定考点/范围：{}", req.topic.trim()));
    }
    if let Some(focus) = &batch.focus {
        user_parts.push(format!("本批重点分配方向：{focus}"));
    }

    let mut type_parts = Vec::new();
    if batch.single > 0 {
        type_parts.push(format!("单选 {} 道", batch.single));
    }
    if batch.multiple > 0 {
        type_parts.push(format!("多选 {} 道", batch.multiple));
    }
    if batch.judge > 0 {
        type_parts.push(format!("判断 {} 道", batch.judge));
    }
    if batch.fill_blank > 0 {
        type_parts.push(format!("填空 {} 道", batch.fill_blank));
    }
    if batch.short_answer > 0 {
        type_parts.push(format!("简答 {} 道", batch.short_answer));
    }

    user_parts.push(format!(
        "请生成共 {} 道题：{}；目标难度：{}。",
        batch.total(),
        type_parts.join("、"),
        req.difficulty
    ));

    if !existing_stems.is_empty() {
        let sample: Vec<String> = existing_stems
            .iter()
            .rev()
            .take(MAX_EXISTING_STEMS_IN_PROMPT)
            .map(|s| format!("- {}", truncate_chars(s.trim(), 70)))
            .collect();
        user_parts.push(format!(
            "【以下题目已存在，请避免重复命题】\n{}",
            sample.join("\n")
        ));
    }

    if !batch_chunks.is_empty() {
        user_parts.push("【本地学习资料摘录（请用 source_refs_labels 引用对应编号）】".to_string());
        for (ix, chunk) in batch_chunks.iter().enumerate() {
            let excerpt = truncate_chars(chunk.text.trim(), MAX_CHUNK_EXCERPT_CHARS);
            user_parts.push(format!(
                "[S{}] 《{}》 · {}\n{}",
                ix + 1,
                chunk.source_name,
                chunk.location,
                excerpt
            ));
        }
    }

    if !req.web_results.is_empty() {
        user_parts.push(format_web_results_context(&req.web_results));
    }

    let content = call_chat_completion(
        ai_config,
        system_prompt,
        &user_parts.join("\n\n"),
        0.35,
        cancel,
    )?;

    parse_raw_question_items(&content)
}

fn call_chat_completion(
    ai_config: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
    temperature: f32,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    let url = ai_config.chat_completions_url();
    let body = GenChatRequest {
        model: ai_config.model.trim().to_string(),
        messages: vec![
            GenMessage {
                role: "system".to_string(),
                content: system_prompt.to_string(),
            },
            GenMessage {
                role: "user".to_string(),
                content: user_prompt.to_string(),
            },
        ],
        temperature,
        stream: false,
    };

    let mut response = send_json_with_retry(&url, &ai_config.api_key, &body, None, cancel, None)
        .with_context(|| format!("连接 AI 接口失败：{url}"))?;

    let status = response.status().as_u16();
    let raw = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        let snippet: String = raw.chars().take(280).collect();
        return Err(anyhow!("AI 接口返回错误（HTTP {status}）：{snippet}"));
    }

    let parsed_resp: GenChatResponse =
        serde_json::from_str(&raw).context("解析 AI 出题响应失败")?;
    if let Some(err) = parsed_resp.error {
        return Err(anyhow!("AI 出题接口返回错误：{}", err.format_message()));
    }

    let content = parsed_resp
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message)
        .and_then(|m| m.content)
        .unwrap_or_default();
    if content.trim().is_empty() {
        bail!("AI 未返回任何内容");
    }
    Ok(content)
}

fn parse_raw_question_items(raw_reply: &str) -> Result<Vec<Value>> {
    if let Ok(arr_str) = extract_json_array(raw_reply)
        && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&arr_str)
    {
        return Ok(items);
    }
    let payload = extract_json_payload(raw_reply)?;
    let val: Value = serde_json::from_str(&payload).context("解析题目 JSON 结构失败")?;
    match val {
        Value::Array(items) => Ok(items),
        Value::Object(mut map) => {
            if let Some(Value::Array(items)) = map.remove("questions") {
                Ok(items)
            } else {
                bail!("JSON 对象中未找到 `questions` 数组")
            }
        }
        _ => bail!("未能从 AI 回复中解析题目数组"),
    }
}

/// Bracket-balanced JSON array extractor that respects JSON string literals and escapes,
/// and requires the first non-whitespace element after `[` to be `{` so prose citing `[S1]`
/// before or after the JSON array never breaks extraction.
pub fn extract_json_array(raw: &str) -> Result<String> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut fallback: Option<String> = None;

    for (start, ch) in raw.char_indices() {
        if ch != '[' {
            continue;
        }
        // Check that first non-whitespace char after `[` is `{`.
        let after = &raw[(start + 1)..];
        let Some(first_non_ws) = after.chars().find(|c| !c.is_whitespace()) else {
            continue;
        };
        if first_non_ws != '{' {
            continue;
        }

        // Scan forward with JSON string/escape awareness to find matching `]`.
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escape = false;
        let mut end_idx = None;

        for (rel_idx, c) in raw[start..].char_indices() {
            if in_string {
                if escape {
                    escape = false;
                } else if c == '\\' {
                    escape = true;
                } else if c == '"' {
                    in_string = false;
                }
            } else {
                match c {
                    '"' => in_string = true,
                    '[' => depth += 1,
                    ']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end_idx = Some(start + rel_idx);
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(end) = end_idx
            && end < len
            && bytes[end] == b']'
        {
            let slice = &raw[start..=end];
            if serde_json::from_str::<Value>(slice)
                .ok()
                .is_some_and(|v| v.is_array())
            {
                return Ok(slice.to_string());
            }
            if fallback
                .as_ref()
                .is_none_or(|prev| slice.len() > prev.len())
            {
                fallback = Some(slice.to_string());
            }
        }
    }

    if let Some(best) = fallback {
        return Ok(best);
    }
    bail!("未能从 AI 回复中提取有效 JSON 题目数组")
}

/// Extracts a valid JSON array (preferred) or top-level JSON object from a model reply.
pub fn extract_json_payload(raw: &str) -> Result<String> {
    if let Ok(arr) = extract_json_array(raw) {
        return Ok(arr);
    }

    // Fallback: bracket-balanced `{ ... }` object extraction.
    for (start, ch) in raw.char_indices() {
        if ch != '{' {
            continue;
        }
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escape = false;

        for (rel_idx, c) in raw[start..].char_indices() {
            if in_string {
                if escape {
                    escape = false;
                } else if c == '\\' {
                    escape = true;
                } else if c == '"' {
                    in_string = false;
                }
            } else {
                match c {
                    '"' => in_string = true,
                    '{' => depth += 1,
                    '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            let slice = &raw[start..=(start + rel_idx)];
                            if serde_json::from_str::<Value>(slice)
                                .ok()
                                .is_some_and(|v| v.is_object())
                            {
                                return Ok(slice.to_string());
                            }
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    bail!("未能从 AI 回复中提取有效 JSON 题目数组")
}

/// Per-item validator, deduplicator, and `ChunkAnchor` binder for Stage 3.
pub struct DraftValidator {
    pub accepted: Vec<Question>,
    pub dropped_duplicates: usize,
    pub skipped_invalid: usize,
    pub warnings: Vec<String>,
    seen_normalized_stems: Vec<String>,
    seen_exact_stems: HashSet<String>,
    seen_ids: HashSet<String>,
    default_difficulty: String,
    next_seq: usize,
}

impl DraftValidator {
    pub fn new(existing_stems: &[String], default_difficulty: &str) -> Self {
        let mut seen_normalized_stems = Vec::with_capacity(existing_stems.len());
        let mut seen_exact_stems = HashSet::with_capacity(existing_stems.len());
        for s in existing_stems {
            let norm = normalize_stem(s);
            if !norm.is_empty() && seen_exact_stems.insert(norm.clone()) {
                seen_normalized_stems.push(norm);
            }
        }
        Self {
            accepted: Vec::new(),
            dropped_duplicates: 0,
            skipped_invalid: 0,
            warnings: Vec::new(),
            seen_normalized_stems,
            seen_exact_stems,
            seen_ids: HashSet::new(),
            default_difficulty: if default_difficulty.trim().is_empty() {
                "基础".to_string()
            } else {
                default_difficulty.trim().to_string()
            },
            next_seq: 1,
        }
    }

    /// Validates, deduplicates, and attaches `ChunkAnchor` references for one batch of raw JSON items.
    /// One malformed item never causes the remaining items in the batch to be discarded.
    pub fn ingest_batch(&mut self, items: Vec<Value>, batch_chunks: &[RetrievedChunk]) {
        for (idx, raw_item) in items.into_iter().enumerate() {
            let explicit_labels = extract_explicit_source_labels(&raw_item);
            let mut question =
                match parse_and_validate_single_item(raw_item, &self.default_difficulty) {
                    Ok(q) => q,
                    Err(err) => {
                        self.skipped_invalid += 1;
                        self.warnings
                            .push(format!("跳过第 {} 道格式异常题目：{err}", idx + 1));
                        continue;
                    }
                };

            let norm_stem = normalize_stem(&question.stem);
            if self.is_duplicate_stem(&norm_stem) {
                self.dropped_duplicates += 1;
                continue;
            }
            self.seen_exact_stems.insert(norm_stem.clone());
            self.seen_normalized_stems.push(norm_stem);

            // Bind ChunkAnchors from explicit labels or `[S#]` markers in explanation/source.
            let anchors = resolve_chunk_anchors(
                &explicit_labels,
                &question.explanation,
                &question.source,
                batch_chunks,
            );
            if !anchors.is_empty() {
                if question.source.trim().is_empty() {
                    question.source = anchors
                        .iter()
                        .map(|a| format!("{} · {}", a.source_name, a.location))
                        .collect::<Vec<_>>()
                        .join("；");
                }
                question.source_refs = anchors;
            }

            // Assign a unique stable ID.
            let mut id = format!("AI{:03}", self.next_seq);
            while self.seen_ids.contains(&id) {
                self.next_seq += 1;
                id = format!("AI{:03}", self.next_seq);
            }
            self.next_seq += 1;
            self.seen_ids.insert(id.clone());
            question.id = id;

            self.accepted.push(question);
        }
    }

    fn is_duplicate_stem(&self, norm_stem: &str) -> bool {
        if self.seen_exact_stems.contains(norm_stem) {
            return true;
        }
        if norm_stem.chars().count() < 8 {
            return false;
        }
        self.seen_normalized_stems
            .iter()
            .any(|existing| stem_bigram_dice_similarity(existing, norm_stem) >= 0.85)
    }
}

fn parse_and_validate_single_item(mut raw: Value, default_difficulty: &str) -> Result<Question> {
    // Strip string-based `source_refs` if the model put `["S1"]` into `source_refs` directly
    // so deserialization into `Vec<ChunkAnchor>` does not fail!
    if let Some(obj) = raw.as_object_mut()
        && let Some(Value::Array(arr)) = obj.get("source_refs")
        && arr.iter().any(Value::is_string)
    {
        obj.remove("source_refs");
    }

    let mut q: Question = serde_json::from_value(raw).context("字段结构不合法")?;

    q.stem = q.stem.trim().to_string();
    if q.stem.is_empty() {
        bail!("缺少题干（stem）");
    }
    q.explanation = q.explanation.trim().to_string();
    q.source = q.source.trim().to_string();
    q.topic = q.topic.trim().to_string();
    q.chapter = if q.chapter.trim().is_empty() {
        "未分类".to_string()
    } else {
        q.chapter.trim().to_string()
    };
    q.difficulty = if q.difficulty.trim().is_empty() {
        default_difficulty.to_string()
    } else {
        q.difficulty.trim().to_string()
    };
    q.tags = q
        .tags
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();

    if q.question_type.is_objective() {
        if q.question_type == QuestionType::Judge && q.options.is_empty() {
            q.options.insert("A".to_string(), "正确".to_string());
            q.options.insert("B".to_string(), "错误".to_string());
        }
        if q.options.len() < 2 {
            bail!("客观题选项数量少于 2 个");
        }
        let normalized_options: BTreeMap<String, String> = q
            .options
            .iter()
            .map(|(k, v)| (k.trim().to_uppercase(), v.trim().to_string()))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .collect();
        if normalized_options.len() < 2 {
            bail!("有效选项不足 2 个");
        }
        q.options = normalized_options;

        let normalized_answer = q.normalized_answer();
        if normalized_answer.is_empty() {
            bail!("缺少正确答案");
        }
        for key in &normalized_answer {
            if !q.options.contains_key(key) {
                bail!("答案选项 `{key}` 不存在于 options 中");
            }
        }
        q.answer = normalized_answer;

        if q.answer.len() > 1 && q.question_type == QuestionType::Single {
            q.question_type = QuestionType::Multiple;
        } else if q.answer.len() == 1 && q.question_type == QuestionType::Multiple {
            q.question_type = QuestionType::Single;
        }
    } else {
        q.options.clear();
        let normalized_answer = q.normalized_answer();
        match q.question_type {
            QuestionType::FillBlank if normalized_answer.is_empty() => {
                bail!("填空题缺少标准答案");
            }
            QuestionType::ShortAnswer
                if normalized_answer.is_empty() && q.explanation.is_empty() =>
            {
                bail!("简答题缺少参考答案与解析");
            }
            _ => {}
        }
        q.answer = normalized_answer;
    }

    Ok(q)
}

fn extract_explicit_source_labels(raw: &Value) -> Vec<String> {
    let mut labels = Vec::new();
    let Some(obj) = raw.as_object() else {
        return labels;
    };

    for field in [
        "source_refs_labels",
        "source_labels",
        "source_label",
        "source_refs",
    ] {
        let Some(val) = obj.get(field) else {
            continue;
        };
        match val {
            Value::String(s) => collect_source_labels_from_str(s, &mut labels),
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        collect_source_labels_from_str(s, &mut labels);
                    }
                }
            }
            _ => {}
        }
    }
    labels
}

fn collect_source_labels_from_str(s: &str, out: &mut Vec<String>) {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return;
    }
    // Accept both bare `"S1"` and bracketed `"[S1]"` or `"[S1, S2]"`.
    let bracketed = extract_cited_labels(trimmed);
    if !bracketed.is_empty() {
        out.extend(bracketed);
        return;
    }
    for token in
        trimmed.split(|c: char| matches!(c, ',' | '，' | '、' | ';' | '；') || c.is_whitespace())
    {
        let tok = token.trim();
        let mut chars = tok.chars();
        if let Some(prefix) = chars.next()
            && matches!(prefix, 'S' | 's')
        {
            let rest: String = chars.collect();
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                out.push(format!("S{rest}"));
            }
        }
    }
}

fn resolve_chunk_anchors(
    explicit_labels: &[String],
    explanation: &str,
    source: &str,
    batch_chunks: &[RetrievedChunk],
) -> Vec<ChunkAnchor> {
    if batch_chunks.is_empty() {
        return Vec::new();
    }

    let mut all_labels: Vec<String> = explicit_labels.to_vec();
    all_labels.extend(extract_cited_labels(explanation));
    all_labels.extend(extract_cited_labels(source));

    let mut anchors = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();

    for label in all_labels {
        let Some(num_str) = label.strip_prefix('S').or_else(|| label.strip_prefix('s')) else {
            continue;
        };
        let Ok(one_based) = num_str.parse::<usize>() else {
            continue;
        };
        if one_based == 0 {
            continue;
        }
        if let Some(chunk) = batch_chunks.get(one_based - 1)
            && seen_keys.insert((chunk.source_id.clone(), chunk.chunk_id.clone()))
        {
            anchors.push(chunk.anchor());
        }
    }

    anchors
}

pub fn normalize_stem(stem: &str) -> String {
    stem.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn stem_bigram_dice_similarity(a: &str, b: &str) -> f32 {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    if ca.len() < 2 || cb.len() < 2 {
        return if a == b { 1.0 } else { 0.0 };
    }

    let mut counts_a: HashMap<(char, char), usize> = HashMap::new();
    for pair in ca.windows(2) {
        *counts_a.entry((pair[0], pair[1])).or_insert(0) += 1;
    }

    let mut intersection = 0usize;
    for pair in cb.windows(2) {
        if let Some(cnt) = counts_a.get_mut(&(pair[0], pair[1]))
            && *cnt > 0
        {
            *cnt -= 1;
            intersection += 1;
        }
    }

    let total = (ca.len() - 1) + (cb.len() - 1);
    (2.0 * intersection as f32) / (total as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use checkpoint_core::parse_bank_json;

    fn sample_chunk(id: &str, source_id: &str, name: &str, loc: &str) -> RetrievedChunk {
        RetrievedChunk {
            source_id: source_id.into(),
            source_name: name.into(),
            chunk_id: id.into(),
            location: loc.into(),
            text: format!("测试内容 {name} {loc}"),
            score: 1.0,
            page_or_slide: Some(12),
            section_path: vec!["第一章".into(), "二叉树".into()],
        }
    }

    #[test]
    fn extract_json_array_ignores_s1_citations_before_and_prose_after() {
        let reply = "根据参考资料 [S1] 与 [S2]，下面为你整理题目（详见 [W1]）：\n\
```json\n\
[\n\
  {\n\
    \"id\": \"AI001\",\n\
    \"type\": \"single\",\n\
    \"stem\": \"关于数组索引 [0] 与引用 [S1] 的说法，哪项正确？\",\n\
    \"options\": {\"A\": \"选项A [含括号]\", \"B\": \"选项B\"},\n\
    \"answer\": [\"A\"],\n\
    \"explanation\": \"详见 [S1] 原文。\"\n\
  }\n\
]\n\
```\n\
以上题目均已校验完毕，可结合 [S1] 复习。";

        let extracted = extract_json_array(reply).unwrap();
        let parsed = parse_bank_json(&extracted).unwrap();
        assert_eq!(parsed.questions.len(), 1);
        assert!(parsed.questions[0].stem.contains("[S1]"));
        assert_eq!(
            parsed.questions[0].options.get("A").map(String::as_str),
            Some("选项A [含括号]")
        );
    }

    #[test]
    fn per_item_validation_survives_bad_item_deduplicates_and_binds_chunk_anchors() {
        let chunks = vec![
            sample_chunk("c1", "src1", "数据结构讲义.pdf", "第 12 页"),
            sample_chunk("c2", "src2", "操作系统笔记.md", "进程调度"),
        ];

        let raw_items: Vec<Value> = serde_json::from_str(
            r#"[
                {
                    "type": "single",
                    "chapter": "二叉树",
                    "stem": "二叉搜索树中序遍历的结果是什么？",
                    "options": {"A": "升序序列", "B": "降序序列", "C": "随机序列", "D": "层次序列"},
                    "answer": ["A"],
                    "explanation": "由 BST 性质可知左子树均小于根 [S1]。",
                    "source_refs_labels": ["S1"]
                },
                {
                    "type": "single",
                    "stem": "这是一道损坏的题目（答案键不在选项中）",
                    "options": {"A": "甲", "B": "乙"},
                    "answer": ["Z"]
                },
                {
                    "type": "single",
                    "stem": "已有重复题干：什么是死锁的四个必要条件？",
                    "options": {"A": "互斥等", "B": "其他"},
                    "answer": ["A"]
                },
                {
                    "type": "fill_blank",
                    "chapter": "调度",
                    "stem": "时间片轮转调度算法又称 ____ 调度。",
                    "answer": ["RR", "Round-Robin"],
                    "explanation": "见笔记 [S2] 进程调度一节。"
                },
                {
                    "type": "short_answer",
                    "chapter": "综合",
                    "stem": "简述进程与线程的核心区别。",
                    "answer": ["进程是资源分配基本单位，线程是调度基本单位"],
                    "explanation": "参考 [S2]。",
                    "source_refs": ["S2"]
                }
            ]"#,
        )
        .unwrap();

        let existing = vec!["已有重复题干：什么是死锁的四个必要条件".to_string()];
        let mut validator = DraftValidator::new(&existing, "中等");
        validator.ingest_batch(raw_items, &chunks);

        // 1 invalid skipped, 1 duplicate dropped, 3 valid questions survive!
        assert_eq!(validator.skipped_invalid, 1);
        assert_eq!(validator.dropped_duplicates, 1);
        assert_eq!(validator.accepted.len(), 3);

        // First question bound to S1 ChunkAnchor.
        let q1 = &validator.accepted[0];
        assert_eq!(q1.question_type, QuestionType::Single);
        assert_eq!(q1.source_refs.len(), 1);
        assert_eq!(q1.source_refs[0].source_id, "src1");
        assert_eq!(q1.source_refs[0].chunk_id, "c1");
        assert_eq!(q1.source_refs[0].location, "第 12 页");
        assert_eq!(q1.source_refs[0].page_or_slide, Some(12));

        // FillBlank question bound via `[S2]` in explanation.
        let q2 = &validator.accepted[1];
        assert_eq!(q2.question_type, QuestionType::FillBlank);
        assert!(q2.options.is_empty());
        assert_eq!(q2.source_refs.len(), 1);
        assert_eq!(q2.source_refs[0].source_id, "src2");
        assert_eq!(q2.source_refs[0].chunk_id, "c2");

        // ShortAnswer question bound even though model placed `["S2"]` into `source_refs`.
        let q3 = &validator.accepted[2];
        assert_eq!(q3.question_type, QuestionType::ShortAnswer);
        assert_eq!(q3.source_refs.len(), 1);
        assert_eq!(q3.source_refs[0].chunk_id, "c2");
    }

    #[test]
    fn balanced_sampling_round_robins_across_sources() {
        let chunks = vec![
            sample_chunk("a1", "srcA", "A.pdf", "P1"),
            sample_chunk("a2", "srcA", "A.pdf", "P2"),
            sample_chunk("a3", "srcA", "A.pdf", "P3"),
            sample_chunk("b1", "srcB", "B.md", "S1"),
            sample_chunk("b2", "srcB", "B.md", "S2"),
            sample_chunk("c1", "srcC", "C.pptx", "Slide 1"),
        ];
        let sampled = balanced_sample_chunks(&chunks, 4, 0);
        assert_eq!(sampled.len(), 4);
        let src_ids: Vec<&str> = sampled.iter().map(|c| c.source_id.as_str()).collect();
        assert_eq!(src_ids, vec!["srcA", "srcB", "srcC", "srcA"]);
    }

    #[test]
    fn extract_json_array_handles_escaped_quotes_and_brackets_in_strings() {
        let reply = "参见 [S1] 与 [S2]：\n[\n  {\"type\":\"single\",\"stem\":\"字符串 \\\"[escaped]\\\" 含 ] 符号\",\"options\":{\"A\":\"1\",\"B\":\"2\"},\"answer\":[\"A\"]}\n]\n完毕 [S3]。";
        let extracted = extract_json_array(reply).unwrap();
        let parsed = parse_bank_json(&extracted).unwrap();
        assert_eq!(parsed.questions.len(), 1);
        assert!(parsed.questions[0].stem.contains("\"[escaped]\""));
    }

    #[test]
    fn deduplicates_near_identical_stems_within_same_batch() {
        let chunks = vec![sample_chunk("c1", "src1", "讲义.pdf", "P1")];
        let raw_items: Vec<Value> = serde_json::from_str(
            r#"[
                {
                    "type": "single",
                    "stem": "红黑树的查找时间复杂度最坏情况下是多少？",
                    "options": {"A": "O(log n)", "B": "O(n)"},
                    "answer": ["A"],
                    "source_label": "S1"
                },
                {
                    "type": "single",
                    "stem": "红黑树的查找时间复杂度最坏情况下是多少",
                    "options": {"A": "O(log n)", "B": "O(n)"},
                    "answer": ["A"],
                    "source_label": "S1"
                }
            ]"#,
        )
        .unwrap();

        let mut validator = DraftValidator::new(&[], "中等");
        validator.ingest_batch(raw_items, &chunks);
        assert_eq!(validator.accepted.len(), 1);
        assert_eq!(validator.dropped_duplicates, 1);
        assert_eq!(validator.accepted[0].source_refs.len(), 1);
    }

    #[test]
    fn quiz_generation_request_total_and_batch_splitting() {
        let req = QuizGenerationRequest {
            workspace_name: "数据结构".into(),
            topic: "树与图".into(),
            single_count: 8,
            multiple_count: 5,
            judge_count: 4,
            fill_blank_count: 3,
            short_answer_count: 2,
            difficulty: "中等".into(),
            source_chunks: Vec::new(),
            source_outlines: Vec::new(),
            web_results: Vec::new(),
            existing_stems: Vec::new(),
        };
        assert_eq!(req.total_count(), 22);
        let batches = split_into_batch_quotas(&req);
        assert_eq!(batches.len(), 3);
        assert!(batches.iter().all(|b| b.total() <= MAX_BATCH_SIZE));
        assert_eq!(batches.iter().map(BatchQuota::total).sum::<usize>(), 22);
    }
}
