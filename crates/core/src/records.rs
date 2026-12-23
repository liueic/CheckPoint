use crate::fsrs::{FsrsCardState, FsrsRating, schedule_card};
use crate::materials::sha256_hex;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QuestionProgress {
    pub question_id: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub correct_count: u32,
    #[serde(default)]
    pub wrong_count: u32,
    #[serde(default)]
    pub consecutive_correct: u32,
    #[serde(default)]
    pub in_wrong_book: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub last_selected: Vec<String>,
    #[serde(default)]
    pub last_correct: Option<bool>,
    #[serde(default)]
    pub last_answered_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsrs: Option<FsrsCardState>,
}

impl QuestionProgress {
    pub fn new(question_id: impl Into<String>) -> Self {
        Self {
            question_id: question_id.into(),
            ..Default::default()
        }
    }

    pub fn apply_attempt(
        &mut self,
        selected: Vec<String>,
        is_correct: bool,
        mastery_streak: u32,
        now: DateTime<Utc>,
    ) {
        self.attempts += 1;
        self.last_selected = selected;
        self.last_correct = Some(is_correct);
        self.last_answered_at = Some(now);

        if is_correct {
            self.correct_count += 1;
            self.consecutive_correct += 1;
            if self.in_wrong_book
                && mastery_streak > 0
                && self.consecutive_correct >= mastery_streak
            {
                self.in_wrong_book = false;
            }
        } else {
            self.wrong_count += 1;
            self.consecutive_correct = 0;
            self.in_wrong_book = true;
        }

        let auto_rating = if is_correct {
            FsrsRating::Good
        } else {
            FsrsRating::Again
        };
        self.fsrs = Some(schedule_card(self.fsrs.as_ref(), auto_rating, now));
    }

    /// Alias for `apply_attempt`.
    pub fn record_attempt(
        &mut self,
        selected: Vec<String>,
        is_correct: bool,
        mastery_streak: u32,
        now: DateTime<Utc>,
    ) {
        self.apply_attempt(selected, is_correct, mastery_streak, now);
    }

    /// Applies an explicit manual FSRS rating starting from `prior` so re-rating after
    /// automatic grading on submit never double-counts `reps`.
    pub fn apply_fsrs_rating(
        &mut self,
        prior: Option<FsrsCardState>,
        rating: FsrsRating,
        now: DateTime<Utc>,
    ) {
        self.fsrs = Some(schedule_card(prior.as_ref(), rating, now));
    }

    pub fn accuracy(&self) -> f32 {
        if self.attempts == 0 {
            0.0
        } else {
            self.correct_count as f32 / self.attempts as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MockExamConfig {
    pub title: String,
    /// Optional bank IDs within the active workspace; empty means all banks in the workspace.
    #[serde(default)]
    pub bank_ids: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<String>,
    pub single_count: usize,
    pub multiple_count: usize,
    pub judge_count: usize,
    pub single_score: f32,
    pub multiple_score: f32,
    pub judge_score: f32,
    #[serde(default)]
    pub duration_minutes: u32,
    #[serde(default = "default_true")]
    pub shuffle_questions: bool,
}

fn default_true() -> bool {
    true
}

impl Default for MockExamConfig {
    fn default() -> Self {
        Self {
            title: "全真模拟考试".to_string(),
            bank_ids: Vec::new(),
            chapters: Vec::new(),
            single_count: 30,
            multiple_count: 20,
            judge_count: 10,
            single_score: 1.0,
            multiple_score: 2.0,
            judge_score: 1.0,
            duration_minutes: 60,
            shuffle_questions: true,
        }
    }
}

impl MockExamConfig {
    pub fn total_requested(&self) -> usize {
        self.single_count + self.multiple_count + self.judge_count
    }

    pub fn max_possible_score(&self) -> f32 {
        self.single_count as f32 * self.single_score
            + self.multiple_count as f32 * self.multiple_score
            + self.judge_count as f32 * self.judge_score
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExamAnswerRecord {
    pub question_id: String,
    /// When drawn from a multi-bank workspace exam, identifies the originating bank and question.
    #[serde(default)]
    pub source_bank_id: Option<String>,
    #[serde(default)]
    pub source_question_id: Option<String>,
    pub selected: Vec<String>,
    pub is_correct: bool,
    pub earned_score: f32,
    pub max_score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MockExamResult {
    pub id: String,
    pub bank_id: String,
    pub title: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub duration_seconds: u64,
    pub total_questions: usize,
    pub correct_count: usize,
    pub earned_score: f32,
    pub max_score: f32,
    pub records: Vec<ExamAnswerRecord>,
}

impl MockExamResult {
    pub fn score_rate(&self) -> f32 {
        if self.max_score <= 0.0 {
            0.0
        } else {
            self.earned_score / self.max_score
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DailyStudyStat {
    pub date: String,
    pub answered: u32,
    pub correct: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationRecord {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_id: Option<String>,
    pub source_name: String,
    pub location: String,
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

fn default_msg_id() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiChatMessage {
    #[serde(default = "default_msg_id")]
    pub id: String,
    pub role: AiRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<CitationRecord>,
    pub created_at: DateTime<Utc>,
}

impl AiChatMessage {
    pub fn new(role: AiRole, content: impl Into<String>) -> Self {
        Self {
            id: default_msg_id(),
            role,
            content: content.into(),
            reasoning: None,
            citations: Vec::new(),
            created_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatThread {
    pub id: String,
    pub workspace_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    #[serde(default)]
    pub messages: Vec<AiChatMessage>,
    pub updated_at: DateTime<Utc>,
}

/// Builds a filesystem-safe thread ID (no `:`, `/`, `\`) for a question-scoped conversation.
pub fn safe_question_thread_id(bank_id: &str, question_id: &str) -> String {
    let safe_bank: String = bank_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let hash_input = format!("{bank_id}\0{question_id}");
    let digest = sha256_hex(hash_input.as_bytes());
    let prefix = &digest[..12];
    format!("q_{safe_bank}_{prefix}")
}

pub fn new_notebook_thread_id() -> String {
    format!("nb_{}", Uuid::new_v4())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BankProgressData {
    pub bank_id: String,
    #[serde(default)]
    pub last_question_id: Option<String>,
    #[serde(default)]
    pub questions: HashMap<String, QuestionProgress>,
    #[serde(default)]
    pub exam_history: Vec<MockExamResult>,
    #[serde(default)]
    pub daily_stats: BTreeMap<String, DailyStudyStat>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub ai_chats: HashMap<String, Vec<AiChatMessage>>,
}

impl BankProgressData {
    pub fn new(bank_id: impl Into<String>) -> Self {
        Self {
            bank_id: bank_id.into(),
            ..Default::default()
        }
    }

    pub fn wrong_question_ids(&self) -> Vec<String> {
        let mut items: Vec<&QuestionProgress> = self
            .questions
            .values()
            .filter(|p| p.in_wrong_book)
            .collect();
        items.sort_by(|a, b| {
            b.wrong_count
                .cmp(&a.wrong_count)
                .then_with(|| b.last_answered_at.cmp(&a.last_answered_at))
                .then_with(|| a.question_id.cmp(&b.question_id))
        });
        items.into_iter().map(|p| p.question_id.clone()).collect()
    }

    pub fn favorite_question_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .questions
            .values()
            .filter(|p| p.favorite)
            .map(|p| p.question_id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Returns question IDs whose FSRS card is due at or before `now`, sorted most overdue first.
    pub fn due_question_ids(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut items: Vec<(&str, DateTime<Utc>)> = self
            .questions
            .values()
            .filter_map(|p| {
                let fsrs = p.fsrs.as_ref()?;
                if fsrs.due_at <= now {
                    Some((p.question_id.as_str(), fsrs.due_at))
                } else {
                    None
                }
            })
            .collect();
        items.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
        items.into_iter().map(|(id, _)| id.to_string()).collect()
    }

    /// Forecasts review volume for the next 7 UTC days starting at `now` (day 0 includes overdue).
    pub fn forecast_7_days(&self, now: DateTime<Utc>) -> Vec<(String, usize)> {
        let today = now.date_naive();
        let mut buckets = [0usize; 7];
        for p in self.questions.values() {
            let Some(fsrs) = p.fsrs.as_ref() else {
                continue;
            };
            let due_date = fsrs.due_at.date_naive();
            let offset = (due_date - today).num_days();
            if offset <= 0 {
                buckets[0] += 1;
            } else if offset < 7 {
                buckets[offset as usize] += 1;
            }
        }
        (0..7)
            .map(|d| {
                let label = (now + Duration::days(d as i64))
                    .format("%Y-%m-%d")
                    .to_string();
                (label, buckets[d])
            })
            .collect()
    }

    pub fn record_daily(&mut self, date_key: &str, is_correct: bool) {
        let entry = self
            .daily_stats
            .entry(date_key.to_string())
            .or_insert_with(|| DailyStudyStat {
                date: date_key.to_string(),
                answered: 0,
                correct: 0,
            });
        entry.answered += 1;
        if is_correct {
            entry.correct += 1;
        }
    }
}
