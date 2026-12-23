use crate::{PracticeSurface, PracticeView};
use checkpoint_core::PracticeMode;
use checkpoint_ui::{ActionRow, RoundedTier};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    progress::Progress,
    scroll::ScrollableElement as _,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    Context, IntoElement, ParentElement as _, Role, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use std::collections::HashMap;
use std::sync::Arc;

impl PracticeView {
    pub(crate) fn render_exam_setup(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(bank) = self
            .workspace_exam_pool
            .as_ref()
            .or(self.bank.as_ref())
            .map(Arc::clone)
        else {
            return self.render_empty_bank(cx).into_any_element();
        };

        let (avail_s, avail_m, avail_j) = self.available_exam_counts(&bank);
        let all_banks_selected = self.selected_exam_banks.is_empty();
        let chapters: Vec<(String, usize)> = {
            let mut order: Vec<String> = Vec::new();
            let mut counts: HashMap<String, usize> = HashMap::new();
            for q in &bank.questions {
                if !self.selected_exam_banks.is_empty()
                    && let Some((bid, _)) = q.id.split_once("::")
                    && !self.selected_exam_banks.contains(bid)
                {
                    continue;
                }
                if !counts.contains_key(&q.chapter) {
                    order.push(q.chapter.clone());
                }
                *counts.entry(q.chapter.clone()).or_insert(0) += 1;
            }
            order
                .into_iter()
                .map(|c| {
                    let n = counts.get(&c).copied().unwrap_or(0);
                    (c, n)
                })
                .collect()
        };
        let total_pool_count: usize = chapters.iter().map(|(_, n)| *n).sum();
        let all_chapters_selected = self.selected_exam_chapters.is_empty();

        let single_n = self.exam_draft.single_count.min(avail_s);
        let multi_n = self.exam_draft.multiple_count.min(avail_m);
        let judge_n = self.exam_draft.judge_count.min(avail_j);
        let total_n = single_n + multi_n + judge_n;
        let max_score = single_n as f32 * self.exam_draft.single_score
            + multi_n as f32 * self.exam_draft.multiple_score
            + judge_n as f32 * self.exam_draft.judge_score;

        let duration_presets: &[(u32, &str)] =
            &[(30, "30 分钟"), (60, "60 分钟"), (90, "90 分钟"), (0, "不限时")];

        let mut bank_chips = h_flex().gap_2().flex_wrap().child(
            Button::new("exam-bank-all")
                .small()
                .outline()
                .selected(all_banks_selected)
                .aria_selected(all_banks_selected)
                .label(format!("全部题库（{}）", bank.questions.len()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_exam_banks.clear();
                    this.selected_exam_chapters.clear();
                    this.sync_exam_draft_limits();
                    cx.notify();
                })),
        );
        for bmeta in &self.workspace_banks {
            let bid = bmeta.id.clone();
            let active = self.selected_exam_banks.contains(&bid);
            bank_chips = bank_chips.child(
                Button::new(SharedString::from(format!("exam-bank-{bid}")))
                    .small()
                    .outline()
                    .selected(active)
                    .aria_selected(active)
                    .label(format!("{} ({})", bmeta.name, bmeta.question_count))
                    .on_click(cx.listener({
                        let bid = bid.clone();
                        move |this, _, _, cx| {
                            if !this.selected_exam_banks.remove(&bid) {
                                this.selected_exam_banks.insert(bid.clone());
                            }
                            this.selected_exam_chapters.clear();
                            this.sync_exam_draft_limits();
                            cx.notify();
                        }
                    })),
            );
        }

        let mut chapter_chips = h_flex().gap_2().flex_wrap().child(
            Button::new("exam-ch-all")
                .small()
                .outline()
                .selected(all_chapters_selected)
                .aria_selected(all_chapters_selected)
                .label(format!("全部章节（{total_pool_count}）"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_exam_chapters.clear();
                    this.sync_exam_draft_limits();
                    cx.notify();
                })),
        );

        for (name, count) in &chapters {
            let active = self.selected_exam_chapters.contains(name);
            let id = SharedString::from(format!("exam-ch-{}", name));
            let name_owned = name.clone();
            chapter_chips = chapter_chips.child(
                Button::new(id)
                    .small()
                    .outline()
                    .selected(active)
                    .aria_selected(active)
                    .label(format!("{name} ({count})"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.selected_exam_chapters.remove(&name_owned) {
                            this.selected_exam_chapters.insert(name_owned.clone());
                        }
                        this.sync_exam_draft_limits();
                        cx.notify();
                    })),
            );
        }

        let stepper_row = |id_prefix: &'static str,
                           label: &'static str,
                           current: usize,
                           max_avail: usize,
                           score: f32,
                           on_delta: fn(&mut PracticeView, isize, usize)| {
            h_flex()
                .w_full()
                .justify_between()
                .gap_4()
                .py_3p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .text_base()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(label),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("题库可用 {max_avail} 题 · 每题 {score:.0} 分")),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .flex_shrink_0()
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-sub5")))
                                .outline()
                                .small()
                                .label("-5")
                                .accessibility_label(format!("{label}减少 5 题"))
                                .disabled(current == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_delta(this, -5, max_avail);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-sub1")))
                                .outline()
                                .small()
                                .label("-1")
                                .accessibility_label(format!("{label}减少 1 题"))
                                .disabled(current == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_delta(this, -1, max_avail);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w(rems(4.25))
                                .text_center()
                                .text_base()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(format!("{current} 题")),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-add1")))
                                .outline()
                                .small()
                                .label("+1")
                                .accessibility_label(format!("{label}增加 1 题"))
                                .disabled(current >= max_avail)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_delta(this, 1, max_avail);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id_prefix}-add5")))
                                .outline()
                                .small()
                                .label("+5")
                                .accessibility_label(format!("{label}增加 5 题"))
                                .disabled(current >= max_avail)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_delta(this, 5, max_avail);
                                    cx.notify();
                                })),
                        ),
                )
        };

        let mut duration_row = h_flex().gap_2().flex_wrap();
        for &(mins, text) in duration_presets {
            let selected = self.exam_draft.duration_minutes == mins;
            duration_row = duration_row.child(
                Button::new(SharedString::from(format!("exam-dur-{mins}")))
                    .small()
                    .outline()
                    .selected(selected)
                    .aria_selected(selected)
                    .label(text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.exam_draft.duration_minutes = mins;
                        cx.notify();
                    })),
            );
        }

        // Recent exam history list (subject-level when available)
        let history = if !self.workspace_exam_history.is_empty() {
            &self.workspace_exam_history
        } else {
            &self.progress.exam_history
        };
        let history_len = history.len();
        let ws_title = self
            .workspace_name
            .clone()
            .unwrap_or_else(|| "当前学科".to_string());
        let has_multiple_banks = self.workspace_banks.len() > 1;
        let mut history_list = v_flex().w_full();
        for item in history.iter().take(8) {
            let rate = (item.score_rate() * 100.0).round() as u32;
            let mins = item.duration_seconds / 60;
            let secs = item.duration_seconds % 60;
            let verdict = if rate >= 80 {
                ("优秀", true, false)
            } else if rate >= 60 {
                ("及格", false, true)
            } else {
                ("需加强", false, false)
            };
            history_list = history_list.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_4()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .gap_0p5()
                            .min_w_0()
                            .child(
                                div()
                                    .text_base()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(item.title.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} · 共 {} 题 · 用时 {:02}:{:02}",
                                        item.finished_at.format("%Y-%m-%d %H:%M"),
                                        item.total_questions,
                                        mins,
                                        secs
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!(
                                        "{:.1} / {:.1} 分",
                                        item.earned_score, item.max_score
                                    )),
                            )
                            .child(if verdict.1 {
                                Tag::success()
                                    .rounded_full()
                                    .child(format!("{rate}% · {}", verdict.0))
                            } else if verdict.2 {
                                Tag::warning()
                                    .rounded_full()
                                    .child(format!("{rate}% · {}", verdict.0))
                            } else {
                                Tag::danger()
                                    .rounded_full()
                                    .child(format!("{rate}% · {}", verdict.0))
                            }),
                    ),
            );
        }

        let duration_label = if self.exam_draft.duration_minutes == 0 {
            "不限时".to_string()
        } else {
            format!("{} 分钟", self.exam_draft.duration_minutes)
        };

        div()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .px_8()
                    .py_8()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems(46.0))
                            .gap_7()
                            .child(
                                v_flex()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(format!("{ws_title} · 模拟考试")),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("支持跨本学科多份题库与章节混合组卷。考试中隐藏答案与解析，交卷后自动批改并计入错题本。"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_4()
                                    .p_4()
                                    .rounded(cx.theme().radius_tokens().lg)
                                    .bg(cx.theme().muted.opacity(0.65))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        h_flex()
                                            .gap_6()
                                            .flex_wrap()
                                            .child(exam_summary_metric(
                                                "总题数",
                                                format!("{total_n} 题"),
                                                cx,
                                            ))
                                            .child(exam_summary_metric(
                                                "满分",
                                                format!("{max_score:.0} 分"),
                                                cx,
                                            ))
                                            .child(exam_summary_metric(
                                                "限时",
                                                duration_label,
                                                cx,
                                            )),
                                    )
                                    .child(
                                        Button::new("exam-start-btn")
                                            .primary()
                                            .icon(LucideIcon::Play)
                                            .label("开始考试")
                                            .disabled(total_n == 0)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let mut cfg = this.exam_draft.clone();
                                                cfg.single_count = single_n;
                                                cfg.multiple_count = multi_n;
                                                cfg.judge_count = judge_n;
                                                cfg.bank_ids = this
                                                    .selected_exam_banks
                                                    .iter()
                                                    .cloned()
                                                    .collect();
                                                cfg.chapters = this
                                                    .selected_exam_chapters
                                                    .iter()
                                                    .cloned()
                                                    .collect();
                                                cfg.title = if !cfg.chapters.is_empty() {
                                                    format!(
                                                        "{ws_title} · 章节模拟考（{}章）",
                                                        cfg.chapters.len()
                                                    )
                                                } else if !cfg.bank_ids.is_empty() {
                                                    format!(
                                                        "{ws_title} · 专项模拟考（{}库）",
                                                        cfg.bank_ids.len()
                                                    )
                                                } else {
                                                    format!("{ws_title} · 全真模拟考试")
                                                };
                                                this.start_mode(
                                                    PracticeMode::MockExam(cfg),
                                                    None,
                                                    cx,
                                                );
                                            })),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("题型配比"),
                                    )
                                    .child(stepper_row(
                                        "single",
                                        "单选题",
                                        single_n,
                                        avail_s,
                                        self.exam_draft.single_score,
                                        |view, delta, max| {
                                            view.exam_draft.single_count =
                                                (view.exam_draft.single_count as isize + delta)
                                                    .clamp(0, max as isize)
                                                    as usize;
                                        },
                                    ))
                                    .child(stepper_row(
                                        "multi",
                                        "多选题",
                                        multi_n,
                                        avail_m,
                                        self.exam_draft.multiple_score,
                                        |view, delta, max| {
                                            view.exam_draft.multiple_count =
                                                (view.exam_draft.multiple_count as isize + delta)
                                                    .clamp(0, max as isize)
                                                    as usize;
                                        },
                                    ))
                                    .child(stepper_row(
                                        "judge",
                                        "判断题",
                                        judge_n,
                                        avail_j,
                                        self.exam_draft.judge_score,
                                        |view, delta, max| {
                                            view.exam_draft.judge_count =
                                                (view.exam_draft.judge_count as isize + delta)
                                                    .clamp(0, max as isize)
                                                    as usize;
                                        },
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("考试时长"),
                                    )
                                    .child(duration_row),
                            )
                            .when(has_multiple_banks, |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child("考察题库范围"),
                                        )
                                        .child(bank_chips),
                                )
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("考察章节范围"),
                                    )
                                    .child(chapter_chips),
                            )
                            .when(history_len > 0, |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .pt_2()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(format!("历史模拟考记录（{history_len}）")),
                                        )
                                        .child(history_list),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn render_exam_report(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(bank) = self
            .workspace_exam_pool
            .as_ref()
            .or(self.bank.as_ref())
            .map(Arc::clone)
        else {
            return self.render_empty_bank(cx).into_any_element();
        };
        let Some(result) = self.session.as_ref().and_then(|s| s.exam_result.clone()) else {
            return self.render_exam_setup(window, cx).into_any_element();
        };

        let score_pct = (result.score_rate() * 100.0).round() as u32;
        let mins = result.duration_seconds / 60;
        let secs = result.duration_seconds % 60;
        let wrong_count = result.total_questions.saturating_sub(result.correct_count);

        // Chapter breakdown
        let mut ch_order: Vec<String> = Vec::new();
        let mut ch_stats: HashMap<String, (usize, usize)> = HashMap::new();
        for rec in &result.records {
            if let Some(q) = bank.question_by_id(&rec.question_id) {
                if !ch_stats.contains_key(&q.chapter) {
                    ch_order.push(q.chapter.clone());
                }
                let entry = ch_stats.entry(q.chapter.clone()).or_insert((0, 0));
                entry.0 += 1;
                if rec.is_correct {
                    entry.1 += 1;
                }
            }
        }

        let mut chapter_rows = v_flex().w_full();
        for ch in ch_order {
            let (tot, ok) = ch_stats.get(&ch).copied().unwrap_or((0, 0));
            let pct = if tot == 0 {
                0.0
            } else {
                (ok as f32 / tot as f32) * 100.0
            };
            chapter_rows = chapter_rows.child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .py_2p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .w(rems(9.5))
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(ch.clone()),
                    )
                    .child(
                        div().flex_1().child(
                            Progress::new(SharedString::from(format!("rep-ch-{ch}")))
                                .value(pct)
                                .xsmall()
                                .accessibility_label(format!("{ch} 正确率 {:.0}%", pct)),
                        ),
                    )
                    .child(
                        div()
                            .w(rems(6.5))
                            .text_right()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{ok}/{tot} ({:.0}%)", pct)),
                    ),
            );
        }

        // Wrong questions quick list using ActionRow
        let mut wrong_rows = v_flex().w_full();
        for (ix, rec) in result.records.iter().enumerate() {
            if rec.is_correct {
                continue;
            }
            let Some(q) = bank.question_by_id(&rec.question_id) else {
                continue;
            };
            let selected_str = if rec.selected.is_empty() {
                "未作答".to_string()
            } else {
                rec.selected.join("、")
            };

            wrong_rows = wrong_rows.child(
                ActionRow::new(SharedString::from(format!("rep-wrong-{}", q.id)))
                    .role(Role::Button)
                    .aria_label(format!("第 {} 题：{}，查看解析", ix + 1, q.stem))
                    .rounded_tier(RoundedTier::Medium)
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .justify_between()
                    .gap_3()
                    .py_3p5()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_to_index(ix, cx);
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .text_color(cx.theme().foreground)
                                    .child(format!("{}. {}", ix + 1, q.stem)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} · 你的选择：{} · 正确答案：{}",
                                        q.chapter,
                                        selected_str,
                                        q.answer_display()
                                    )),
                            ),
                    )
                    .child(
                        Icon::new(LucideIcon::ChevronRight)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    ),
            );
        }

        div()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .px_8()
                    .py_8()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems(46.0))
                            .gap_7()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(
                                        v_flex()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_2xl()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .child(format!("{} · 成绩报告", result.title)),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!(
                                                        "交卷时间：{} · 用时 {:02}:{:02}",
                                                        result.finished_at.format("%Y-%m-%d %H:%M"),
                                                        mins,
                                                        secs
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(
                                                Button::new("rep-review-all")
                                                    .outline()
                                                    .label("逐题复盘")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.surface = PracticeSurface::Quiz;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("rep-new-exam")
                                                    .primary()
                                                    .label("再考一次")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_exam_setup(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_6()
                                    .py_5()
                                    .border_t_1()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(stat_metric(
                                        "总得分",
                                        format!(
                                            "{:.1} / {:.1}",
                                            result.earned_score, result.max_score
                                        ),
                                        cx,
                                    ))
                                    .child(stat_metric("得分率", format!("{score_pct}%"), cx))
                                    .child(stat_metric(
                                        "答对题数",
                                        format!(
                                            "{} / {}",
                                            result.correct_count, result.total_questions
                                        ),
                                        cx,
                                    ))
                                    .child(stat_metric(
                                        "错题 / 未答",
                                        format!("{wrong_count} 题"),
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
                                            .child("各章节表现"),
                                    )
                                    .child(chapter_rows),
                            )
                            .when(wrong_count > 0, |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(format!(
                                                    "本卷错题（{wrong_count} 题，点击直达解析）"
                                                )),
                                        )
                                        .child(wrong_rows),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

fn exam_summary_metric(
    label: &'static str,
    value: String,
    cx: &Context<PracticeView>,
) -> impl IntoElement {
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .text_lg()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(value),
        )
}

fn stat_metric(label: &str, value: String, cx: &Context<PracticeView>) -> impl IntoElement {
    v_flex()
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
}
