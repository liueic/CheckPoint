use crate::{CheckpointApp, NavSection};
use checkpoint_core::{
    LocalStore, QuestionBank, QuestionBankMeta, RetrievedChunk, SourceLocationRef, WorkspaceMeta,
};
use checkpoint_ui::{CheckpointIcon, DIALOG_MD_REM};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Sizable as _, StyledExt as _, WindowExt as _,
    command::{Command, CommandGroup, CommandItem, CommandState},
    h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, WeakEntity, Window, div, rems,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const MAX_QUESTION_RESULTS: usize = 8;
const MAX_SOURCE_CHUNK_RESULTS: usize = 6;
const SOURCE_SEARCH_DEBOUNCE_MS: u64 = 120;

#[derive(Debug, Clone)]
pub(crate) enum PaletteAction {
    NewWorkspace,
    ImportBank,
    ImportSources,
    ToggleTheme,
    StartMockExam,
    AiGenerateQuiz,
    ShowShortcuts,
    OpenSettings,
    SwitchWorkspace { ws_id: String },
    SwitchBank { ws_id: String, bank_id: String },
    OpenQuestion { question_id: String },
    OpenSourceChunk { loc: SourceLocationRef },
}

pub(crate) struct CommandPaletteContext {
    pub(crate) store: LocalStore,
    pub(crate) active_workspace_id: Option<String>,
    pub(crate) workspaces: Vec<WorkspaceMeta>,
    pub(crate) workspace_banks: HashMap<String, Vec<QuestionBankMeta>>,
    pub(crate) active_bank: Option<Arc<QuestionBank>>,
}

struct QuickCommandDef {
    label: &'static str,
    keywords: &'static [&'static str],
    icon: Icon,
    action: PaletteAction,
}

pub struct CommandPaletteView {
    app: WeakEntity<CheckpointApp>,
    store: LocalStore,
    active_workspace_id: Option<String>,
    workspaces: Vec<WorkspaceMeta>,
    workspace_banks: HashMap<String, Vec<QuestionBankMeta>>,
    active_bank: Option<Arc<QuestionBank>>,
    command_state: Entity<CommandState>,
    query: String,
    source_hits: Vec<RetrievedChunk>,
    search_generation: u64,
    _search_task: Option<Task<()>>,
}

impl CommandPaletteView {
    pub(crate) fn new(
        app: WeakEntity<CheckpointApp>,
        ctx: CommandPaletteContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let command_state = cx.new(|cx| CommandState::new(window, cx));
        Self {
            app,
            store: ctx.store,
            active_workspace_id: ctx.active_workspace_id,
            workspaces: ctx.workspaces,
            workspace_banks: ctx.workspace_banks,
            active_bank: ctx.active_bank,
            command_state,
            query: String::new(),
            source_hits: Vec::new(),
            search_generation: 0,
            _search_task: None,
        }
    }

    pub fn command_state(&self) -> Entity<CommandState> {
        self.command_state.clone()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.command_state.update(cx, |state, cx| {
            state.focus(window, cx);
        });
    }

    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.command_state.update(cx, |state, cx| {
            state.set_query(query.to_string(), window, cx);
        });
        self.handle_query_change(query, window, cx);
    }

    pub fn confirm_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.command_state.read(cx).selected_index() else {
            return false;
        };
        let (_, action_matrix) = self.build_groups();
        let Some(action) = action_matrix
            .get(index.section)
            .and_then(|rows| rows.get(index.row))
            .cloned()
        else {
            return false;
        };
        self.execute_action(action, window, cx);
        true
    }

    fn handle_query_change(
        &mut self,
        raw_query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = raw_query.to_string();
        if self.query == next {
            return;
        }
        self.query = next.clone();
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        self._search_task = None;

        let trimmed = next.trim().to_string();
        let Some(ws_id) = self.active_workspace_id.clone() else {
            self.source_hits.clear();
            self.command_state
                .update(cx, |s, cx| s.set_loading(false, window, cx));
            cx.notify();
            return;
        };

        if trimmed.is_empty() {
            self.source_hits.clear();
            self.command_state
                .update(cx, |s, cx| s.set_loading(false, window, cx));
            cx.notify();
            return;
        }

        self.command_state
            .update(cx, |s, cx| s.set_loading(true, window, cx));
        let store = self.store.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SOURCE_SEARCH_DEBOUNCE_MS))
                .await;

            let hits = cx
                .background_spawn(async move {
                    store
                        .search_workspace_sources(&ws_id, &trimmed, false, MAX_SOURCE_CHUNK_RESULTS)
                        .unwrap_or_default()
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.search_generation != generation {
                    return;
                }
                view.source_hits = hits;
                view.command_state
                    .update(cx, |s, cx| s.set_loading(false, window, cx));
                cx.notify();
            });
        });
        self._search_task = Some(task);
        cx.notify();
    }

    fn build_groups(&self) -> (Vec<CommandGroup>, Vec<Vec<PaletteAction>>) {
        let q_lower = self.query.trim().to_lowercase();
        let mut groups = Vec::new();
        let mut action_matrix: Vec<Vec<PaletteAction>> = Vec::new();

        // 1. Quick Commands
        let quick_defs = vec![
            QuickCommandDef {
                label: "新建学科文件夹…",
                keywords: &["new", "workspace", "subject", "新建", "学科"],
                icon: Icon::new(LucideIcon::FolderPlus),
                action: PaletteAction::NewWorkspace,
            },
            QuickCommandDef {
                label: "导入 JSON 题库…",
                keywords: &["import", "bank", "json", "导入", "题库"],
                icon: Icon::new(LucideIcon::Upload),
                action: PaletteAction::ImportBank,
            },
            QuickCommandDef {
                label: "导入学习资料（PDF/DOCX/PPTX/MD）…",
                keywords: &["import", "source", "pdf", "docx", "导入", "资料"],
                icon: Icon::new(CheckpointIcon::NotebookStudio),
                action: PaletteAction::ImportSources,
            },
            QuickCommandDef {
                label: "切换外观主题（浅色 / 深色 / 跟随系统）",
                keywords: &["theme", "dark", "light", "主题", "深色", "浅色"],
                icon: Icon::new(LucideIcon::Sun),
                action: PaletteAction::ToggleTheme,
            },
            QuickCommandDef {
                label: "开始模拟考试",
                keywords: &["exam", "mock", "test", "模拟", "考试"],
                icon: Icon::new(CheckpointIcon::MockExamTimer),
                action: PaletteAction::StartMockExam,
            },
            QuickCommandDef {
                label: "AI 基于资料生成题库",
                keywords: &["ai", "quiz", "generate", "出题", "生成"],
                icon: Icon::new(CheckpointIcon::QuizSpark),
                action: PaletteAction::AiGenerateQuiz,
            },
            QuickCommandDef {
                label: "快捷键速查",
                keywords: &["shortcuts", "hotkey", "keyboard", "快捷键"],
                icon: Icon::new(LucideIcon::Keyboard),
                action: PaletteAction::ShowShortcuts,
            },
            QuickCommandDef {
                label: "打开设置",
                keywords: &["settings", "preferences", "config", "设置"],
                icon: Icon::new(LucideIcon::Settings),
                action: PaletteAction::OpenSettings,
            },
        ];

        let mut quick_items = Vec::new();
        let mut quick_actions = Vec::new();
        for def in quick_defs {
            if matches_query(def.label, def.keywords, &q_lower) {
                quick_items.push(
                    CommandItem::new()
                        .label(def.label)
                        .icon(def.icon)
                        .keywords(def.keywords.iter().copied()),
                );
                quick_actions.push(def.action);
            }
        }
        if !quick_items.is_empty() {
            groups.push(CommandGroup::new().label("快捷命令").items(quick_items));
            action_matrix.push(quick_actions);
        }

        // 2. Workspaces & Banks
        let mut ws_items = Vec::new();
        let mut ws_actions = Vec::new();
        for ws in &self.workspaces {
            let is_active = self.active_workspace_id.as_deref() == Some(ws.id.as_str());
            let ws_label = format!("学科：{}", ws.name);
            if matches_query(
                &ws_label,
                &[&ws.name, &ws.description, "学科", "workspace"],
                &q_lower,
            ) {
                ws_items.push(
                    CommandItem::new()
                        .label(ws_label)
                        .icon(Icon::new(LucideIcon::FolderOpen))
                        .checked(is_active),
                );
                ws_actions.push(PaletteAction::SwitchWorkspace {
                    ws_id: ws.id.clone(),
                });
            }
            if let Some(banks) = self.workspace_banks.get(&ws.id) {
                for bank in banks {
                    let b_label =
                        format!("{} · {}（{} 题）", ws.name, bank.name, bank.question_count);
                    if matches_query(&b_label, &[&ws.name, &bank.name, "题库", "bank"], &q_lower)
                    {
                        let is_active_bank = self
                            .active_bank
                            .as_ref()
                            .is_some_and(|b| b.meta.id == bank.id);
                        ws_items.push(
                            CommandItem::new()
                                .label(b_label)
                                .icon(Icon::new(LucideIcon::Library))
                                .checked(is_active_bank),
                        );
                        ws_actions.push(PaletteAction::SwitchBank {
                            ws_id: ws.id.clone(),
                            bank_id: bank.id.clone(),
                        });
                    }
                }
            }
        }
        if !ws_items.is_empty() {
            groups.push(CommandGroup::new().label("学科与题库").items(ws_items));
            action_matrix.push(ws_actions);
        }

        // 3. Questions in active Arc<QuestionBank> (up to 8 matches)
        if let Some(bank) = &self.active_bank {
            let mut q_items = Vec::new();
            let mut q_actions = Vec::new();
            let max_q = if q_lower.is_empty() {
                5.min(MAX_QUESTION_RESULTS)
            } else {
                MAX_QUESTION_RESULTS
            };
            for q in &bank.questions {
                if q_lower.is_empty() || q.matches_query(&q_lower) {
                    let stem_preview = truncate_single_line(&q.stem, 54);
                    let label = format!("{} · {} — {}", q.id, q.chapter, stem_preview);
                    q_items.push(
                        CommandItem::new()
                            .label(label)
                            .icon(Icon::new(CheckpointIcon::PracticeBook)),
                    );
                    q_actions.push(PaletteAction::OpenQuestion {
                        question_id: q.id.clone(),
                    });
                    if q_items.len() >= max_q {
                        break;
                    }
                }
            }
            if !q_items.is_empty() {
                groups.push(
                    CommandGroup::new()
                        .label(format!("当前题库题目（{}）", bank.meta.name))
                        .items(q_items),
                );
                action_matrix.push(q_actions);
            }
        }

        // 4. Workspace Study Source Chunks (async Tantivy search hits, up to 6)
        if !self.source_hits.is_empty() {
            let mut s_items = Vec::new();
            let mut s_actions = Vec::new();
            for chunk in self.source_hits.iter().take(MAX_SOURCE_CHUNK_RESULTS) {
                let snippet = truncate_single_line(&chunk.text, 56);
                let loc_label = if chunk.location.trim().is_empty() {
                    chunk.source_name.clone()
                } else {
                    format!("{} · {}", chunk.source_name, chunk.location)
                };
                let label = format!("{loc_label} — {snippet}");
                s_items.push(
                    CommandItem::new()
                        .label(label)
                        .icon(Icon::new(CheckpointIcon::SourceHighlight)),
                );
                s_actions.push(PaletteAction::OpenSourceChunk {
                    loc: SourceLocationRef {
                        source_id: chunk.source_id.clone(),
                        chunk_id: chunk.chunk_id.clone(),
                        source_name: chunk.source_name.clone(),
                        location: chunk.location.clone(),
                        quote: Some(truncate_single_line(&chunk.text, 120).to_string()),
                    },
                });
            }
            if !s_items.is_empty() {
                groups.push(CommandGroup::new().label("学习资料片段").items(s_items));
                action_matrix.push(s_actions);
            }
        }

        (groups, action_matrix)
    }

    fn execute_action(&self, action: PaletteAction, window: &mut Window, cx: &mut App) {
        window.close_dialog(cx);
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |this, cx| match action {
            PaletteAction::NewWorkspace => this.open_new_workspace_dialog(window, cx),
            PaletteAction::ImportBank => this.open_import_bank_picker(None, window, cx),
            PaletteAction::ImportSources => this.open_import_sources_picker(None, window, cx),
            PaletteAction::ToggleTheme => this.toggle_theme(window, cx),
            PaletteAction::StartMockExam => this.navigate_to(NavSection::MockExam, window, cx),
            PaletteAction::AiGenerateQuiz => {
                this.navigate_to(NavSection::Notebook, window, cx);
                this.sources_view.update(cx, |v, cx| v.open_generator(cx));
            }
            PaletteAction::ShowShortcuts => this.open_shortcuts_dialog(window, cx),
            PaletteAction::OpenSettings => this.navigate_to(NavSection::Settings, window, cx),
            PaletteAction::SwitchWorkspace { ws_id } => {
                this.select_workspace(&ws_id, None, window, cx);
            }
            PaletteAction::SwitchBank { ws_id, bank_id } => {
                this.active_nav = NavSection::Practice;
                this.select_workspace(&ws_id, Some(&bank_id), window, cx);
            }
            PaletteAction::OpenQuestion { question_id } => {
                this.navigate_to(NavSection::Practice, window, cx);
                this.practice_view
                    .update(cx, |v, cx| v.open_question_by_id(&question_id, cx));
                this.focus_practice(window, cx);
            }
            PaletteAction::OpenSourceChunk { loc } => {
                this.inspect_source_location(loc, window, cx);
            }
        });
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (groups, action_matrix) = self.build_groups();
        let action_matrix = Arc::new(action_matrix);
        let entity_query = cx.entity().downgrade();
        let entity_confirm = cx.entity().downgrade();

        let mut command = Command::new(&self.command_state)
            .filterable(false)
            .bordered(false)
            .large()
            .placeholder("搜索题目、学习资料、学科或快捷命令…")
            .aria_label("全局命令面板")
            .accessibility_id("command-palette-input")
            .max_h(rems(22.0))
            .on_query(move |q, window, cx| {
                let q = q.to_string();
                let _ = entity_query.update(cx, |view, cx| {
                    view.handle_query_change(&q, window, cx);
                });
            })
            .on_confirm(move |index: IndexPath, window, cx| {
                if let Some(action) = action_matrix
                    .get(index.section)
                    .and_then(|rows| rows.get(index.row))
                    .cloned()
                {
                    let _ = entity_confirm.update(cx, |view, cx| {
                        view.execute_action(action, window, cx);
                    });
                }
            })
            .empty(|_, _, cx| {
                v_flex()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .py_8()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child("未找到匹配的结果"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("尝试输入题号、题干关键词、学习资料内容或命令名称"),
                    )
            })
            .footer(|_, _, cx| {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("↑↓ 选择 · Enter 确认 · Esc 关闭")
                    .child("⌘K 全局命令面板")
            });

        for (ix, group) in groups.into_iter().enumerate() {
            if ix > 0 {
                command = command.separator();
            }
            command = command.group(group);
        }

        div().id("command-palette-root").w_full().child(command)
    }
}

impl CheckpointApp {
    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app_weak = cx.entity().downgrade();
        let ctx = CommandPaletteContext {
            store: self.store.clone(),
            active_workspace_id: self.active_workspace.as_ref().map(|w| w.id.clone()),
            workspaces: self.workspaces.clone(),
            workspace_banks: self.workspace_banks.clone(),
            active_bank: self.active_bank.clone(),
        };
        let palette = cx.new(|cx| CommandPaletteView::new(app_weak, ctx, window, cx));
        self.command_palette = Some(palette.clone());

        let width = rems(DIALOG_MD_REM).to_pixels(window.rem_size());
        let palette_for_dialog = palette.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .width(width)
                .overlay_closable(true)
                .close_button(false)
                .p_0()
                .child(palette_for_dialog.clone())
        });
        let cmd_state = palette.read(cx).command_state();
        cmd_state.update(cx, |state, cx| {
            state.focus(window, cx);
        });
    }

    pub fn command_palette_view(&self) -> Option<Entity<CommandPaletteView>> {
        self.command_palette.clone()
    }
}

fn matches_query(label: &str, keywords: &[&str], query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if label.to_lowercase().contains(query_lower) {
        return true;
    }
    keywords
        .iter()
        .any(|kw| kw.to_lowercase().contains(query_lower))
}

fn truncate_single_line(text: &str, max_chars: usize) -> SharedString {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…").into()
    } else {
        prefix.into()
    }
}
