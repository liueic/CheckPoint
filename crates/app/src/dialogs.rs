use crate::CheckpointApp;
use checkpoint_core::BankProgressData;
use checkpoint_ui::{DIALOG_MD_REM, DIALOG_SM_REM};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    notification::Notification,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Focusable as _, ParentElement as _, Styled as _, Window, div, rems,
};

impl CheckpointApp {
    pub(crate) fn open_new_workspace_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder("例如：毛概、分子生物学、数据结构"));
        let fh = input.read(cx).focus_handle(cx);
        let entity = cx.entity().clone();
        let sub = cx.subscribe_in(&input, window, {
            let entity = entity.clone();
            move |_, state, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let name = state.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        entity.update(cx, |this, cx| {
                            this.create_workspace_by_name(&name, window, cx);
                        });
                        window.close_dialog(cx);
                    }
                }
            }
        });
        self._dialog_sub = Some(sub);

        let width = rems(DIALOG_SM_REM).to_pixels(window.rem_size());
        let entity_ok = entity.clone();
        let input_ok = input.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let entity_ok = entity_ok.clone();
            let input_ok = input_ok.clone();
            dialog
                .title("新建学科文件夹")
                .width(width)
                .overlay_closable(true)
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("将在本地数据目录创建独立的学科文件夹，用于存放该科题库、研学资料、对话记录与模拟考历史。"),
                        )
                        .child(Input::new(&input).aria_label("学科名称")),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("ws-new-cancel")
                                .outline()
                                .label("取消")
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("ws-new-confirm")
                                .primary()
                                .label("创建学科")
                                .on_click(move |_, window, cx| {
                                    let name = input_ok.read(cx).value().trim().to_string();
                                    if !name.is_empty() {
                                        entity_ok.update(cx, |this, cx| {
                                            this.create_workspace_by_name(&name, window, cx);
                                        });
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
        });
        window.focus(&fh, cx);
    }

    pub(crate) fn open_rename_workspace_dialog(
        &mut self,
        ws_id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current_name));
        let fh = input.read(cx).focus_handle(cx);
        let entity = cx.entity().clone();
        let ws_id_sub = ws_id.clone();
        let sub = cx.subscribe_in(&input, window, {
            let entity = entity.clone();
            move |_, state, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let name = state.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        entity.update(cx, |this, cx| {
                            match this.store.rename_workspace(&ws_id_sub, &name) {
                                Ok(_) => {
                                    this.refresh_workspace_registry();
                                    this.push_workspace_and_bank_to_children(cx);
                                    cx.notify();
                                }
                                Err(err) => window.push_notification(
                                    Notification::error(format!("重命名失败：{err}")),
                                    cx,
                                ),
                            }
                        });
                        window.close_dialog(cx);
                    }
                }
            }
        });
        self._dialog_sub = Some(sub);

        let width = rems(DIALOG_SM_REM).to_pixels(window.rem_size());
        window.open_dialog(cx, move |dialog, _, cx| {
            let entity = entity.clone();
            let ws_id = ws_id.clone();
            let input_ok = input.clone();
            dialog
                .title("重命名学科")
                .width(width)
                .overlay_closable(true)
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("本地磁盘上的对应学科文件夹也会同步重命名。"),
                        )
                        .child(Input::new(&input).aria_label("新学科名称")),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("ws-ren-cancel")
                                .outline()
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ws-ren-confirm")
                                .primary()
                                .label("保存")
                                .on_click(move |_, window, cx| {
                                    let name = input_ok.read(cx).value().trim().to_string();
                                    if !name.is_empty() {
                                        entity.update(cx, |this, cx| {
                                            match this.store.rename_workspace(&ws_id, &name) {
                                                Ok(_) => {
                                                    this.refresh_workspace_registry();
                                                    this.push_workspace_and_bank_to_children(cx);
                                                    cx.notify();
                                                }
                                                Err(err) => window.push_notification(
                                                    Notification::error(format!(
                                                        "重命名失败：{err}"
                                                    )),
                                                    cx,
                                                ),
                                            }
                                        });
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
        });
        window.focus(&fh, cx);
    }

    pub(crate) fn request_delete_workspace(
        &mut self,
        ws_id: String,
        ws_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let ws_id = ws_id.clone();
            let ws_name_inner = ws_name.clone();
            alert
                .title(format!("删除学科「{ws_name}」？"))
                .description("将移除该学科文件夹及其中保存的题库、学习资料、复习记录、对话与模拟考历史，原外部磁盘文件不受影响。")
                .confirm()
                .ok_text("删除学科")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        if this.store.delete_workspace(&ws_id).is_ok() {
                            this.refresh_workspace_registry();
                            if this
                                .active_workspace
                                .as_ref()
                                .is_some_and(|w| w.id == ws_id)
                            {
                                if let Some(next_ws) = this.workspaces.first().map(|w| w.id.clone())
                                {
                                    this.select_workspace(&next_ws, None, window, cx);
                                } else {
                                    this.active_workspace = None;
                                    this.active_bank = None;
                                    this.active_progress = BankProgressData::default();
                                    this.recompute_cached_stats();
                                    this.source_inspector.update(cx, |v, cx| v.clear(cx));
                                    this.push_workspace_and_bank_to_children(cx);
                                }
                            }
                            window.push_notification(
                                Notification::info(format!("已删除学科「{ws_name_inner}」")),
                                cx,
                            );
                            cx.notify();
                        }
                    });
                    true
                })
        });
    }

    pub(crate) fn request_delete_bank(
        &mut self,
        ws_id: String,
        bank_id: String,
        bank_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let ws_id = ws_id.clone();
            let bank_id = bank_id.clone();
            let bank_name_inner = bank_name.clone();
            alert
                .title(format!("删除题库「{bank_name}」？"))
                .description("将同时移除本地保存的题库副本与学习记录，原磁盘文件不受影响。")
                .confirm()
                .ok_text("删除")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        if this
                            .store
                            .delete_bank_in_workspace(&ws_id, &bank_id)
                            .is_ok()
                        {
                            this.refresh_workspace_registry();
                            this.invalidate_exam_pool(cx);
                            if this
                                .active_bank
                                .as_ref()
                                .is_some_and(|b| b.meta.id == bank_id)
                            {
                                let next_bank = this
                                    .workspace_banks
                                    .get(&ws_id)
                                    .and_then(|l| l.first())
                                    .map(|b| b.id.clone());
                                this.select_workspace(&ws_id, next_bank.as_deref(), window, cx);
                            } else {
                                this.sync_workspace_banks_to_children(cx);
                            }
                            window.push_notification(
                                Notification::info(format!("已删除题库「{bank_name_inner}」")),
                                cx,
                            );
                            cx.notify();
                        }
                    });
                    true
                })
        });
    }

    pub(crate) fn request_delete_source(
        &mut self,
        ws_id: String,
        source_id: String,
        source_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let ws_id = ws_id.clone();
            let sid = source_id.clone();
            alert
                .title(format!("删除资料「{source_name}」？"))
                .description("将移除本地副本、全文检索索引与向量缓存，原磁盘文件不受影响。")
                .confirm()
                .ok_text("删除")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("取消")
                .on_ok(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        let _ = this.store.delete_source(&ws_id, &sid);
                        if this
                            .source_inspector
                            .read(cx)
                            .active_source_id()
                            .is_some_and(|active| active == sid)
                        {
                            this.source_inspector.update(cx, |v, cx| v.clear(cx));
                        }
                        this.refresh_workspace_registry();
                        this.sync_sources_and_ai_workspace(cx);
                        cx.notify();
                    });
                    true
                })
        });
    }

    pub(crate) fn request_reset_bank_progress(
        &mut self,
        ws_id: String,
        bank_id: String,
        bank_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let ws_id = ws_id.clone();
            let bank_id = bank_id.clone();
            alert
                .title(format!("清空「{bank_name}」的学习进度？"))
                .description(
                    "将重置该题库的刷题记录、FSRS 复习排期、错题本和收藏，题库原题本身不会被删除。",
                )
                .confirm()
                .ok_text("清空进度")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Ok(fresh) = this
                            .store
                            .reset_bank_progress_in_workspace(&ws_id, &bank_id)
                        {
                            this.active_progress = fresh;
                            this.recompute_cached_stats();
                            this.push_workspace_and_bank_to_children(cx);
                            window.push_notification(Notification::info("已清空当前题库进度"), cx);
                            cx.notify();
                        }
                    });
                    true
                })
        });
    }

    pub(crate) fn open_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shortcuts: &[(&str, &str)] = &[
            ("A–F / 1–6", "选择对应选项（多选为勾选 / 取消）"),
            ("Enter", "多选或填空提交答案，或进入下一题"),
            ("← / →", "切换上一题 / 下一题"),
            ("S", "收藏 / 取消收藏当前题目"),
            ("M", "标记 / 取消标记待复查"),
            ("⌘K", "打开全局命令面板（搜题 / 搜资料 / 快捷指令）"),
            ("⌘O", "导入 JSON 题库到当前学科"),
            ("⌘⇧O", "导入学习资料（PDF / DOCX / PPTX / MD）"),
            ("⌘⇧N", "新建学科文件夹"),
            ("⌘\\", "展开 / 收起左侧边栏"),
            ("⌘J", "展开 / 收起答题卡"),
            ("⌘I / ⌘⇧I", "向 AI 提问 / 切换 AI 助教面板"),
            ("⌘+ / ⌘- / ⌘0", "放大 / 缩小 / 重置阅读字号"),
            ("⌘,", "打开设置"),
            ("⌘/", "打开键盘快捷键速查"),
        ];

        let width = rems(DIALOG_MD_REM).to_pixels(window.rem_size());
        window.open_dialog(cx, move |dialog, _, cx| {
            let mut list = v_flex().w_full();
            for (keys, desc) in shortcuts {
                list = list.child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_4()
                        .py_1p5()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(*desc),
                        )
                        .child(Kbd::label(*keys).outline()),
                );
            }
            dialog
                .title("键盘快捷键")
                .width(width)
                .overlay_closable(true)
                .child(div().max_h(rems(34.0)).overflow_y_scrollbar().child(list))
        });
    }
}
