use crate::records::{BankProgressData, DailyStudyStat};
use crate::schema::{QuestionBank, QuestionType};
use chrono::{Duration, Utc};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct GroupStat {
    pub label: String,
    pub total: usize,
    pub attempted: usize,
    pub correct_attempts: u32,
    pub total_attempts: u32,
    pub wrong_book: usize,
}

impl GroupStat {
    pub fn coverage_rate(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.attempted as f32 / self.total as f32
        }
    }

    pub fn accuracy_rate(&self) -> f32 {
        if self.total_attempts == 0 {
            0.0
        } else {
            self.correct_attempts as f32 / self.total_attempts as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BankStats {
    pub total_questions: usize,
    pub attempted_questions: usize,
    pub mastered_questions: usize,
    pub wrong_book_count: usize,
    pub favorite_count: usize,
    pub due_today_count: usize,
    pub fsrs_mastered_count: usize,
    pub forecast_7_days: Vec<(String, usize)>,
    pub total_attempts: u32,
    pub total_correct: u32,
    pub by_chapter: Vec<GroupStat>,
    pub by_type: Vec<GroupStat>,
    pub by_difficulty: Vec<GroupStat>,
    pub weak_topics: Vec<GroupStat>,
    pub recent_daily: Vec<DailyStudyStat>,
    pub exam_count: usize,
    pub best_exam_rate: f32,
    pub avg_exam_rate: f32,
}

impl BankStats {
    pub fn coverage_rate(&self) -> f32 {
        if self.total_questions == 0 {
            0.0
        } else {
            self.attempted_questions as f32 / self.total_questions as f32
        }
    }

    pub fn accuracy_rate(&self) -> f32 {
        if self.total_attempts == 0 {
            0.0
        } else {
            self.total_correct as f32 / self.total_attempts as f32
        }
    }
}

pub fn compute_bank_stats(bank: &QuestionBank, progress: &BankProgressData) -> BankStats {
    let now = Utc::now();
    let today = now.date_naive();
    let total_questions = bank.questions.len();
    let mut attempted_questions = 0usize;
    let mut mastered_questions = 0usize;
    let mut wrong_book_count = 0usize;
    let mut favorite_count = 0usize;
    let mut due_today_count = 0usize;
    let mut fsrs_mastered_count = 0usize;
    let mut forecast_buckets = [0usize; 7];
    let mut total_attempts = 0u32;
    let mut total_correct = 0u32;

    let mut chapter_order: Vec<String> = Vec::new();
    let mut chapter_map: HashMap<String, GroupStat> = HashMap::new();
    let mut diff_order: Vec<String> = Vec::new();
    let mut diff_map: HashMap<String, GroupStat> = HashMap::new();
    let mut topic_map: HashMap<String, GroupStat> = HashMap::new();
    let mut type_map: HashMap<QuestionType, GroupStat> = HashMap::new();

    for q in &bank.questions {
        let p = progress.questions.get(&q.id);
        let is_attempted = p.is_some_and(|x| x.attempts > 0);
        let is_wrong_book = p.is_some_and(|x| x.in_wrong_book);
        let is_favorite = p.is_some_and(|x| x.favorite);
        let q_attempts = p.map_or(0, |x| x.attempts);
        let q_correct = p.map_or(0, |x| x.correct_count);

        if is_attempted {
            attempted_questions += 1;
            if p.is_some_and(|x| x.last_correct == Some(true) && !x.in_wrong_book) {
                mastered_questions += 1;
            }
        }
        if is_wrong_book {
            wrong_book_count += 1;
        }
        if is_favorite {
            favorite_count += 1;
        }
        if let Some(fsrs) = p.and_then(|x| x.fsrs.as_ref()) {
            if fsrs.is_due(now) {
                due_today_count += 1;
            }
            if fsrs.is_mastered() {
                fsrs_mastered_count += 1;
            }
            let offset = (fsrs.due_at.date_naive() - today).num_days();
            if offset <= 0 {
                forecast_buckets[0] += 1;
            } else if offset < 7 {
                forecast_buckets[offset as usize] += 1;
            }
        }
        total_attempts += q_attempts;
        total_correct += q_correct;

        // Chapter
        if !chapter_map.contains_key(&q.chapter) {
            chapter_order.push(q.chapter.clone());
        }
        let ch_stat = chapter_map
            .entry(q.chapter.clone())
            .or_insert_with(|| GroupStat {
                label: q.chapter.clone(),
                total: 0,
                attempted: 0,
                correct_attempts: 0,
                total_attempts: 0,
                wrong_book: 0,
            });
        ch_stat.total += 1;
        if is_attempted {
            ch_stat.attempted += 1;
        }
        if is_wrong_book {
            ch_stat.wrong_book += 1;
        }
        ch_stat.total_attempts += q_attempts;
        ch_stat.correct_attempts += q_correct;

        // Type (dynamic across all 5 QuestionTypes)
        let t_stat = type_map
            .entry(q.question_type)
            .or_insert_with(|| GroupStat {
                label: q.question_type.label().to_string(),
                total: 0,
                attempted: 0,
                correct_attempts: 0,
                total_attempts: 0,
                wrong_book: 0,
            });
        t_stat.total += 1;
        if is_attempted {
            t_stat.attempted += 1;
        }
        if is_wrong_book {
            t_stat.wrong_book += 1;
        }
        t_stat.total_attempts += q_attempts;
        t_stat.correct_attempts += q_correct;

        // Difficulty
        if !diff_map.contains_key(&q.difficulty) {
            diff_order.push(q.difficulty.clone());
        }
        let d_stat = diff_map
            .entry(q.difficulty.clone())
            .or_insert_with(|| GroupStat {
                label: q.difficulty.clone(),
                total: 0,
                attempted: 0,
                correct_attempts: 0,
                total_attempts: 0,
                wrong_book: 0,
            });
        d_stat.total += 1;
        if is_attempted {
            d_stat.attempted += 1;
        }
        if is_wrong_book {
            d_stat.wrong_book += 1;
        }
        d_stat.total_attempts += q_attempts;
        d_stat.correct_attempts += q_correct;

        // Topic (for weak topics list)
        if !q.topic.trim().is_empty() && is_attempted {
            let t_stat = topic_map
                .entry(q.topic.clone())
                .or_insert_with(|| GroupStat {
                    label: q.topic.clone(),
                    total: 0,
                    attempted: 0,
                    correct_attempts: 0,
                    total_attempts: 0,
                    wrong_book: 0,
                });
            t_stat.total += 1;
            t_stat.attempted += 1;
            if is_wrong_book {
                t_stat.wrong_book += 1;
            }
            t_stat.total_attempts += q_attempts;
            t_stat.correct_attempts += q_correct;
        }
    }

    let by_chapter = chapter_order
        .into_iter()
        .filter_map(|k| chapter_map.remove(&k))
        .collect();
    let by_type = QuestionType::all()
        .into_iter()
        .filter_map(|qt| type_map.remove(&qt))
        .filter(|s| s.total > 0)
        .collect();
    let by_difficulty = diff_order
        .into_iter()
        .filter_map(|k| diff_map.remove(&k))
        .collect();

    let mut weak_topics: Vec<GroupStat> = topic_map
        .into_values()
        .filter(|t| t.wrong_book > 0 || t.accuracy_rate() < 0.85)
        .collect();
    weak_topics.sort_by(|a, b| {
        b.wrong_book
            .cmp(&a.wrong_book)
            .then_with(|| {
                a.accuracy_rate()
                    .partial_cmp(&b.accuracy_rate())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.label.cmp(&b.label))
    });
    weak_topics.truncate(10);

    let recent_daily: Vec<DailyStudyStat> = progress
        .daily_stats
        .values()
        .rev()
        .take(14)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let forecast_7_days = (0..7)
        .map(|d| {
            let label = (now + Duration::days(d as i64))
                .format("%Y-%m-%d")
                .to_string();
            (label, forecast_buckets[d])
        })
        .collect();

    let exam_count = progress.exam_history.len();
    let best_exam_rate = progress
        .exam_history
        .iter()
        .map(|e| e.score_rate())
        .fold(0.0f32, f32::max);
    let avg_exam_rate = if exam_count == 0 {
        0.0
    } else {
        progress
            .exam_history
            .iter()
            .map(|e| e.score_rate())
            .sum::<f32>()
            / exam_count as f32
    };

    BankStats {
        total_questions,
        attempted_questions,
        mastered_questions,
        wrong_book_count,
        favorite_count,
        due_today_count,
        fsrs_mastered_count,
        forecast_7_days,
        total_attempts,
        total_correct,
        by_chapter,
        by_type,
        by_difficulty,
        weak_topics,
        recent_daily,
        exam_count,
        best_exam_rate,
        avg_exam_rate,
    }
}
