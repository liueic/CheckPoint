use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// FSRS-5 default 19 parameters.
const W: [f32; 19] = [
    0.40255, 1.18385, 3.173, 15.69105, 7.1949, 0.5345, 1.4604, 0.0046, 1.54575, 0.1192, 1.01925,
    1.9395, 0.11, 0.29605, 2.2698, 0.2315, 2.9898, 0.51655, 0.6621,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsrsRating {
    Again,
    Hard,
    Good,
    Easy,
}

impl FsrsRating {
    pub fn label(self) -> &'static str {
        match self {
            Self::Again => "重来",
            Self::Hard => "困难",
            Self::Good => "良好",
            Self::Easy => "简单",
        }
    }

    pub fn grade(self) -> f32 {
        match self {
            Self::Again => 1.0,
            Self::Hard => 2.0,
            Self::Good => 3.0,
            Self::Easy => 4.0,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Again => 0,
            Self::Hard => 1,
            Self::Good => 2,
            Self::Easy => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CardState {
    #[default]
    New,
    Learning,
    Review,
    Relearning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsrsCardState {
    pub stability: f32,
    pub difficulty: f32,
    pub reps: u32,
    pub lapses: u32,
    pub state: CardState,
    pub due_at: DateTime<Utc>,
    #[serde(default)]
    pub last_review: Option<DateTime<Utc>>,
}

impl FsrsCardState {
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.due_at <= now
    }

    /// Considers a card mastered once it is in `Review` state with stability >= 21 days.
    pub fn is_mastered(&self) -> bool {
        self.state == CardState::Review && self.stability >= 21.0
    }
}

/// FSRS forgetting curve: R(t, S) = (1 + t / (9 * S))^-1.
pub fn retrievability(elapsed_days: f32, stability: f32) -> f32 {
    let t = elapsed_days.max(0.0);
    let s = stability.max(0.01);
    (1.0 + t / (9.0 * s)).powf(-1.0)
}

fn init_difficulty(rating: FsrsRating) -> f32 {
    let g = rating.grade();
    (W[4] - (W[5] * (g - 1.0)).exp() + 1.0).clamp(1.0, 10.0)
}

fn next_difficulty(prev_d: f32, rating: FsrsRating) -> f32 {
    let g = rating.grade();
    let d0_easy = init_difficulty(FsrsRating::Easy);
    let delta_d = -W[6] * (g - 3.0);
    let d_prime = prev_d + delta_d * (10.0 - prev_d) / 9.0;
    (W[7] * d0_easy + (1.0 - W[7]) * d_prime).clamp(1.0, 10.0)
}

fn short_term_stability(prev_s: f32, rating: FsrsRating) -> f32 {
    let g = rating.grade();
    (prev_s * (W[17] * (g - 3.0 + W[18])).exp()).max(0.01)
}

fn next_recall_stability(d: f32, s: f32, r: f32, rating: FsrsRating) -> f32 {
    let hard_penalty = if rating == FsrsRating::Hard {
        W[15]
    } else {
        1.0
    };
    let easy_bonus = if rating == FsrsRating::Easy {
        W[16]
    } else {
        1.0
    };
    let factor = W[8].exp()
        * (11.0 - d)
        * s.powf(-W[9])
        * ((W[10] * (1.0 - r)).exp() - 1.0)
        * hard_penalty
        * easy_bonus;
    (s * (1.0 + factor)).max(s).max(0.01)
}

fn next_forget_stability(d: f32, s: f32, r: f32) -> f32 {
    let next_s = W[11] * d.powf(-W[12]) * ((s + 1.0).powf(W[13]) - 1.0) * (W[14] * (1.0 - r)).exp();
    next_s.min(s).max(0.01)
}

/// Schedules the next FSRS-5 card state from an optional previous state and a user rating.
pub fn schedule_card(
    prev: Option<&FsrsCardState>,
    rating: FsrsRating,
    now: DateTime<Utc>,
) -> FsrsCardState {
    let is_first = prev.is_none_or(|p| p.reps == 0 && p.state == CardState::New);

    if is_first {
        let stability = W[rating.index()].max(0.01);
        let difficulty = init_difficulty(rating);
        let (state, due_at) = match rating {
            FsrsRating::Again => (CardState::Learning, now + Duration::minutes(1)),
            FsrsRating::Hard => (CardState::Learning, now + Duration::minutes(5)),
            FsrsRating::Good => {
                let days = stability.round().max(1.0) as i64;
                (CardState::Review, now + Duration::days(days))
            }
            FsrsRating::Easy => {
                let days = stability.round().max(1.0) as i64;
                (CardState::Review, now + Duration::days(days))
            }
        };
        return FsrsCardState {
            stability,
            difficulty,
            reps: 1,
            lapses: 0,
            state,
            due_at,
            last_review: Some(now),
        };
    }

    let prev = prev.expect("checked non-empty above");
    let prev_s = prev.stability.max(0.01);
    let prev_d = prev.difficulty.clamp(1.0, 10.0);
    let elapsed_days = prev
        .last_review
        .map(|lr| ((now - lr).num_seconds().max(0) as f32) / 86_400.0)
        .unwrap_or(0.0);

    let r = retrievability(elapsed_days, prev_s);
    let difficulty = next_difficulty(prev_d, rating);
    let same_day = elapsed_days < 1.0;

    let stability = if same_day || matches!(prev.state, CardState::Learning | CardState::Relearning)
    {
        let s = short_term_stability(prev_s, rating);
        if rating == FsrsRating::Again {
            s.min(prev_s).max(0.01)
        } else {
            s
        }
    } else if rating == FsrsRating::Again {
        next_forget_stability(difficulty, prev_s, r)
    } else {
        next_recall_stability(difficulty, prev_s, r, rating)
    };

    let (state, lapses, due_at) = match rating {
        FsrsRating::Again => {
            let next_state = match prev.state {
                CardState::Review | CardState::Relearning => CardState::Relearning,
                CardState::New | CardState::Learning => CardState::Learning,
            };
            let next_lapses = prev.lapses + u32::from(prev.state == CardState::Review);
            (next_state, next_lapses, now + Duration::minutes(1))
        }
        FsrsRating::Hard => match prev.state {
            CardState::New | CardState::Learning => (
                CardState::Learning,
                prev.lapses,
                now + Duration::minutes(10),
            ),
            CardState::Relearning => (
                CardState::Relearning,
                prev.lapses,
                now + Duration::minutes(10),
            ),
            CardState::Review => {
                let days = stability.round().max(1.0) as i64;
                (CardState::Review, prev.lapses, now + Duration::days(days))
            }
        },
        FsrsRating::Good | FsrsRating::Easy => {
            let days = stability.round().max(1.0) as i64;
            (CardState::Review, prev.lapses, now + Duration::days(days))
        }
    };

    FsrsCardState {
        stability,
        difficulty,
        reps: prev.reps + 1,
        lapses,
        state,
        due_at,
        last_review: Some(now),
    }
}

/// Formats a human-readable Chinese interval preview for a candidate rating.
pub fn preview_interval_label(
    prev: Option<&FsrsCardState>,
    rating: FsrsRating,
    now: DateTime<Utc>,
) -> String {
    let next = schedule_card(prev, rating, now);
    let secs = (next.due_at - now).num_seconds().max(60);
    if secs < 3600 {
        format!("{} 分钟", secs / 60)
    } else if secs < 86_400 {
        format!("{} 小时", secs / 3600)
    } else {
        let days = (secs + 43_200) / 86_400;
        if days >= 365 {
            format!("{:.1} 年", days as f32 / 365.0)
        } else if days >= 30 {
            format!("{:.1} 月", days as f32 / 30.0)
        } else {
            format!("{days} 天")
        }
    }
}
