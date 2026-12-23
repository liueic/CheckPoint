use crate::{CheckpointApp, NavSection};
use checkpoint_core::SourceLocationRef;
use checkpoint_ui::{ActionRow, CheckpointIcon, CheckpointThemeTokens, RoundedTier};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

impl CheckpointApp {
    /// Strict Apple HIG 2-Level Sidebar:
    /// - Top: Subject Switcher dropdown (`ws-switcher-btn`)
    /// - Level 1: 5 Primary Navigation rows using `ActionRow` + bespoke `CheckpointIcon`
    /// - Level 2: Current Subject flat resources (Banks + Study Sources), NO pinned bottom controls
    pub(crate) fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);

        let active_ws = self.active_workspace.clone();
        let active_ws_id = active_ws.as_ref().map(|w| w.id.clone());
        let active_ws_name = active_ws
            .as_ref()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "选择或新建学科".to_string());

        let active_banks = active_ws_id
            .as_ref()
            .and_then(|id| self.workspace_banks.get(id).cloned())
            .unwrap_or_default();
        let active_sources = active_ws_id
            .as_ref()
            .and_then(|id| self.workspace_sources.get(id).cloned())
            .unwrap_or_default();

        let review_badge = self.cached_stats.as_deref().map_or_else(
            || self.active_progress.wrong_question_ids().len(),
            |s| s.due_today_count + s.wrong_book_count,
        );
        let active_src_count = active_sources.len();

        // Top: Subject Switcher Dropdown
        let workspaces_snapshot = self.workspaces.clone();
        let ws_dir_opt = active_ws
            .as_ref()
            .map(|ws| self.store.workspace_dir_for(ws));
        let app_entity = cx.entity().clone();
        let active_ws_for_menu = active_ws.clone();

        let subject_switcher = Button::new("ws-switcher-btn")
            .outline()
            .small()
            .w_full()
            .accessibility_label(format!("当前学科：{active_ws_name}，点击切换或管理学科"))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(LucideIcon::FolderOpen)
                                    .small()
                                    .text_color(tokens.cobalt_text),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.sidebar_foreground)
                                    .child(active_ws_name.clone()),
                            ),
                    )
                    .child(
                        Icon::new(LucideIcon::ChevronDown)
                            .xsmall()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .dropdown_menu(move |mut menu, _, _| {
                let current_id = active_ws_for_menu.as_ref().map(|w| w.id.as_str());
                if workspaces_snapshot.is_empty() {
                    menu = menu.item(PopupMenuItem::new("暂无学科，请先新建").disabled(true));
                } else {
                    for ws in &workspaces_snapshot {
                        let ws_id = ws.id.clone();
                        let is_current = current_id == Some(ws.id.as_str());
                        let app_switch = app_entity.clone();
                        let mut item = PopupMenuItem::new(ws.name.clone()).checked(is_current);
                        if !is_current {
                            item = item.icon(LucideIcon::Folder);
                        }
                        menu = menu.item(item.on_click(move |_, window, cx| {
                            app_switch.update(cx, |this, cx| {
                                this.select_workspace(&ws_id, None, window, cx);
                            });
                        }));
                    }
                }

                menu = menu.separator();

                let app_new = app_entity.clone();
                menu = menu.item(
                    PopupMenuItem::new("新建学科…")
                        .icon(LucideIcon::FolderPlus)
                        .on_click(move |_, window, cx| {
                            app_new.update(cx, |this, cx| {
                                this.open_new_workspace_dialog(window, cx);
                            });
                        }),
                );

                if let Some(ws) = &active_ws_for_menu {
                    let app_ren = app_entity.clone();
                    let ren_id = ws.id.clone();
                    let ren_name = ws.name.clone();
                    menu = menu.item(
                        PopupMenuItem::new("重命名当前学科…").on_click(move |_, window, cx| {
                            app_ren.update(cx, |this, cx| {
                                this.open_rename_workspace_dialog(
                                    ren_id.clone(),
                                    ren_name.clone(),
                                    window,
                                    cx,
                                );
                            });
                        }),
                    );

                    if let Some(ws_dir) = ws_dir_opt.clone() {
                        menu = menu.item(
                            PopupMenuItem::new("在访达中打开")
                                .icon(LucideIcon::FolderOpen)
                                .on_click(move |_, _, cx| {
                                    cx.reveal_path(&ws_dir);
                                }),
                        );
                    }

                    let app_folder = app_entity.clone();
                    let folder_ws_id = ws.id.clone();
                    menu = menu.item(
                        PopupMenuItem::new("从文件夹批量导入…")
                            .icon(LucideIcon::Upload)
                            .on_click(move |_, window, cx| {
                                app_folder.update(cx, |this, cx| {
                                    this.open_import_folder_picker(
                                        Some(folder_ws_id.clone()),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );

                    menu = menu.separator();

                    let app_del = app_entity.clone();
                    let del_id = ws.id.clone();
                    let del_name = ws.name.clone();
                    menu = menu.item(
                        PopupMenuItem::new("删除当前学科…")
                            .icon(LucideIcon::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                app_del.update(cx, |this, cx| {
                                    this.request_delete_workspace(
                                        del_id.clone(),
                                        del_name.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );
                }

                menu
            });

        // Level 1: Primary Navigation (5 items)
        let active_nav = self.active_nav;
        let nav_section = v_flex()
            .w_full()
            .gap_0p5()
            .child(self.render_primary_nav_row(
                "nav-practice",
                Icon::new(CheckpointIcon::PracticeBook).small(),
                "刷题",
                None,
                active_nav == NavSection::Practice,
                NavSection::Practice,
                cx,
            ))
            .child(self.render_primary_nav_row(
                "nav-exam",
                Icon::new(CheckpointIcon::MockExamTimer).small(),
                "模拟考试",
                None,
                active_nav == NavSection::MockExam,
                NavSection::MockExam,
                cx,
            ))
            .child(self.render_primary_nav_row(
                "nav-review",
                Icon::new(CheckpointIcon::ReviewOrbit).small(),
                "复习与错题",
                Some(review_badge),
                active_nav == NavSection::Review,
                NavSection::Review,
                cx,
            ))
            .child(self.render_primary_nav_row(
                "nav-notebook",
                Icon::new(CheckpointIcon::NotebookStudio).small(),
                "研学笔记本",
                Some(active_src_count),
                active_nav == NavSection::Notebook,
                NavSection::Notebook,
                cx,
            ))
            .child(self.render_primary_nav_row(
                "nav-settings",
                Icon::new(LucideIcon::Settings).small(),
                "设置",
                None,
                active_nav == NavSection::Settings,
                NavSection::Settings,
                cx,
            ));

        // Level 2A: Current Subject Banks (flat list)
        let active_bank_id = self.active_bank.as_ref().map(|b| b.meta.id.clone());
        let mut banks_list = v_flex().w_full().gap_0p5();
        if active_banks.is_empty() {
            banks_list = banks_list.child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("暂无题库，点击 + 导入或拖入 JSON"),
            );
        } else if let Some(ws_id) = active_ws_id.clone() {
            for bmeta in &active_banks {
                let bid = bmeta.id.clone();
                let bname = bmeta.name.clone();
                let q_count = bmeta.question_count;
                let is_active_bank = active_bank_id.as_deref() == Some(bid.as_str());

                let app_click = cx.entity().clone();
                let app_ctx = cx.entity().clone();
                let app_drop = cx.entity().clone();
                let ws_click = ws_id.clone();
                let bid_click = bid.clone();

                let ws_ctx_play = ws_id.clone();
                let bid_ctx_play = bid.clone();
                let ws_ctx_del = ws_id.clone();
                let bid_ctx_del = bid.clone();
                let bname_ctx_del = bname.clone();

                let ws_drop_play = ws_id.clone();
                let bid_drop_play = bid.clone();
                let ws_drop_del = ws_id.clone();
                let bid_drop_del = bid.clone();
                let bname_drop_del = bname.clone();

                let row = ActionRow::new(SharedString::from(format!("bank-row-{bid}")))
                    .selected(is_active_bank)
                    .rounded_tier(RoundedTier::Medium)
                    .aria_label(format!("题库：{bname}，共 {q_count} 题"))
                    .w_full()
                    .px_2()
                    .py_1()
                    .on_click(move |_, window, cx| {
                        app_click.update(cx, |this, cx| {
                            this.active_nav = NavSection::Practice;
                            this.select_workspace(&ws_click, Some(&bid_click), window, cx);
                        });
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Icon::new(LucideIcon::Library)
                                            .xsmall()
                                            .text_color(if is_active_bank {
                                                tokens.cobalt_text
                                            } else {
                                                theme.muted_foreground
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .when(is_active_bank, |d| {
                                                d.font_medium().text_color(tokens.cobalt_text)
                                            })
                                            .when(!is_active_bank, |d| {
                                                d.text_color(theme.sidebar_foreground)
                                            })
                                            .child(bname.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_0p5()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{q_count}")),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("bank-more-{bid}")))
                                            .ghost()
                                            .xsmall()
                                            .icon(LucideIcon::Ellipsis)
                                            .accessibility_label(format!("{bname} 更多操作"))
                                            .dropdown_menu(move |menu, _, _| {
                                                let app_p = app_drop.clone();
                                                let app_d = app_drop.clone();
                                                let ws_p = ws_drop_play.clone();
                                                let bid_p = bid_drop_play.clone();
                                                let ws_d = ws_drop_del.clone();
                                                let bid_d = bid_drop_del.clone();
                                                let bname_d = bname_drop_del.clone();
                                                menu.item(
                                                    PopupMenuItem::new("开始刷题")
                                                        .icon(CheckpointIcon::PracticeBook)
                                                        .on_click(move |_, window, cx| {
                                                            app_p.update(cx, |this, cx| {
                                                                this.active_nav =
                                                                    NavSection::Practice;
                                                                this.select_workspace(
                                                                    &ws_p,
                                                                    Some(&bid_p),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .separator()
                                                .item(
                                                    PopupMenuItem::new("删除题库…")
                                                        .icon(LucideIcon::Trash)
                                                        .danger()
                                                        .on_click(move |_, window, cx| {
                                                            app_d.update(cx, |this, cx| {
                                                                this.request_delete_bank(
                                                                    ws_d.clone(),
                                                                    bid_d.clone(),
                                                                    bname_d.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                            }),
                                    ),
                            ),
                    );

                let wrapped = div().w_full().child(row).context_menu(move |menu, _, _| {
                    let app_p = app_ctx.clone();
                    let app_d = app_ctx.clone();
                    let ws_p = ws_ctx_play.clone();
                    let bid_p = bid_ctx_play.clone();
                    let ws_d = ws_ctx_del.clone();
                    let bid_d = bid_ctx_del.clone();
                    let bname_d = bname_ctx_del.clone();
                    menu.item(
                        PopupMenuItem::new("开始刷题")
                            .icon(CheckpointIcon::PracticeBook)
                            .on_click(move |_, window, cx| {
                                app_p.update(cx, |this, cx| {
                                    this.active_nav = NavSection::Practice;
                                    this.select_workspace(&ws_p, Some(&bid_p), window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("删除题库…")
                            .icon(LucideIcon::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                app_d.update(cx, |this, cx| {
                                    this.request_delete_bank(
                                        ws_d.clone(),
                                        bid_d.clone(),
                                        bname_d.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                });

                banks_list = banks_list.child(wrapped);
            }
        }

        let banks_section = v_flex()
            .w_full()
            .gap_1()
            .pt_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(format!("题库 ({})", active_banks.len())),
                    )
                    .child(
                        Button::new("side-import-bank")
                            .ghost()
                            .xsmall()
                            .icon(LucideIcon::Plus)
                            .accessibility_label("导入 JSON 题库")
                            .tooltip("导入 JSON 题库 (⌘O)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_bank_picker(None, window, cx);
                            })),
                    ),
            )
            .child(banks_list);

        // Level 2B: Current Subject Study Sources (compact flat list)
        let mut sources_list = v_flex().w_full().gap_0p5();
        if active_sources.is_empty() {
            sources_list = sources_list.child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("暂无资料，支持 PDF / DOCX / PPTX / MD"),
            );
        } else if let Some(ws_id) = active_ws_id.clone() {
            for smeta in &active_sources {
                let sid = smeta.id.clone();
                let sname = smeta.name.clone();
                let enabled = smeta.enabled_for_ai;
                let doc_icon = CheckpointIcon::for_source_kind(smeta.kind);

                let app_open = cx.entity().clone();
                let loc_click = SourceLocationRef {
                    source_id: sid.clone(),
                    chunk_id: String::new(),
                    source_name: sname.clone(),
                    location: String::new(),
                    quote: None,
                };

                let app_ctx = cx.entity().clone();
                let loc_ctx_nb = loc_click.clone();
                let loc_ctx_drawer = loc_click.clone();
                let ws_ctx = ws_id.clone();
                let sid_ctx = sid.clone();
                let sname_ctx = sname.clone();

                let row = ActionRow::new(SharedString::from(format!("source-row-{sid}")))
                    .rounded_tier(RoundedTier::Medium)
                    .aria_label(format!(
                        "学习资料：{sname}（{}）",
                        if enabled { "已启用 AI 检索" } else { "已暂停" }
                    ))
                    .w_full()
                    .px_2()
                    .py_1()
                    .on_click(move |_, window, cx| {
                        let loc = loc_click.clone();
                        app_open.update(cx, |this, cx| {
                            this.open_source_from_sidebar(loc, window, cx);
                        });
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Icon::new(doc_icon).xsmall().text_color(if enabled {
                                            tokens.cobalt_text
                                        } else {
                                            theme.muted_foreground
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(if enabled {
                                                theme.sidebar_foreground
                                            } else {
                                                theme.muted_foreground
                                            })
                                            .child(sname.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(if enabled {
                                        tokens.cobalt_text
                                    } else {
                                        theme.border
                                    }),
                            ),
                    );

                let wrapped = div().w_full().child(row).context_menu(move |menu, _, _| {
                    let app_nb = app_ctx.clone();
                    let app_dr = app_ctx.clone();
                    let app_tg = app_ctx.clone();
                    let app_dl = app_ctx.clone();
                    let l_nb = loc_ctx_nb.clone();
                    let l_dr = loc_ctx_drawer.clone();
                    let ws_t = ws_ctx.clone();
                    let sid_t = sid_ctx.clone();
                    let ws_d = ws_ctx.clone();
                    let sid_d = sid_ctx.clone();
                    let sname_d = sname_ctx.clone();

                    menu.item(
                        PopupMenuItem::new("在研学笔记本中打开")
                            .icon(CheckpointIcon::NotebookStudio)
                            .on_click(move |_, window, cx| {
                                let loc = l_nb.clone();
                                app_nb.update(cx, |this, cx| {
                                    this.open_source_from_sidebar(loc, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("在右侧原文面板查看")
                            .icon(CheckpointIcon::SourceHighlight)
                            .on_click(move |_, window, cx| {
                                let loc = l_dr.clone();
                                app_dr.update(cx, |this, cx| {
                                    this.inspect_source_location(loc, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(if enabled {
                            "暂停参与 AI 检索"
                        } else {
                            "启用参与 AI 检索"
                        })
                        .icon(LucideIcon::Check)
                        .on_click(move |_, _, cx| {
                            app_tg.update(cx, |this, cx| {
                                let _ = this.store.set_source_enabled(&ws_t, &sid_t, !enabled);
                                this.refresh_workspace_registry();
                                this.sync_sources_and_ai_workspace(cx);
                                cx.notify();
                            });
                        }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("删除资料…")
                            .icon(LucideIcon::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                app_dl.update(cx, |this, cx| {
                                    this.request_delete_source(
                                        ws_d.clone(),
                                        sid_d.clone(),
                                        sname_d.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                });

                sources_list = sources_list.child(wrapped);
            }
        }

        let sources_section = v_flex()
            .w_full()
            .gap_1()
            .pt_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(format!("学习资料 ({})", active_sources.len())),
                    )
                    .child(
                        Button::new("side-import-source")
                            .ghost()
                            .xsmall()
                            .icon(LucideIcon::Plus)
                            .accessibility_label("导入学习资料")
                            .tooltip("导入学习资料 (⌘⇧O)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_sources_picker(None, window, cx);
                            })),
                    ),
            )
            .child(sources_list);

        v_flex()
            .id("sidebar-nav")
            .role(Role::Navigation)
            .aria_label("主导航与学科资源")
            .size_full()
            .min_h_0()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .w_full()
                    .px_3()
                    .pt_3()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(theme.sidebar_border)
                    .child(subject_switcher),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .p_3()
                            .pb_6()
                            .gap_1()
                            .child(nav_section)
                            .child(banks_section)
                            .child(sources_section),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_primary_nav_row(
        &self,
        id: &'static str,
        icon: Icon,
        label: &'static str,
        badge: Option<usize>,
        active: bool,
        target: NavSection,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = CheckpointThemeTokens::global(cx);
        let aria = match badge.filter(|&n| n > 0) {
            Some(n) => SharedString::from(format!("{label}（{n}）")),
            None => SharedString::from(label),
        };
        let app_entity = cx.entity().clone();

        ActionRow::new(id)
            .selected(active)
            .rounded_tier(RoundedTier::Medium)
            .aria_label(aria)
            .w_full()
            .px_2p5()
            .py_1p5()
            .on_click(move |_, window, cx| {
                app_entity.update(cx, |this, cx| {
                    this.navigate_to(target, window, cx);
                });
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2p5()
                            .child(icon.text_color(if active {
                                tokens.cobalt_text
                            } else {
                                theme.muted_foreground
                            }))
                            .child(
                                div()
                                    .text_sm()
                                    .when(active, |d| {
                                        d.font_semibold().text_color(tokens.cobalt_text)
                                    })
                                    .when(!active, |d| d.text_color(theme.sidebar_foreground))
                                    .child(label),
                            ),
                    )
                    .when_some(badge.filter(|&n| n > 0), |row, n| {
                        row.child(
                            div()
                                .px_1p5()
                                .py(px(1.))
                                .rounded_full()
                                .bg(if active {
                                    tokens.citation_bg
                                } else {
                                    theme.muted
                                })
                                .text_xs()
                                .font_medium()
                                .text_color(if active {
                                    tokens.cobalt_text
                                } else {
                                    theme.muted_foreground
                                })
                                .child(format!("{n}")),
                        )
                    }),
            )
    }
}
