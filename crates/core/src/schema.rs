use crate::materials::ChunkAnchor;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QuestionType {
    #[default]
    Single,
    Multiple,
    Judge,
    FillBlank,
    #[serde(alias = "flashcard")]
    ShortAnswer,
}

impl QuestionType {
    pub fn all() -> [QuestionType; 5] {
        [
            Self::Single,
            Self::Multiple,
            Self::Judge,
            Self::FillBlank,
            Self::ShortAnswer,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "单选题",
            Self::Multiple => "多选题",
            Self::Judge => "判断题",
            Self::FillBlank => "填空题",
            Self::ShortAnswer => "简答题",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Single => "单选",
            Self::Multiple => "多选",
            Self::Judge => "判断",
            Self::FillBlank => "填空",
            Self::ShortAnswer => "简答",
        }
    }

    pub fn is_multi(self) -> bool {
        matches!(self, Self::Multiple)
    }

    pub fn is_self_graded(self) -> bool {
        matches!(self, Self::ShortAnswer)
    }

    pub fn is_objective(self) -> bool {
        matches!(self, Self::Single | Self::Multiple | Self::Judge)
    }
}

fn default_chapter() -> String {
    "未分类".to_string()
}

fn default_difficulty() -> String {
    "基础".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub question_type: QuestionType,
    #[serde(default = "default_chapter")]
    pub chapter: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default = "default_difficulty")]
    pub difficulty: String,
    pub stem: String,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default)]
    pub answer: Vec<String>,
    #[serde(default)]
    pub explanation: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_refs: Vec<ChunkAnchor>,
}

impl Question {
    pub fn ordered_options(&self) -> Vec<(&str, &str)> {
        self.options
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    pub fn normalized_answer(&self) -> Vec<String> {
        if self.question_type.is_objective() {
            let mut ans: Vec<String> = self
                .answer
                .iter()
                .map(|s| s.trim().to_uppercase())
                .filter(|s| !s.is_empty())
                .collect();
            ans.sort();
            ans.dedup();
            ans
        } else {
            let mut seen = HashSet::new();
            let mut ans = Vec::new();
            for item in &self.answer {
                let trimmed = item.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    ans.push(trimmed.to_string());
                }
            }
            ans
        }
    }

    pub fn answer_display(&self) -> String {
        let ans = self.normalized_answer();
        match self.question_type {
            QuestionType::Judge => {
                if ans.len() == 1
                    && let Some(text) = self.options.get(&ans[0])
                {
                    return format!("{}（{}）", ans[0], text);
                }
                ans.join("、")
            }
            QuestionType::FillBlank => ans.join(" / "),
            QuestionType::ShortAnswer => {
                if !ans.is_empty() {
                    ans.join("\n")
                } else if !self.explanation.trim().is_empty() {
                    self.explanation.trim().to_string()
                } else {
                    "（见参考解析）".to_string()
                }
            }
            QuestionType::Single | QuestionType::Multiple => ans.join("、"),
        }
    }

    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        self.id.to_lowercase().contains(query_lower)
            || self.stem.to_lowercase().contains(query_lower)
            || self.chapter.to_lowercase().contains(query_lower)
            || self.topic.to_lowercase().contains(query_lower)
            || self.explanation.to_lowercase().contains(query_lower)
            || self
                .tags
                .iter()
                .any(|t| t.to_lowercase().contains(query_lower))
            || self
                .options
                .values()
                .any(|v| v.to_lowercase().contains(query_lower))
            || self
                .answer
                .iter()
                .any(|a| a.to_lowercase().contains(query_lower))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionBankMeta {
    pub id: String,
    #[serde(default)]
    pub workspace_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source_file: Option<String>,
    pub imported_at: DateTime<Utc>,
    pub question_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionBank {
    pub meta: QuestionBankMeta,
    pub questions: Vec<Question>,
    #[serde(skip)]
    id_index: HashMap<String, usize>,
    #[serde(skip)]
    revision: u64,
}

impl<'de> Deserialize<'de> for QuestionBank {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawQuestionBank {
            meta: QuestionBankMeta,
            questions: Vec<Question>,
        }
        let raw = RawQuestionBank::deserialize(deserializer)?;
        Ok(Self::new(raw.meta, raw.questions))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSummary {
    pub name: String,
    pub count: usize,
}

impl QuestionBank {
    pub fn new(meta: QuestionBankMeta, questions: Vec<Question>) -> Self {
        let mut bank = Self {
            meta,
            questions,
            id_index: HashMap::new(),
            revision: 1,
        };
        bank.rebuild_index();
        bank
    }

    pub fn rebuild_index(&mut self) {
        self.id_index.clear();
        self.id_index.reserve(self.questions.len());
        for (idx, q) in self.questions.iter().enumerate() {
            self.id_index.entry(q.id.clone()).or_insert(idx);
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn chapters(&self) -> Vec<ChapterSummary> {
        let mut order: Vec<String> = Vec::new();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for q in &self.questions {
            if !counts.contains_key(&q.chapter) {
                order.push(q.chapter.clone());
            }
            *counts.entry(q.chapter.clone()).or_insert(0) += 1;
        }
        order
            .into_iter()
            .map(|name| {
                let count = counts.get(&name).copied().unwrap_or(0);
                ChapterSummary { name, count }
            })
            .collect()
    }

    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for q in &self.questions {
            for tag in &q.tags {
                *counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list
    }

    /// Returns `(single, multiple, judge)` counts for backward compatibility.
    pub fn type_counts(&self) -> (usize, usize, usize) {
        let mut single = 0;
        let mut multiple = 0;
        let mut judge = 0;
        for q in &self.questions {
            match q.question_type {
                QuestionType::Single => single += 1,
                QuestionType::Multiple => multiple += 1,
                QuestionType::Judge => judge += 1,
                QuestionType::FillBlank | QuestionType::ShortAnswer => {}
            }
        }
        (single, multiple, judge)
    }

    /// Returns counts for every `QuestionType` present in the bank.
    pub fn all_type_counts(&self) -> HashMap<QuestionType, usize> {
        let mut counts = HashMap::new();
        for q in &self.questions {
            *counts.entry(q.question_type).or_insert(0) += 1;
        }
        counts
    }

    pub fn type_count(&self, qt: QuestionType) -> usize {
        self.questions
            .iter()
            .filter(|q| q.question_type == qt)
            .count()
    }

    /// O(1) lookup by question ID using the internal index, with a safe linear fallback if
    /// `questions` was mutated directly without calling `rebuild_index()`.
    pub fn question_by_id(&self, id: &str) -> Option<&Question> {
        if let Some(&idx) = self.id_index.get(id)
            && let Some(q) = self.questions.get(idx)
            && q.id == id
        {
            return Some(q);
        }
        if self.id_index.len() != self.questions.len() {
            return self.questions.iter().find(|q| q.id == id);
        }
        None
    }

    pub fn search(&self, query: &str) -> Vec<&Question> {
        let q_lower = query.trim().to_lowercase();
        self.questions
            .iter()
            .filter(|q| q.matches_query(&q_lower))
            .collect()
    }
}

#[derive(Debug, Deserialize)]
struct WrappedBankPayload {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    questions: Vec<Question>,
}

#[derive(Debug)]
pub struct ParsedBankPayload {
    pub suggested_name: Option<String>,
    pub description: String,
    pub questions: Vec<Question>,
}

/// Parses either a JSON array of questions (such as `习概选择题题库.json`) or a
/// wrapped `{ "name": ..., "questions": [...] }` object, normalizing and validating all items.
pub fn parse_bank_json(raw: &str) -> Result<ParsedBankPayload> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        bail!("JSON 内容为空");
    }

    let (suggested_name, description, mut questions) = if trimmed.starts_with('[') {
        let questions: Vec<Question> =
            serde_json::from_str(trimmed).context("题库 JSON 数组解析失败，请检查格式是否正确")?;
        (None, String::new(), questions)
    } else if trimmed.starts_with('{') {
        let payload: WrappedBankPayload = serde_json::from_str(trimmed)
            .context("题库 JSON 对象解析失败，需要包含 questions 数组")?;
        (
            payload.name,
            payload.description.unwrap_or_default(),
            payload.questions,
        )
    } else {
        bail!("不支持的 JSON 顶层结构，请提供题目数组 `[...]` 或包含 `questions` 字段的对象");
    };

    if questions.is_empty() {
        bail!("题库中没有包含任何题目");
    }

    let mut seen_ids: HashSet<String> = HashSet::new();
    for (idx, q) in questions.iter_mut().enumerate() {
        let num = idx + 1;

        q.stem = q.stem.trim().to_string();
        if q.stem.is_empty() {
            bail!("第 {num} 题缺少题干（stem）");
        }
        q.explanation = q.explanation.trim().to_string();

        if q.question_type.is_objective() {
            if q.options.is_empty() {
                bail!("第 {num} 题（{}）缺少选项（options）", q.id);
            }

            // Normalize option keys to uppercase trimmed strings.
            let normalized_options: BTreeMap<String, String> = q
                .options
                .iter()
                .map(|(k, v)| (k.trim().to_uppercase(), v.trim().to_string()))
                .filter(|(k, _)| !k.is_empty())
                .collect();
            if normalized_options.is_empty() {
                bail!("第 {num} 题的选项键为空");
            }
            q.options = normalized_options;

            // Normalize answer list.
            let normalized_answer = q.normalized_answer();
            if normalized_answer.is_empty() {
                bail!("第 {num} 题缺少正确答案（answer）");
            }
            for key in &normalized_answer {
                if !q.options.contains_key(key) {
                    bail!("第 {num} 题的答案选项 `{key}` 不存在于 options 中");
                }
            }
            q.answer = normalized_answer;

            // Auto-upgrade single to multiple if answer has > 1 keys.
            if q.answer.len() > 1 && q.question_type == QuestionType::Single {
                q.question_type = QuestionType::Multiple;
            }
        } else {
            // FillBlank & ShortAnswer: allow empty options.
            if !q.options.is_empty() {
                q.options = q
                    .options
                    .iter()
                    .map(|(k, v)| (k.trim().to_uppercase(), v.trim().to_string()))
                    .filter(|(k, _)| !k.is_empty())
                    .collect();
            }

            let normalized_answer = q.normalized_answer();
            match q.question_type {
                QuestionType::FillBlank if normalized_answer.is_empty() => {
                    bail!("第 {num} 题（填空题）缺少正确答案（answer）");
                }
                QuestionType::ShortAnswer
                    if normalized_answer.is_empty() && q.explanation.is_empty() =>
                {
                    bail!("第 {num} 题（简答题）缺少参考答案（answer 或 explanation）");
                }
                _ => {}
            }
            q.answer = normalized_answer;
        }

        if q.chapter.trim().is_empty() {
            q.chapter = default_chapter();
        } else {
            q.chapter = q.chapter.trim().to_string();
        }
        if q.difficulty.trim().is_empty() {
            q.difficulty = default_difficulty();
        } else {
            q.difficulty = q.difficulty.trim().to_string();
        }

        // Ensure unique stable domain ID.
        let mut candidate_id = q.id.trim().to_string();
        if candidate_id.is_empty() {
            candidate_id = format!("Q{:04}", num);
        }
        if seen_ids.contains(&candidate_id) {
            let mut suffix = 2usize;
            loop {
                let next_id = format!("{candidate_id}_{suffix}");
                if !seen_ids.contains(&next_id) {
                    candidate_id = next_id;
                    break;
                }
                suffix += 1;
            }
        }
        seen_ids.insert(candidate_id.clone());
        q.id = candidate_id;
    }

    Ok(ParsedBankPayload {
        suggested_name,
        description,
        questions,
    })
}
