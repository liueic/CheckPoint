use crate::PracticeView;
use checkpoint_ui::{CheckpointIllustration, EmptyStateView};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _, StyledExt as _, ThemeStyled as _, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::{
    App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
    size,
};
use std::rc::Rc;

const SHEET_COLS: usize = 5;

/// Renders the virtualized live answer sheet grid for the right auxiliary drawer.
///
/// Uses `v_virtual_list` with 5 cells per row and dynamic `window.rem_size()` row heights
/// so 1,000+ question banks render smoothly at 60fps without cloning the session or bank.
pub fn render_answer_sheet_panel(
    practice: &Entity<PracticeView>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let (total, answered, scroll_handle) = {
        let view = practice.read(cx);
        let Some(session) = view.session() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyStateView::new(
                        CheckpointIllustration::EmptyBank,
                        "当前没有进行中的刷题会话",
                        "选择题库或开启练习后，答题卡会在此同步显示。",
                    )
                    .compact(true),
                )
                .into_any_element();
        };
        (
            session.len(),
            session.answered_count(),
            view.sheet_scroll_handle().clone(),
        )
    };

    let unanswered = total.saturating_sub(answered);
    let row_count = total.div_ceil(SHEET_COLS);

    let body = if row_count == 0 {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyStateView::new(
                    CheckpointIllustration::EmptyWrong,
                    "当前会话暂无题目",
                    "切换刷题模式或筛选其他章节开始练习。",
                )
                .compact(true),
            )
            .into_any_element()
    } else {
        let rem_px = window.rem_size();
        let row_height = rem_px * 3.0;
        let row_width = rem_px * 15.0;
        let item_sizes = Rc::new(vec![size(row_width, row_height); row_count]);

        let vlist = v_virtual_list(
            practice.clone(),
            "answer-sheet-vlist",
            item_sizes,
            move |view, range, window, cx| {
                let Some(session) = view.session() else {
                    return Vec::new();
                };
                let is_exam = session.mode.is_mock_exam();
                let exam_finished = session.exam_finished;
                let current_ix = session.current_ix;
                let total_len = session.len();

                let mut rows = Vec::with_capacity(range.len());
                for row_ix in range {
                    let start = row_ix * SHEET_COLS;
                    let end = (start + SHEET_COLS).min(total_len);
                    let mut row = h_flex()
                        .id(("sheet-row", row_ix))
                        .w_full()
                        .gap_2()
                        .pb_2();

                    for ix in start..end {
                        let qid = session.question_ids[ix].clone();
                        let is_current = ix == current_ix;
                        let is_flagged = session.is_flagged(&qid);
                        let has_selection = session
                            .selections
                            .get(&qid)
                            .is_some_and(|s| !s.is_empty());
                        let submitted_res = session.submitted_result(&qid);

                        let (bg, fg, border, status_label, corner_glyph) =
                            if let Some(ok) = submitted_res {
                                if ok {
                                    (
                                        cx.theme().success.opacity(0.14),
                                        cx.theme().success,
                                        if is_current {
                                            cx.theme().primary
                                        } else {
                                            cx.theme().success.opacity(0.55)
                                        },
                                        "答对",
                                        Some("✓"),
                                    )
                                } else {
                                    (
                                        cx.theme().danger.opacity(0.14),
                                        cx.theme().danger,
                                        if is_current {
                                            cx.theme().primary
                                        } else {
                                            cx.theme().danger.opacity(0.55)
                                        },
                                        "答错",
                                        Some("×"),
                                    )
                                }
                            } else if is_exam && !exam_finished && has_selection {
                                (
                                    cx.theme().primary.opacity(0.12),
                                    cx.theme().primary,
                                    if is_current {
                                        cx.theme().primary
                                    } else {
                                        cx.theme().primary.opacity(0.5)
                                    },
                                    "已选",
                                    Some("•"),
                                )
                            } else if is_current {
                                (
                                    cx.theme().accent,
                                    cx.theme().foreground,
                                    cx.theme().primary,
                                    "未答",
                                    None,
                                )
                            } else {
                                (
                                    cx.theme().background,
                                    cx.theme().foreground,
                                    cx.theme().border,
                                    "未答",
                                    None,
                                )
                            };

                        let mut aria = format!("第 {} 题，{status_label}", ix + 1);
                        if is_current {
                            aria.push_str("，当前题");
                        }
                        if is_flagged {
                            aria.push_str("，已标记待复查");
                        }

                        let fh_entity = window.use_keyed_state(
                            SharedString::from(format!("fh-sheet-{qid}")),
                            cx,
                            |_, cx| cx.focus_handle().tab_stop(true),
                        );
                        let fh = fh_entity.read(cx).clone();
                        let focus_visible =
                            fh.is_focused(window) && window.last_input_was_keyboard();

                        let cell = div()
                            .id(SharedString::from(format!("sheet-cell-{qid}")))
                            .role(gpui_kit::Role::Button)
                            .aria_label(aria)
                            .aria_selected(is_current)
                            .test_support()
                            .track_focus(&fh)
                            .size(rems(2.5))
                            .rounded(cx.theme().radius_tokens().md)
                            .when(is_current, |d| d.border_2())
                            .when(!is_current, |d| d.border_1())
                            .border_color(border)
                            .bg(bg)
                            .text_sm()
                            .font_medium()
                            .text_color(fg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .relative()
                            .when(focus_visible, |el| el.focus_ring_style(window, cx))
                            .hover(|s| s.bg(cx.theme().list_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.jump_to_index(ix, cx);
                            }))
                            .child(format!("{}", ix + 1))
                            .when_some(corner_glyph, |this, glyph| {
                                this.child(
                                    div()
                                        .absolute()
                                        .bottom(rems(0.1))
                                        .right(rems(0.18))
                                        .text_xs()
                                        .line_height(rems(0.8))
                                        .font_semibold()
                                        .text_color(fg)
                                        .child(glyph),
                                )
                            })
                            .when(is_flagged, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(rems(0.18))
                                        .right(rems(0.18))
                                        .size(rems(0.4))
                                        .rounded_full()
                                        .bg(cx.theme().warning),
                                )
                            });

                        row = row.child(cell);
                    }

                    rows.push(row);
                }
                rows
            },
        )
        .track_scroll(&scroll_handle)
        .size_full();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px_4()
            .pt_3()
            .child(vlist)
            .into_any_element()
    };

    let legend = h_flex()
        .flex_wrap()
        .gap_x_3()
        .gap_y_1p5()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(legend_item("✓", "答对", cx.theme().success))
        .child(legend_item("×", "答错", cx.theme().danger))
        .child(legend_item("•", "已选", cx.theme().primary))
        .child(
            h_flex()
                .gap_1()
                .child(div().size(rems(0.45)).rounded_full().bg(cx.theme().warning))
                .child("待复查"),
        );

    v_flex()
        .size_full()
        .min_h_0()
        .child(
            h_flex()
                .justify_between()
                .px_4()
                .py_2p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(format!("已答 {answered} / {total}")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("未答 {unanswered}")),
                ),
        )
        .child(body)
        .child(legend)
        .into_any_element()
}

fn legend_item(
    glyph: &'static str,
    label: &'static str,
    color: gpui_kit::Hsla,
) -> impl IntoElement {
    h_flex()
        .gap_1()
        .child(div().font_semibold().text_color(color).child(glyph))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::SHEET_COLS;

    #[test]
    fn sheet_virtual_row_count_matches_five_per_row() {
        assert_eq!(0usize.div_ceil(SHEET_COLS), 0);
        assert_eq!(1usize.div_ceil(SHEET_COLS), 1);
        assert_eq!(5usize.div_ceil(SHEET_COLS), 1);
        assert_eq!(6usize.div_ceil(SHEET_COLS), 2);
        assert_eq!(1000usize.div_ceil(SHEET_COLS), 200);
    }
}
