use checkpoint_core::{
    BankProgressData, BankStats, FsrsCardState, Question, QuestionBank, QuestionType,
    SourceLocationRef, compute_bank_stats,
};
use checkpoint_ui::{
    ActionRow, CheckpointIcon, CheckpointIllustration, CheckpointThemeTokens, CitationChip,
    EmptyStateView, RoundedTier,
};
use chrono::{DateTime, Utc};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    progress::Progress,
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ListAlignment, ListState, ParentElement as _, Render, Role, SharedString, Styled as _,
    Subscription, WeakEntity, Window, div, list, prelude::FluentBuilder as _, px, rems,
};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTab {
    DueToday,
    WrongBook,
    Favorites,
    Stats,
}

impl ReviewTab {
    fn index(self) -> usize {
        match self {
            Self::DueToday => 0,
            Self::WrongBook => 1,
            Self::Favorites => 2,
            Self::Stats => 3,
        }
    }

    fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::DueToday,
            1 => Self::WrongBook,
            2 => Self::Favorites,
            _ => Self::Stats,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ReviewEvent {
    PracticeSpacedReview,
    PracticeWrongBook,
    PracticeFavorites,
    PracticeChapter(String),
    OpenQuestion(String),
    RemoveFromWrongBook(String),
    ToggleFavorite(String),
    ExportWrongQuestions,
    AskAiQuestion(Box<Question>),
    InspectSource(SourceLocationRef),
    RequestImportBank,
}

pub struct ReviewView {
    bank: Option<Arc<QuestionBank>>,
    stats: Option<Arc<BankStats>>,
    progress: BankProgressData,
    tab: ReviewTab,
    chapter_filter: Option<String>,
    type_filter: Option<QuestionType>,
    search_input: Entity<InputState>,
    search_query: String,
    expanded_ids: HashSet<String>,
    filtered_ids: Vec<String>,
    list_state: ListState,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ReviewEvent> for ReviewView {}

impl ReviewView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("按题干、考点或题号筛选…"));
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                this.rebuild_filtered_ids();
                cx.notify();
            }
        });
        Self {
            bank: None,
            stats: None,
            progress: BankProgressData::default(),
            tab: ReviewTab::DueToday,
            chapter_filter: None,
            type_filter: None,
            search_input,
            search_query: String::new(),
            expanded_ids: HashSet::new(),
            filtered_ids: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(240.)),
            _subscriptions: vec![sub],
        }
    }

    pub fn tab(&self) -> ReviewTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: ReviewTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.rebuild_filtered_ids();
            cx.notify();
        }
    }

    pub fn set_data(
        &mut self,
        bank: Option<Arc<QuestionBank>>,
        stats: Option<Arc<BankStats>>,
        progress: BankProgressData,
        cx: &mut Context<Self>,
    ) {
        self.bank = bank;
        self.progress = progress;
        self.stats = stats.or_else(|| {
            self.bank
                .as_deref()
                .map(|b| Arc::new(compute_bank_stats(b, &self.progress)))
        });
        self.chapter_filter = None;
        self.expanded_ids.clear();
        self.rebuild_filtered_ids();
        cx.notify();
    }

    pub fn sync_progress(
        &mut self,
        stats: Option<Arc<BankStats>>,
        progress: BankProgressData,
        cx: &mut Context<Self>,
    ) {
        self.progress = progress;
        self.stats = stats.or_else(|| {
            self.bank
                .as_deref()
                .map(|b| Arc::new(compute_bank_stats(b, &self.progress)))
        });
        self.rebuild_filtered_ids();
        cx.notify();
    }

    fn rebuild_filtered_ids(&mut self) {
        let Some(bank) = self.bank.as_deref() else {
            if !self.filtered_ids.is_empty() {
                self.filtered_ids.clear();
                self.list_state.reset(0);
            }
            return;
        };

        let ordered_bucket_ids: Vec<String> = match self.tab {
            ReviewTab::DueToday => self.progress.due_question_ids(Utc::now()),
            ReviewTab::WrongBook => self.progress.wrong_question_ids(),
            ReviewTab::Favorites => self.progress.favorite_question_ids(),
            ReviewTab::Stats => Vec::new(),
        };

        let q_lower = self.search_query.trim().to_lowercase();
        let next_ids: Vec<String> = ordered_bucket_ids
            .into_iter()
            .filter(|qid| {
                let Some(q) = bank.question_by_id(qid) else {
                    return false;
                };
                if let Some(ch) = &self.chapter_filter
                    && &q.chapter != ch
                {
                    return false;
                }
                if let Some(qt) = self.type_filter
                    && q.question_type != qt
                {
                    return false;
                }
                q.matches_query(&q_lower)
            })
            .collect();

        if next_ids != self.filtered_ids {
            let count = next_ids.len();
            self.filtered_ids = next_ids;
            self.list_state.reset(count);
        }
    }

    fn toggle_row_expanded(&mut self, qid: String, ix: usize, cx: &mut Context<Self>) {
        if !self.expanded_ids.remove(&qid) {
            self.expanded_ids.insert(qid);
        }
        if ix < self.filtered_ids.len() {
            self.list_state.splice(ix..ix + 1, 1);
        }
        cx.notify();
    }

    fn render_no_bank(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyStateView::new(
                    CheckpointIllustration::EmptyBank,
                    "尚未导入题库",
                    "导入 JSON 题库后，这里会自动沉淀 FSRS 间隔复习队列、错题本、收藏与学习统计。",
                )
                .action(
                    Button::new("review-import-bank")
                        .primary()
                        .icon(LucideIcon::Upload)
                        .label("导入 JSON 题库…")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(ReviewEvent::RequestImportBank);
                        })),
                ),
            )
    }

    fn render_tab_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (due_n, wrong_n, fav_n) = if let Some(stats) = self.stats.as_deref() {
            (
                stats.due_today_count,
                stats.wrong_book_count,
                stats.favorite_count,
            )
        } else {
            (
                self.progress.due_question_ids(Utc::now()).len(),
                self.progress.wrong_question_ids().len(),
                self.progress.favorite_question_ids().len(),
            )
        };

        let tab_bar = TabBar::new("review-tab-bar")
            .segmented()
            .selected_index(self.tab.index())
            .on_click(cx.listener(|this, ix, _, cx| {
                this.set_tab(ReviewTab::from_index(*ix), cx);
            }))
            .child(Tab::new().label(format!("今日待复习 ({due_n})")))
            .child(Tab::new().label(format!("错题本 ({wrong_n})")))
            .child(Tab::new().label(format!("收藏题目 ({fav_n})")))
            .child(Tab::new().label("学习统计"));

        div()
            .w_full()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .px_8()
                    .py_3()
                    .child(div().w_full().max_w(rems(50.0)).child(tab_bar)),
            )
    }

    fn render_question_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.bank.is_none() {
            return self.render_no_bank(cx).into_any_element();
        }

        let tab = self.tab;
        let now = Utc::now();
        let total_in_bucket = match tab {
            ReviewTab::DueToday => self
                .stats
                .as_deref()
                .map_or_else(|| self.progress.due_question_ids(now).len(), |s| s.due_today_count),
            ReviewTab::WrongBook => self
                .stats
                .as_deref()
                .map_or_else(|| self.progress.wrong_question_ids().len(), |s| s.wrong_book_count),
            ReviewTab::Favorites => self
                .stats
                .as_deref()
                .map_or_else(|| self.progress.favorite_question_ids().len(), |s| s.favorite_count),
            ReviewTab::Stats => 0,
        };

        let (title, subtitle) = match tab {
            ReviewTab::DueToday => (
                "今日待复习（FSRS）",
                "基于 FSRS-5 遗忘曲线自动排期，逾期越久、记忆衰减越明显的题目排在最前。",
            ),
            ReviewTab::WrongBook => (
                "错题本",
                "答错自动收录；连续答对达到设定次数，或手动标记掌握后移出。",
            ),
            ReviewTab::Favorites => (
                "收藏题目",
                "你在刷题过程中按 S 或点击星标收藏的重点与易混题目。",
            ),
            ReviewTab::Stats => ("学习统计", ""),
        };

        let header = h_flex()
            .w_full()
            .justify_between()
            .flex_wrap()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2p5()
                            .items_center()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(title),
                            )
                            .child(
                                Tag::secondary()
                                    .rounded_full()
                                    .child(format!("{total_in_bucket} 题")),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(subtitle),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when(tab == ReviewTab::WrongBook && total_in_bucket > 0, |this| {
                        this.child(
                            Button::new("export-wrong-json")
                                .outline()
                                .icon(LucideIcon::Download)
                                .label("导出错题 JSON…")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(ReviewEvent::ExportWrongQuestions);
                                })),
                        )
                    })
                    .when(total_in_bucket > 0, |this| {
                        let (btn_id, btn_label, icon) = match tab {
                            ReviewTab::DueToday => (
                                "btn-start-fsrs-review",
                                "开始今日间隔复习",
                                CheckpointIcon::ReviewOrbit,
                            ),
                            ReviewTab::WrongBook => (
                                "retry-wrong-all",
                                "开始错题重练",
                                CheckpointIcon::PracticeBook,
                            ),
                            ReviewTab::Favorites => (
                                "practice-fav-all",
                                "刷收藏题",
                                CheckpointIcon::PracticeBook,
                            ),
                            ReviewTab::Stats => (
                                "retry-wrong-all",
                                "开始复习",
                                CheckpointIcon::PracticeBook,
                            ),
                        };
                        this.child(
                            Button::new(btn_id)
                                .primary()
                                .icon(icon)
                                .label(btn_label)
                                .on_click(cx.listener(move |_, _, _, cx| match tab {
                                    ReviewTab::DueToday => {
                                        cx.emit(ReviewEvent::PracticeSpacedReview);
                                    }
                                    ReviewTab::WrongBook => {
                                        cx.emit(ReviewEvent::PracticeWrongBook);
                                    }
                                    ReviewTab::Favorites => {
                                        cx.emit(ReviewEvent::PracticeFavorites);
                                    }
                                    ReviewTab::Stats => {}
                                })),
                        )
                    }),
            );

        // Filter bar supporting all 5 QuestionTypes
        let mut type_bar = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(
                div().w(rems(18.0)).child(
                    Input::new(&self.search_input)
                        .small()
                        .cleanable(true)
                        .aria_label("筛选题目")
                        .prefix(Icon::new(LucideIcon::Search).small()),
                ),
            )
            .child(
                Button::new("filter-type-all")
                    .small()
                    .outline()
                    .selected(self.type_filter.is_none())
                    .aria_selected(self.type_filter.is_none())
                    .label("全部题型")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.type_filter = None;
                        this.rebuild_filtered_ids();
                        cx.notify();
                    })),
            );

        for qt in QuestionType::all() {
            let active = self.type_filter == Some(qt);
            type_bar = type_bar.child(
                Button::new(SharedString::from(format!("filter-type-{qt:?}")))
                    .small()
                    .outline()
                    .selected(active)
                    .aria_selected(active)
                    .label(qt.short_label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.type_filter = Some(qt);
                        this.rebuild_filtered_ids();
                        cx.notify();
                    })),
            );
        }

        let top_section = v_flex()
            .w_full()
            .items_center()
            .px_8()
            .pt_6()
            .pb_4()
            .child(
                v_flex()
                    .w_full()
                    .max_w(rems(50.0))
                    .gap_4()
                    .child(header)
                    .when(total_in_bucket > 0, |this| this.child(type_bar)),
            );

        if self.filtered_ids.is_empty() {
            let (empty_title, empty_subtitle) = if total_in_bucket == 0 {
                match tab {
                    ReviewTab::DueToday => (
                        "今日待复习已全部清空",
                        "所有已练习题目仍在记忆保持期内。继续刷题或明天再来巩固吧。",
                    ),
                    ReviewTab::WrongBook => (
                        "目前没有错题",
                        "答错的题目会自动收录到这里，连续答对后自动移出。",
                    ),
                    ReviewTab::Favorites => (
                        "还没有收藏任何题目",
                        "刷题时按 S 或点击星标即可将重点与易混题加入收藏。",
                    ),
                    ReviewTab::Stats => ("暂无统计数据", ""),
                }
            } else {
                ("没有匹配的题目", "尝试清除关键词或切换题型筛选条件。")
            };

            return v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(top_section)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(EmptyStateView::new(
                            CheckpointIllustration::EmptyWrong,
                            empty_title,
                            empty_subtitle,
                        )),
                )
                .into_any_element();
        }

        // Native variable-height virtualized list via `gpui_kit::list(ListState, ...)`
        let entity_weak = cx.entity().downgrade();
        let list_view = list(self.list_state.clone(), move |ix, _window, cx: &mut App| {
            let Some(entity) = entity_weak.upgrade() else {
                return div().into_any_element();
            };

            let row_data = {
                let view = entity.read(cx);
                let Some(bank) = view.bank.as_deref() else {
                    return div().into_any_element();
                };
                let Some(qid) = view.filtered_ids.get(ix) else {
                    return div().into_any_element();
                };
                let Some(question) = bank.question_by_id(qid) else {
                    return div().into_any_element();
                };
                let prog = view.progress.questions.get(qid);
                let expanded = view.expanded_ids.contains(qid);
                let wrong_n = prog.map_or(0, |p| p.wrong_count);
                let in_wrong = prog.is_some_and(|p| p.in_wrong_book);
                let is_fav = prog.is_some_and(|p| p.favorite);
                let last_sel = prog
                    .map(|p| p.last_selected.join("、"))
                    .filter(|s| !s.is_empty());
                let fsrs = prog.and_then(|p| p.fsrs.clone());
                (
                    question.clone(),
                    view.tab,
                    expanded,
                    wrong_n,
                    in_wrong,
                    is_fav,
                    last_sel,
                    fsrs,
                )
            };

            render_virtual_review_row(ix, row_data, entity_weak.clone(), now, cx).into_any_element()
        })
        .size_full();

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(top_section)
            .child(div().flex_1().min_h_0().w_full().pb_6().child(list_view))
            .into_any_element()
    }

    fn render_stats(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(bank) = self.bank.as_ref().map(Arc::clone) else {
            return self.render_no_bank(cx).into_any_element();
        };
        let Some(stats) = self.stats.as_ref().map(Arc::clone) else {
            return self.render_no_bank(cx).into_any_element();
        };

        let tokens = CheckpointThemeTokens::global(cx);
        let cov_pct = (stats.coverage_rate() * 100.0).round() as u32;
        let acc_pct = (stats.accuracy_rate() * 100.0).round() as u32;

        // Chapter mastery rows using ActionRow
        let mut chapter_rows = v_flex().w_full();
        for ch in &stats.by_chapter {
            let cov = ch.coverage_rate() * 100.0;
            let acc_str = if ch.total_attempts == 0 {
                "—".to_string()
            } else {
                format!("{:.0}%", ch.accuracy_rate() * 100.0)
            };
            let ch_name = ch.label.clone();

            chapter_rows = chapter_rows.child(
                ActionRow::new(SharedString::from(format!("stat-ch-{ch_name}")))
                    .role(Role::Button)
                    .aria_label(format!(
                        "{}，已刷 {} / {} 题，正确率 {acc_str}，错题 {}，点击进入章节专项",
                        ch.label, ch.attempted, ch.total, ch.wrong_book
                    ))
                    .rounded_tier(RoundedTier::Medium)
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .gap_4()
                    .py_3()
                    .px_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .on_click(cx.listener({
                        let ch_name = ch_name.clone();
                        move |_, _, _, cx| {
                            cx.emit(ReviewEvent::PracticeChapter(ch_name.clone()));
                        }
                    }))
                    .child(
                        div()
                            .w(rems(9.5))
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(ch.label.clone()),
                    )
                    .child(
                        div().flex_1().child(
                            Progress::new(SharedString::from(format!("stat-bar-{}", ch.label)))
                                .value(cov)
                                .xsmall()
                                .accessibility_label(format!("{} 覆盖率 {:.0}%", ch.label, cov)),
                        ),
                    )
                    .child(
                        div()
                            .w(rems(6.0))
                            .text_right()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}/{} 已刷", ch.attempted, ch.total)),
                    )
                    .child(
                        div()
                            .w(rems(5.5))
                            .text_right()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(format!("正确 {acc_str}")),
                    )
                    .child(
                        div()
                            .w(rems(4.0))
                            .text_right()
                            .text_sm()
                            .text_color(if ch.wrong_book > 0 {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(if ch.wrong_book > 0 {
                                format!("错 {}", ch.wrong_book)
                            } else {
                                "—".to_string()
                            }),
                    ),
            );
        }

        // Dynamic all-5-QuestionType breakdown
        let mut type_cols = h_flex()
            .w_full()
            .flex_wrap()
            .gap_6()
            .py_4()
            .border_b_1()
            .border_color(cx.theme().border);
        for t in &stats.by_type {
            let acc = if t.total_attempts == 0 {
                "—".to_string()
            } else {
                format!("{:.0}%", t.accuracy_rate() * 100.0)
            };
            type_cols = type_cols.child(
                v_flex()
                    .min_w(rems(8.5))
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t.label.clone()),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(format!("{} / {} 题", t.attempted, t.total)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("正确率 {acc} · 错题 {}", t.wrong_book)),
                    ),
            );
        }

        // 7-day FSRS review forecast bar chart
        let forecast_max = stats
            .forecast_7_days
            .iter()
            .map(|(_, c)| *c)
            .max()
            .unwrap_or(1)
            .max(1);
        let has_forecast_items = stats.forecast_7_days.iter().any(|(_, c)| *c > 0);
        let mut forecast_bars = h_flex()
            .w_full()
            .items_end()
            .justify_around()
            .gap_3()
            .h(rems(7.5));
        for (idx, (date_str, count)) in stats.forecast_7_days.iter().enumerate() {
            let ratio = *count as f32 / forecast_max as f32;
            let bar_h = if *count == 0 {
                rems(0.25)
            } else {
                rems((ratio * 4.5).max(0.45))
            };
            let day_label = if idx == 0 {
                "今天".to_string()
            } else if idx == 1 {
                "明天".to_string()
            } else {
                date_str.get(5..).unwrap_or(date_str).to_string()
            };
            let bar_color = if *count == 0 {
                cx.theme().border
            } else if idx == 0 {
                cx.theme().primary
            } else {
                tokens.cobalt_text.alpha(0.65)
            };
            forecast_bars = forecast_bars.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(if *count > 0 {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(format!("{count}")),
                    )
                    .child(
                        div()
                            .w(rems(2.0))
                            .h(bar_h)
                            .rounded(cx.theme().radius_tokens().sm)
                            .bg(bar_color),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if idx == 0 {
                                tokens.cobalt_text
                            } else {
                                cx.theme().muted_foreground
                            })
                            .when(idx == 0, |d| d.font_medium())
                            .child(day_label),
                    ),
            );
        }

        // Weak topics list
        let mut weak_rows = v_flex().w_full();
        for topic in &stats.weak_topics {
            weak_rows = weak_rows.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .py_2p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(topic.label.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "正确率 {:.0}%（{}/{}）",
                                        topic.accuracy_rate() * 100.0,
                                        topic.correct_attempts,
                                        topic.total_attempts
                                    )),
                            )
                            .when(topic.wrong_book > 0, |this| {
                                this.child(
                                    Tag::danger()
                                        .outline()
                                        .rounded_full()
                                        .child(format!("错题 {}", topic.wrong_book)),
                                )
                            }),
                    ),
            );
        }

        // Daily activity bars
        let max_daily = stats
            .recent_daily
            .iter()
            .map(|d| d.answered)
            .max()
            .unwrap_or(1)
            .max(1);
        let mut daily_bars = h_flex()
            .w_full()
            .items_end()
            .justify_center()
            .gap_4()
            .h(rems(7.5));
        for d in &stats.recent_daily {
            let ratio = d.answered as f32 / max_daily as f32;
            let bar_h = rems((ratio * 4.5).max(0.45));
            let short_date = d.date.get(5..).unwrap_or(&d.date).to_string();
            daily_bars = daily_bars.child(
                v_flex()
                    .w(rems(2.75))
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(format!("{}", d.answered)),
                    )
                    .child(
                        div()
                            .w(rems(1.75))
                            .h(bar_h)
                            .rounded(cx.theme().radius_tokens().sm)
                            .bg(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(short_date),
                    ),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .px_8()
                    .py_7()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems(50.0))
                            .gap_7()
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(format!("{} · 学习统计", bank.meta.name)),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("点击下方任意章节可直接进入章节专项刷题。"),
                                    ),
                            )
                            // Calm hairline KPI band including FSRS due & mastered counts
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .gap_6()
                                    .py_5()
                                    .border_t_1()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(kpi_cell(
                                        "刷题进度",
                                        format!(
                                            "{} / {}",
                                            stats.attempted_questions, stats.total_questions
                                        ),
                                        format!("覆盖率 {cov_pct}%"),
                                        cx,
                                    ))
                                    .child(kpi_cell(
                                        "综合正确率",
                                        if stats.total_attempts == 0 {
                                            "—".to_string()
                                        } else {
                                            format!("{acc_pct}%")
                                        },
                                        format!("累计作答 {} 次", stats.total_attempts),
                                        cx,
                                    ))
                                    .child(kpi_cell(
                                        "FSRS 间隔复习",
                                        format!("{} 题待复", stats.due_today_count),
                                        format!("长期掌握 {} 题", stats.fsrs_mastered_count),
                                        cx,
                                    ))
                                    .child(kpi_cell(
                                        "错题 / 收藏",
                                        format!("{} / {}", stats.wrong_book_count, stats.favorite_count),
                                        format!("常规已掌握 {} 题", stats.mastered_questions),
                                        cx,
                                    ))
                                    .child(kpi_cell(
                                        "模拟考试",
                                        format!("{} 场", stats.exam_count),
                                        if stats.exam_count == 0 {
                                            "尚未参加模拟考".to_string()
                                        } else {
                                            format!(
                                                "最高 {:.0}% · 均值 {:.0}%",
                                                stats.best_exam_rate * 100.0,
                                                stats.avg_exam_rate * 100.0
                                            )
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("题型掌握情况"),
                                    )
                                    .child(type_cols),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_3()
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .child("未来 7 天 FSRS 复习量预报"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(if has_forecast_items {
                                                        "「今天」包含已逾期与今日到期卡片"
                                                    } else {
                                                        "开始刷题后自动生成遗忘曲线排期"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .p_5()
                                            .rounded(cx.theme().radius_tokens().lg)
                                            .bg(cx.theme().muted.opacity(0.5))
                                            .child(forecast_bars),
                                    ),
                            )
                            .when(!stats.recent_daily.is_empty(), |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap_3()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child("近期每日刷题量"),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .p_5()
                                                .rounded(cx.theme().radius_tokens().lg)
                                                .bg(cx.theme().muted.opacity(0.5))
                                                .child(daily_bars),
                                        ),
                                )
                            })
                            .when(!stats.weak_topics.is_empty(), |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child("薄弱考点 Top 10"),
                                        )
                                        .child(weak_rows),
                                )
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("各章节进度与正确率"),
                                    )
                                    .child(chapter_rows),
                            ),
                    ),
            )
            .into_any_element()
    }
}

type ReviewRowData = (
    Question,
    ReviewTab,
    bool,
    u32,
    bool,
    bool,
    Option<String>,
    Option<FsrsCardState>,
);

fn format_fsrs_overdue_badge(fsrs: &FsrsCardState, now: DateTime<Utc>) -> (String, bool) {
    let overdue_secs = (now - fsrs.due_at).num_seconds();
    if overdue_secs >= 86_400 {
        (format!("已逾期 {} 天", overdue_secs / 86_400), true)
    } else if overdue_secs >= 3_600 {
        (format!("已逾期 {} 小时", overdue_secs / 3_600), true)
    } else {
        ("今日到期".to_string(), false)
    }
}

fn format_fsrs_stability(fsrs: &FsrsCardState) -> String {
    if fsrs.stability < 1.0 {
        "稳定度 <1 天".to_string()
    } else {
        format!("稳定度 {:.1} 天", fsrs.stability)
    }
}

fn render_virtual_review_row(
    ix: usize,
    data: ReviewRowData,
    entity: WeakEntity<ReviewView>,
    now: DateTime<Utc>,
    cx: &App,
) -> impl IntoElement {
    let (q, tab, expanded, wrong_n, in_wrong_book, is_favorite, last_sel, fsrs_opt) = data;
    let qid = q.id.clone();
    let is_wrong_tab = tab == ReviewTab::WrongBook;
    let is_due_tab = tab == ReviewTab::DueToday;
    let is_fav_tab = tab == ReviewTab::Favorites;

    let entity_toggle = entity.clone();
    let entity_open = entity.clone();
    let entity_ai = entity.clone();
    let entity_action = entity.clone();
    let entity_ctx = entity.clone();

    let q_for_ai = q.clone();
    let q_for_ctx = q.clone();
    let qid_for_toggle = qid.clone();
    let qid_for_open = qid.clone();
    let qid_for_action = qid.clone();
    let qid_for_ctx = qid.clone();

    let fsrs_badges = if is_due_tab {
        fsrs_opt.as_ref().map(|fsrs| {
            let (overdue_label, is_overdue) = format_fsrs_overdue_badge(fsrs, now);
            let stab_label = format_fsrs_stability(fsrs);
            (overdue_label, is_overdue, stab_label)
        })
    } else {
        None
    };

    let row_content = v_flex()
        .id(SharedString::from(format!("rev-item-{qid}")))
        .w_full()
        .max_w(rems(50.0))
        .py_3p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .gap_3()
        .context_menu(move |menu, _, _| {
            let qid_open = qid_for_ctx.clone();
            let qid_master = qid_for_ctx.clone();
            let qid_fav = qid_for_ctx.clone();
            let q_ai = q_for_ctx.clone();
            let e_open = entity_ctx.clone();
            let e_ai = entity_ctx.clone();
            let e_master = entity_ctx.clone();
            let e_fav = entity_ctx.clone();

            let mut m = menu
                .item(
                    PopupMenuItem::new("去刷题")
                        .icon(LucideIcon::BookOpen)
                        .on_click(move |_, _, cx| {
                            let id = qid_open.clone();
                            let _ = e_open.update(cx, |_, cx| {
                                cx.emit(ReviewEvent::OpenQuestion(id));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("问 AI")
                        .icon(LucideIcon::Sparkles)
                        .on_click(move |_, _, cx| {
                            let q = q_ai.clone();
                            let _ = e_ai.update(cx, |_, cx| {
                                cx.emit(ReviewEvent::AskAiQuestion(Box::new(q)));
                            });
                        }),
                )
                .separator();

            if in_wrong_book || is_wrong_tab {
                m = m.item(
                    PopupMenuItem::new("标记已掌握")
                        .icon(LucideIcon::Check)
                        .on_click(move |_, _, cx| {
                            let id = qid_master.clone();
                            let _ = e_master.update(cx, |_, cx| {
                                cx.emit(ReviewEvent::RemoveFromWrongBook(id));
                            });
                        }),
                );
            }

            m.item(
                PopupMenuItem::new(if is_favorite {
                    "取消收藏"
                } else {
                    "收藏题目"
                })
                .icon(if is_favorite {
                    LucideIcon::StarOff
                } else {
                    LucideIcon::Star
                })
                .on_click(move |_, _, cx| {
                    let id = qid_fav.clone();
                    let _ = e_fav.update(cx, |_, cx| {
                        cx.emit(ReviewEvent::ToggleFavorite(id));
                    });
                }),
            )
        })
        .child(
            h_flex()
                .w_full()
                .items_start()
                .justify_between()
                .gap_4()
                .child(
                    ActionRow::new(SharedString::from(format!("rev-row-{qid}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!(
                            "{}，{}，点击{}",
                            q.id,
                            q.stem,
                            if expanded { "收起解析" } else { "展开解析" }
                        )))
                        .aria_expanded(expanded)
                        .rounded_tier(RoundedTier::Medium)
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .gap_2p5()
                        .px_1p5()
                        .py_1()
                        .on_click(move |_, _, cx| {
                            let id = qid_for_toggle.clone();
                            let _ = entity_toggle.update(cx, |this, cx| {
                                this.toggle_row_expanded(id, ix, cx);
                            });
                        })
                        .child(
                            div().pt_1().flex_shrink_0().child(
                                Icon::new(if expanded {
                                    LucideIcon::ChevronDown
                                } else {
                                    LucideIcon::ChevronRight
                                })
                                .small()
                                .text_color(cx.theme().muted_foreground),
                            ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1p5()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .flex_wrap()
                                        .items_center()
                                        .child(
                                            Tag::secondary()
                                                .rounded(cx.theme().radius_tokens().sm)
                                                .child(q.question_type.short_label()),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!("{} · {}", q.id, q.chapter)),
                                        )
                                        .when(!q.topic.is_empty(), |this| {
                                            this.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!("› {}", q.topic)),
                                            )
                                        })
                                        .when_some(fsrs_badges, |this, (overdue, is_over, stab)| {
                                            this.child(if is_over {
                                                Tag::warning()
                                                    .outline()
                                                    .rounded_full()
                                                    .child(overdue)
                                            } else {
                                                Tag::secondary().rounded_full().child(overdue)
                                            })
                                            .child(Tag::secondary().rounded_full().child(stab))
                                        })
                                        .when(wrong_n > 0, |this| {
                                            this.child(
                                                Tag::danger()
                                                    .outline()
                                                    .rounded_full()
                                                    .child(format!("错 {wrong_n} 次")),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .font_medium()
                                        .line_height(rems(1.6))
                                        .text_color(cx.theme().foreground)
                                        .child(q.stem.clone()),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .flex_shrink_0()
                        .child(
                            Button::new(SharedString::from(format!("rev-open-{qid}")))
                                .ghost()
                                .small()
                                .label("去刷题")
                                .on_click(move |_, _, cx| {
                                    let id = qid_for_open.clone();
                                    let _ = entity_open.update(cx, |_, cx| {
                                        cx.emit(ReviewEvent::OpenQuestion(id));
                                    });
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("rev-ai-{qid}")))
                                .ghost()
                                .small()
                                .icon(LucideIcon::Sparkles)
                                .accessibility_label(format!("向 AI 提问 {}", q.id))
                                .tooltip("问 AI")
                                .on_click(move |_, _, cx| {
                                    let q = q_for_ai.clone();
                                    let _ = entity_ai.update(cx, |_, cx| {
                                        cx.emit(ReviewEvent::AskAiQuestion(Box::new(q)));
                                    });
                                }),
                        )
                        .when(is_wrong_tab, |this| {
                            let id = qid_for_action.clone();
                            let ent = entity_action.clone();
                            this.child(
                                Button::new(SharedString::from(format!("rev-master-{qid}")))
                                    .ghost()
                                    .small()
                                    .icon(LucideIcon::Check)
                                    .accessibility_label(format!(
                                        "标记 {} 已掌握并移出错题本",
                                        q.id
                                    ))
                                    .tooltip("已掌握，移出错题本")
                                    .on_click(move |_, _, cx| {
                                        let id = id.clone();
                                        let _ = ent.update(cx, |_, cx| {
                                            cx.emit(ReviewEvent::RemoveFromWrongBook(id));
                                        });
                                    }),
                            )
                        })
                        .when(is_fav_tab, |this| {
                            let id = qid_for_action.clone();
                            let ent = entity_action.clone();
                            this.child(
                                Button::new(SharedString::from(format!("rev-unfav-{qid}")))
                                    .ghost()
                                    .small()
                                    .icon(LucideIcon::StarOff)
                                    .accessibility_label(format!("取消收藏 {}", q.id))
                                    .tooltip("取消收藏")
                                    .on_click(move |_, _, cx| {
                                        let id = id.clone();
                                        let _ = ent.update(cx, |_, cx| {
                                            cx.emit(ReviewEvent::ToggleFavorite(id));
                                        });
                                    }),
                            )
                        }),
                ),
        )
        .when(expanded, |this| {
            let mut opts = v_flex().gap_1p5();
            if q.question_type.is_objective() {
                let ans = q.normalized_answer();
                for (k, v) in q.ordered_options() {
                    let is_ans = ans.iter().any(|a| a == k);
                    opts = opts.child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .text_sm()
                            .text_color(if is_ans {
                                cx.theme().success
                            } else {
                                cx.theme().muted_foreground
                            })
                            .when(is_ans, |s| s.font_semibold())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(if is_ans { "✓" } else { "·" }),
                            )
                            .child(format!("{k}. {v}")),
                    );
                }
            }

            let citation_row = if !q.source_refs.is_empty() {
                let mut row = h_flex().gap_1p5().flex_wrap().items_center().child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child("原文出处"),
                );
                for (c_ix, anchor) in q.source_refs.iter().enumerate() {
                    let loc = SourceLocationRef::from(anchor);
                    let ent = entity.clone();
                    row = row.child(
                        CitationChip::new(
                            SharedString::from(format!("rev-cite-{qid}-{c_ix}")),
                            format!("S{}", c_ix + 1),
                            anchor.source_name.clone(),
                            anchor.location.clone(),
                        )
                        .on_click(move |_, _, cx| {
                            let target = loc.clone();
                            let _ = ent.update(cx, |_, cx| {
                                cx.emit(ReviewEvent::InspectSource(target));
                            });
                        }),
                    );
                }
                Some(row)
            } else {
                None
            };

            this.child(
                v_flex()
                    .ml_6()
                    .gap_3()
                    .p_4()
                    .rounded(cx.theme().radius_tokens().lg)
                    .bg(cx.theme().muted.opacity(0.65))
                    .border_1()
                    .border_color(cx.theme().border)
                    .when(q.question_type.is_objective(), |box_el| box_el.child(opts))
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .text_sm()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(cx.theme().success)
                                    .child(format!("参考答案：{}", q.answer_display())),
                            )
                            .when_some(last_sel, |r, s| {
                                r.child(
                                    div()
                                        .text_color(cx.theme().danger)
                                        .child(format!("最近作答：{s}")),
                                )
                            }),
                    )
                    .when(!q.explanation.is_empty(), |box_el| {
                        box_el.child(
                            div()
                                .text_sm()
                                .line_height(rems(1.7))
                                .text_color(cx.theme().foreground)
                                .child(q.explanation.clone()),
                        )
                    })
                    .when_some(citation_row, |box_el, chips| box_el.child(chips)),
            )
        });

    v_flex().w_full().items_center().px_8().child(row_content)
}

fn kpi_cell(
    label: &str,
    value: String,
    sub: String,
    cx: &Context<ReviewView>,
) -> impl IntoElement {
    v_flex()
        .min_w(rems(8.5))
        .flex_1()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_2xl()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(value),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(sub),
        )
}

impl Render for ReviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.bank.is_none() {
            return div()
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .child(self.render_no_bank(cx))
                .into_any_element();
        }

        let header = self.render_tab_header(cx);
        let body = match self.tab {
            ReviewTab::DueToday | ReviewTab::WrongBook | ReviewTab::Favorites => {
                self.render_question_list(cx).into_any_element()
            }
            ReviewTab::Stats => self.render_stats(cx).into_any_element(),
        };

        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use checkpoint_core::CardState;
    use chrono::Duration;

    #[test]
    fn review_tab_index_round_trip() {
        for tab in [
            ReviewTab::DueToday,
            ReviewTab::WrongBook,
            ReviewTab::Favorites,
            ReviewTab::Stats,
        ] {
            assert_eq!(ReviewTab::from_index(tab.index()), tab);
        }
    }

    #[test]
    fn fsrs_overdue_and_stability_labels() {
        let now = Utc::now();
        let overdue_card = FsrsCardState {
            stability: 12.4,
            difficulty: 4.5,
            reps: 3,
            lapses: 0,
            state: CardState::Review,
            due_at: now - Duration::days(2),
            last_review: Some(now - Duration::days(14)),
        };
        let (label, is_overdue) = format_fsrs_overdue_badge(&overdue_card, now);
        assert!(is_overdue);
        assert!(label.contains("已逾期 2 天"));
        assert_eq!(format_fsrs_stability(&overdue_card), "稳定度 12.4 天");

        let subday_card = FsrsCardState {
            stability: 0.4,
            difficulty: 6.0,
            reps: 1,
            lapses: 0,
            state: CardState::Learning,
            due_at: now - Duration::minutes(10),
            last_review: Some(now - Duration::minutes(15)),
        };
        let (label2, is_overdue2) = format_fsrs_overdue_badge(&subday_card, now);
        assert!(!is_overdue2);
        assert_eq!(label2, "今日到期");
        assert_eq!(format_fsrs_stability(&subday_card), "稳定度 <1 天");
    }
}
