use crate::fsrs::FsrsCardState;
use crate::records::{BankProgressData, ExamAnswerRecord, MockExamConfig, MockExamResult};
use crate::schema::{Question, QuestionBank, QuestionType};
use chrono::{DateTime, Utc};
use rand::seq::SliceRandom;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub enum PracticeMode {
    Sequential,
    Chapter(String),
    Tag(String),
    WrongReview,
    SpacedReview,
    Favorites,
    Random(usize),
    MockExam(MockExamConfig),
}

impl PracticeMode {
    pub fn label(&self) -> String {
        match self {
            Self::Sequential => "顺序刷题".to_string(),
            Self::Chapter(ch) => format!("章节专项 · {ch}"),
            Self::Tag(tag) => format!("标签专项 · #{tag}"),
            Self::WrongReview => "错题重练".to_string(),
            Self::SpacedReview => "今日复习（FSRS）".to_string(),
            Self::Favorites => "收藏专项".to_string(),
            Self::Random(n) => format!("随机刷题（{n} 题）"),
            Self::MockExam(cfg) => cfg.title.clone(),
        }
    }

    pub fn is_mock_exam(&self) -> bool {
        matches!(self, Self::MockExam(_))
    }
}

#[derive(Debug, Clone)]
pub struct PracticeSession {
    pub mode: PracticeMode,
    pub bank_id: String,
    pub question_ids: Vec<String>,
    pub current_ix: usize,
    pub selections: HashMap<String, Vec<String>>,
    pub submitted: HashMap<String, bool>,
    /// Pre-attempt FSRS card state snapshot captured per question so manual FSRS re-rating
    /// after auto-grading on submit never double-counts `reps`.
    pub prior_fsrs: HashMap<String, Option<FsrsCardState>>,
    pub flagged: HashSet<String>,
    pub started_at: DateTime<Utc>,
    pub elapsed_seconds: u64,
    pub exam_finished: bool,
    pub exam_result: Option<MockExamResult>,
}

impl PracticeSession {
    pub fn build(
        bank: &QuestionBank,
        progress: &BankProgressData,
        mode: PracticeMode,
        resume_question_id: Option<&str>,
    ) -> Self {
        let mut rng = rand::rng();
        let question_ids: Vec<String> = match &mode {
            PracticeMode::Sequential => bank.questions.iter().map(|q| q.id.clone()).collect(),
            PracticeMode::Chapter(ch) => bank
                .questions
                .iter()
                .filter(|q| q.chapter == *ch)
                .map(|q| q.id.clone())
                .collect(),
            PracticeMode::Tag(tag) => bank
                .questions
                .iter()
                .filter(|q| q.tags.iter().any(|t| t == tag))
                .map(|q| q.id.clone())
                .collect(),
            PracticeMode::WrongReview => progress
                .wrong_question_ids()
                .into_iter()
                .filter(|id| bank.question_by_id(id).is_some())
                .collect(),
            PracticeMode::SpacedReview => progress
                .due_question_ids(Utc::now())
                .into_iter()
                .filter(|id| bank.question_by_id(id).is_some())
                .collect(),
            PracticeMode::Favorites => {
                let fav_set: HashSet<String> =
                    progress.favorite_question_ids().into_iter().collect();
                bank.questions
                    .iter()
                    .filter(|q| fav_set.contains(&q.id))
                    .map(|q| q.id.clone())
                    .collect()
            }
            PracticeMode::Random(limit) => {
                let mut ids: Vec<String> = bank.questions.iter().map(|q| q.id.clone()).collect();
                ids.shuffle(&mut rng);
                if *limit > 0 && ids.len() > *limit {
                    ids.truncate(*limit);
                }
                ids
            }
            PracticeMode::MockExam(cfg) => build_mock_exam_ids(bank, cfg),
        };

        let current_ix = if let Some(target_id) = resume_question_id {
            question_ids
                .iter()
                .position(|id| id == target_id)
                .unwrap_or(0)
        } else {
            0
        };

        // Pre-snapshot initial FSRS states for all questions in the session.
        let mut prior_fsrs = HashMap::with_capacity(question_ids.len());
        for qid in &question_ids {
            let state = progress.questions.get(qid).and_then(|p| p.fsrs.clone());
            prior_fsrs.insert(qid.clone(), state);
        }

        Self {
            mode,
            bank_id: bank.meta.id.clone(),
            question_ids,
            current_ix,
            selections: HashMap::new(),
            submitted: HashMap::new(),
            prior_fsrs,
            flagged: HashSet::new(),
            started_at: Utc::now(),
            elapsed_seconds: 0,
            exam_finished: false,
            exam_result: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.question_ids.is_empty()
    }

    pub fn len(&self) -> usize {
        self.question_ids.len()
    }

    pub fn current_question_id(&self) -> Option<&str> {
        self.question_ids.get(self.current_ix).map(String::as_str)
    }

    pub fn current_selection(&self) -> &[String] {
        self.current_question_id()
            .and_then(|id| self.selections.get(id))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_submitted(&self, question_id: &str) -> bool {
        if self.mode.is_mock_exam() {
            self.exam_finished
        } else {
            self.submitted.contains_key(question_id)
        }
    }

    pub fn submitted_result(&self, question_id: &str) -> Option<bool> {
        self.submitted.get(question_id).copied()
    }

    pub fn prior_fsrs_state(&self, question_id: &str) -> Option<FsrsCardState> {
        self.prior_fsrs.get(question_id).cloned().flatten()
    }

    pub fn snapshot_prior_fsrs(&mut self, question_id: &str, state: Option<FsrsCardState>) {
        self.prior_fsrs.insert(question_id.to_string(), state);
    }

    pub fn is_flagged(&self, question_id: &str) -> bool {
        self.flagged.contains(question_id)
    }

    pub fn toggle_flag(&mut self) {
        if let Some(id) = self.current_question_id().map(ToString::to_string)
            && !self.flagged.remove(&id)
        {
            self.flagged.insert(id);
        }
    }

    pub fn toggle_option(&mut self, question: &Question, option_key: &str) -> bool {
        if self.is_submitted(&question.id) {
            return false;
        }
        let key = option_key.trim().to_uppercase();
        if !question.options.contains_key(&key) {
            return false;
        }

        let entry = self.selections.entry(question.id.clone()).or_default();
        if question.question_type.is_multi() {
            if let Some(pos) = entry.iter().position(|k| k == &key) {
                entry.remove(pos);
            } else {
                entry.push(key);
                entry.sort();
            }
        } else {
            entry.clear();
            entry.push(key);
        }
        true
    }

    /// Sets the free-text answer for a `FillBlank` or `ShortAnswer` question.
    pub fn set_text_answer(&mut self, question: &Question, text: String) -> bool {
        if self.is_submitted(&question.id) {
            return false;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.selections.remove(&question.id);
        } else {
            self.selections
                .insert(question.id.clone(), vec![text]);
        }
        true
    }

    pub fn submit_current(&mut self, question: &Question) -> Option<(Vec<String>, bool)> {
        if self.mode.is_mock_exam() || self.submitted.contains_key(&question.id) {
            return None;
        }
        let selected = self
            .selections
            .get(&question.id)
            .cloned()
            .unwrap_or_default();
        if selected.is_empty() {
            return None;
        }
        let is_correct = grade_question(question, &selected);
        self.submitted.insert(question.id.clone(), is_correct);
        Some((selected, is_correct))
    }

    /// Snapshots the latest `progress` FSRS state before submitting so manual re-rating
    /// recomputes cleanly from the exact pre-attempt state.
    pub fn submit_current_with_progress(
        &mut self,
        question: &Question,
        progress: &BankProgressData,
    ) -> Option<(Vec<String>, bool)> {
        if self.mode.is_mock_exam() || self.submitted.contains_key(&question.id) {
            return None;
        }
        let prior = progress
            .questions
            .get(&question.id)
            .and_then(|p| p.fsrs.clone());
        self.prior_fsrs.insert(question.id.clone(), prior);
        self.submit_current(question)
    }

    /// Submits a self-graded outcome for `ShortAnswer` / flashcard questions.
    pub fn submit_self_grade(
        &mut self,
        question: &Question,
        is_correct: bool,
    ) -> Option<(Vec<String>, bool)> {
        if self.mode.is_mock_exam() || self.submitted.contains_key(&question.id) {
            return None;
        }
        let selected = self
            .selections
            .get(&question.id)
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                vec![if is_correct {
                    "已掌握".to_string()
                } else {
                    "需巩固".to_string()
                }]
            });
        self.selections
            .insert(question.id.clone(), selected.clone());
        self.submitted.insert(question.id.clone(), is_correct);
        Some((selected, is_correct))
    }

    pub fn retry_current(&mut self) {
        if self.mode.is_mock_exam() {
            return;
        }
        if let Some(id) = self.current_question_id().map(ToString::to_string) {
            self.selections.remove(&id);
            self.submitted.remove(&id);
        }
    }

    pub fn finish_exam(&mut self, bank: &QuestionBank) -> Option<MockExamResult> {
        let cfg = match &self.mode {
            PracticeMode::MockExam(cfg) => cfg.clone(),
            _ => return None,
        };
        if self.exam_finished {
            return self.exam_result.clone();
        }

        let mut records = Vec::with_capacity(self.question_ids.len());
        let mut correct_count = 0usize;
        let mut earned_score = 0.0f32;
        let mut max_score = 0.0f32;

        for qid in &self.question_ids {
            let Some(q) = bank.question_by_id(qid) else {
                continue;
            };
            let q_max = match q.question_type {
                QuestionType::Single => cfg.single_score,
                QuestionType::Multiple => cfg.multiple_score,
                QuestionType::Judge => cfg.judge_score,
                QuestionType::FillBlank | QuestionType::ShortAnswer => cfg.single_score,
            };
            let selected = self.selections.get(qid).cloned().unwrap_or_default();
            let is_correct = !selected.is_empty() && grade_question(q, &selected);
            let q_earned = if is_correct { q_max } else { 0.0 };

            if is_correct {
                correct_count += 1;
            }
            earned_score += q_earned;
            max_score += q_max;
            self.submitted.insert(qid.clone(), is_correct);

            records.push(ExamAnswerRecord {
                question_id: qid.clone(),
                source_bank_id: None,
                source_question_id: None,
                selected,
                is_correct,
                earned_score: q_earned,
                max_score: q_max,
            });
        }

        let finished_at = Utc::now();
        let duration_seconds = if self.elapsed_seconds > 0 {
            self.elapsed_seconds
        } else {
            (finished_at - self.started_at).num_seconds().max(0) as u64
        };

        let result = MockExamResult {
            id: Uuid::new_v4().to_string(),
            bank_id: bank.meta.id.clone(),
            title: cfg.title,
            started_at: self.started_at,
            finished_at,
            duration_seconds,
            total_questions: records.len(),
            correct_count,
            earned_score,
            max_score,
            records,
        };

        self.exam_finished = true;
        self.exam_result = Some(result.clone());
        Some(result)
    }

    pub fn go_prev(&mut self) -> bool {
        if self.current_ix > 0 {
            self.current_ix -= 1;
            true
        } else {
            false
        }
    }

    pub fn go_next(&mut self) -> bool {
        if self.current_ix + 1 < self.question_ids.len() {
            self.current_ix += 1;
            true
        } else {
            false
        }
    }

    pub fn jump_to(&mut self, ix: usize) -> bool {
        if ix < self.question_ids.len() {
            self.current_ix = ix;
            true
        } else {
            false
        }
    }

    pub fn answered_count(&self) -> usize {
        if self.mode.is_mock_exam() && !self.exam_finished {
            self.question_ids
                .iter()
                .filter(|id| {
                    self.selections
                        .get(*id)
                        .is_some_and(|sel| !sel.is_empty())
                })
                .count()
        } else {
            self.submitted.len()
        }
    }

    pub fn correct_count(&self) -> usize {
        self.submitted.values().filter(|&&ok| ok).count()
    }

    pub fn remaining_seconds(&self) -> Option<u64> {
        let PracticeMode::MockExam(cfg) = &self.mode else {
            return None;
        };
        if cfg.duration_minutes == 0 {
            return None;
        }
        let total = cfg.duration_minutes as u64 * 60;
        Some(total.saturating_sub(self.elapsed_seconds))
    }
}

fn normalize_free_text(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn grade_question(question: &Question, selected: &[String]) -> bool {
    match question.question_type {
        QuestionType::Single | QuestionType::Multiple | QuestionType::Judge => {
            let mut normalized_sel: Vec<String> = selected
                .iter()
                .map(|s| s.trim().to_uppercase())
                .filter(|s| !s.is_empty())
                .collect();
            normalized_sel.sort();
            normalized_sel.dedup();
            normalized_sel == question.normalized_answer()
        }
        QuestionType::FillBlank => {
            let accepted: Vec<String> = question
                .answer
                .iter()
                .map(|a| normalize_free_text(a))
                .filter(|a| !a.is_empty())
                .collect();
            if accepted.is_empty() || selected.is_empty() {
                return false;
            }
            if selected.len() == 1 {
                let candidate = normalize_free_text(&selected[0]);
                !candidate.is_empty() && accepted.iter().any(|a| a == &candidate)
            } else if selected.len() == accepted.len() {
                selected
                    .iter()
                    .zip(accepted.iter())
                    .all(|(s, a)| normalize_free_text(s) == *a)
            } else {
                false
            }
        }
        QuestionType::ShortAnswer => {
            // ShortAnswer uses manual self-grading (`submit_self_grade`); fallback checks exact match.
            if selected.is_empty() {
                return false;
            }
            let candidate = normalize_free_text(&selected[0]);
            !candidate.is_empty()
                && question
                    .answer
                    .iter()
                    .any(|a| normalize_free_text(a) == candidate)
        }
    }
}

fn build_mock_exam_ids(bank: &QuestionBank, cfg: &MockExamConfig) -> Vec<String> {
    let chapter_filter: HashSet<&str> = cfg.chapters.iter().map(String::as_str).collect();
    let bank_filter: HashSet<&str> = cfg.bank_ids.iter().map(String::as_str).collect();
    let pool: Vec<&Question> = bank
        .questions
        .iter()
        .filter(|q| chapter_filter.is_empty() || chapter_filter.contains(q.chapter.as_str()))
        .filter(|q| {
            bank_filter.is_empty()
                || q.id
                    .split_once("::")
                    .is_none_or(|(bid, _)| bank_filter.contains(bid))
        })
        .collect();

    let mut singles: Vec<String> = pool
        .iter()
        .filter(|q| q.question_type == QuestionType::Single)
        .map(|q| q.id.clone())
        .collect();
    let mut multiples: Vec<String> = pool
        .iter()
        .filter(|q| q.question_type == QuestionType::Multiple)
        .map(|q| q.id.clone())
        .collect();
    let mut judges: Vec<String> = pool
        .iter()
        .filter(|q| q.question_type == QuestionType::Judge)
        .map(|q| q.id.clone())
        .collect();

    let mut rng = rand::rng();
    if cfg.shuffle_questions {
        singles.shuffle(&mut rng);
        multiples.shuffle(&mut rng);
        judges.shuffle(&mut rng);
    }

    singles.truncate(cfg.single_count);
    multiples.truncate(cfg.multiple_count);
    judges.truncate(cfg.judge_count);

    let mut ids = Vec::with_capacity(singles.len() + multiples.len() + judges.len());
    ids.extend(singles);
    ids.extend(multiples);
    ids.extend(judges);
    ids
}
