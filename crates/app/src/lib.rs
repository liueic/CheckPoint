mod command_palette;
mod dialogs;
mod sidebar;

pub use command_palette::CommandPaletteView;

use checkpoint_ai::QuestionAiContext;
use checkpoint_assistant::{AssistantEvent, AssistantView};
use checkpoint_core::{
    AppSettings, BankProgressData, BankStats, CitationRecord, LocalStore, PracticeMode,
    QuestionBank, QuestionBankMeta, SourceKind, SourceLocationRef, StudySourceMeta,
    ThemePreference, WorkspaceMeta, compute_bank_stats,
};
use checkpoint_practice::{
    PracticeEvent, PracticeView, QuestionSnapshot, render_answer_sheet_panel,
};
use checkpoint_review::{ReviewEvent, ReviewTab, ReviewView};
use checkpoint_settings::{
    DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE, SettingsEvent, SettingsView,
};
use checkpoint_sources::{SourcesEvent, SourcesView};
use checkpoint_ui::{
    CheckpointIcon, CheckpointThemeTokens, DRAWER_MAX_REM, DRAWER_MIN_REM, SIDEBAR_MAX_REM,
    SIDEBAR_MIN_REM, SourceInspectorEvent, SourceInspectorView, apply_checkpoint_theme_preference,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, ResizableState, Sizable as _, StyledExt as _, Theme, TitleBar,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, h_resizable,
    notification::Notification,
    resizable_panel,
    status_bar::StatusBar,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyBinding, Menu, MenuItem, OsAction, ParentElement as _,
    PathPromptOptions, Render, Styled as _, Subscription, Task, Window, actions, div, px,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const APP_KEY_CONTEXT: &str = "CheckpointApp";

actions!(
    checkpoint_app,
    [
        OpenCommandPalette,
        ImportBank,
        ImportSources,
        NewWorkspace,
        OpenSettings,
        ToggleSidebar,
        ToggleAnswerSheet,
        ToggleAiDrawer,
        ToggleTheme,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ShowShortcuts,
        QuitApp,
    ]
);

pub fn init_app(cx: &mut App) {
    checkpoint_practice::init(cx);

    // Bind ALL shortcuts BEFORE calling cx.set_menus(...) so macOS menu items pick up bindings.
    cx.bind_keys([
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        KeyBinding::new("cmd-o", ImportBank, None),
        KeyBinding::new("ctrl-o", ImportBank, None),
        KeyBinding::new("cmd-shift-o", ImportSources, None),
        KeyBinding::new("ctrl-shift-o", ImportSources, None),
        KeyBinding::new("cmd-shift-n", NewWorkspace, None),
        KeyBinding::new("ctrl-shift-n", NewWorkspace, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("cmd-\\", ToggleSidebar, None),
        KeyBinding::new("ctrl-\\", ToggleSidebar, None),
        KeyBinding::new("cmd-j", ToggleAnswerSheet, None),
        KeyBinding::new("ctrl-j", ToggleAnswerSheet, None),
        KeyBinding::new("cmd-shift-i", ToggleAiDrawer, None),
        KeyBinding::new("ctrl-shift-i", ToggleAiDrawer, None),
        KeyBinding::new("cmd-shift-l", ToggleTheme, None),
        KeyBinding::new("ctrl-shift-l", ToggleTheme, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("cmd-0", ResetZoom, None),
        KeyBinding::new("ctrl-0", ResetZoom, None),
        KeyBinding::new("cmd-/", ShowShortcuts, None),
        KeyBinding::new("ctrl-/", ShowShortcuts, None),
        KeyBinding::new("cmd-q", QuitApp, None),
    ]);

    cx.on_action(|_: &QuitApp, cx| cx.quit());

    cx.set_menus(vec![
        Menu {
            name: "Checkpoint".into(),
            items: vec![
                MenuItem::action("命令面板…", OpenCommandPalette),
                MenuItem::action("设置…", OpenSettings),
                MenuItem::action("快捷键速查…", ShowShortcuts),
                MenuItem::separator(),
                MenuItem::action("退出 Checkpoint", QuitApp),
            ],
            disabled: false,
        },
        Menu {
            name: "文件".into(),
            items: vec![
                MenuItem::action("新建学科文件夹…", NewWorkspace),
                MenuItem::separator(),
                MenuItem::action("导入 JSON 题库…", ImportBank),
                MenuItem::action("导入学习资料（PDF/DOCX/PPTX）…", ImportSources),
            ],
            disabled: false,
        },
        Menu {
            name: "编辑".into(),
            items: vec![
                MenuItem::os_action("撤销", gpui_kit::NoAction, OsAction::Undo),
                MenuItem::os_action("重做", gpui_kit::NoAction, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("剪切", gpui_kit::NoAction, OsAction::Cut),
                MenuItem::os_action("复制", gpui_kit::NoAction, OsAction::Copy),
                MenuItem::os_action("粘贴", gpui_kit::NoAction, OsAction::Paste),
                MenuItem::os_action("全选", gpui_kit::NoAction, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            name: "视图".into(),
            items: vec![
                MenuItem::action("命令面板…", OpenCommandPalette),
                MenuItem::separator(),
                MenuItem::action("切换左侧边栏", ToggleSidebar),
                MenuItem::action("切换答题卡", ToggleAnswerSheet),
                MenuItem::action("切换 AI 助教面板", ToggleAiDrawer),
                MenuItem::separator(),
                MenuItem::action("放大字号", ZoomIn),
                MenuItem::action("缩小字号", ZoomOut),
                MenuItem::action("重置字号", ResetZoom),
                MenuItem::separator(),
                MenuItem::action("切换主题", ToggleTheme),
            ],
            disabled: false,
        },
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavSection {
    Practice,
    MockExam,
    Review,
    Notebook,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightDrawerTab {
    AnswerSheet,
    AiTutor,
    SourceInspector,
}

#[derive(Debug, Default)]
struct DroppedImportSummary {
    ws_id: String,
    imported_banks: Vec<QuestionBankMeta>,
    imported_sources: Vec<StudySourceMeta>,
    ignored_count: usize,
    errors: Vec<String>,
}

pub struct CheckpointApp {
    pub(crate) store: LocalStore,
    pub(crate) settings: AppSettings,
    pub(crate) workspaces: Vec<WorkspaceMeta>,
    pub(crate) active_workspace: Option<WorkspaceMeta>,
    pub(crate) workspace_banks: HashMap<String, Vec<QuestionBankMeta>>,
    pub(crate) workspace_sources: HashMap<String, Vec<StudySourceMeta>>,
    pub(crate) active_bank: Option<Arc<QuestionBank>>,
    pub(crate) active_progress: BankProgressData,
    pub(crate) cached_stats: Option<Arc<BankStats>>,
    pub(crate) active_nav: NavSection,
    sidebar_visible: bool,
    right_drawer: Option<RightDrawerTab>,
    resizable_state: Entity<ResizableState>,
    exam_pool_dirty: bool,
    exam_pool_loaded_ws: Option<String>,
    exam_pool_generation: u64,
    _exam_pool_task: Option<Task<()>>,
    pub(crate) practice_view: Entity<PracticeView>,
    pub(crate) review_view: Entity<ReviewView>,
    pub(crate) sources_view: Entity<SourcesView>,
    pub(crate) assistant_view: Entity<AssistantView>,
    pub(crate) source_inspector: Entity<SourceInspectorView>,
    pub(crate) settings_view: Entity<SettingsView>,
    pub(crate) command_palette: Option<Entity<CommandPaletteView>>,
    focus_handle: FocusHandle,
    pub(crate) _dialog_sub: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for CheckpointApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CheckpointApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = LocalStore::open_default().expect("open local checkpoint store");
        Self::new_with_store(store, window, cx)
    }

    pub fn new_with_store(store: LocalStore, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = store.load_settings();
        apply_app_theme(&settings, window, cx);

        let workspaces = store.list_workspaces().unwrap_or_default();
        let initial_ws = settings
            .last_workspace_id
            .clone()
            .and_then(|id| workspaces.iter().find(|w| w.id == id).cloned())
            .or_else(|| workspaces.first().cloned());

        let mut workspace_banks = HashMap::new();
        let mut workspace_sources = HashMap::new();
        for ws in &workspaces {
            workspace_banks.insert(
                ws.id.clone(),
                store.list_banks_in_workspace(&ws.id).unwrap_or_default(),
            );
            workspace_sources.insert(
                ws.id.clone(),
                store.list_sources(&ws.id).unwrap_or_default(),
            );
        }

        let active_bank = initial_ws.as_ref().and_then(|ws| {
            let list = workspace_banks.get(&ws.id)?;
            let target_id = settings
                .last_bank_id
                .as_deref()
                .filter(|id| list.iter().any(|b| b.id == *id))
                .or_else(|| list.first().map(|b| b.id.as_str()))?;
            store.load_bank_in_workspace(&ws.id, target_id).ok().map(Arc::new)
        });

        let active_progress = match (&initial_ws, &active_bank) {
            (Some(ws), Some(b)) => store.load_progress_in_workspace(&ws.id, &b.meta.id),
            _ => BankProgressData::default(),
        };

        let cached_stats = active_bank
            .as_deref()
            .map(|b| Arc::new(compute_bank_stats(b, &active_progress)));

        let practice_view = cx.new(|cx| {
            let mut v = PracticeView::new(window, cx);
            v.set_preferences(
                settings.practice.auto_advance_on_correct,
                settings.practice.show_explanation_immediately,
            );
            v
        });
        let review_view = cx.new(|cx| ReviewView::new(window, cx));
        let sources_view = cx.new(|cx| {
            let mut v =
                SourcesView::new(settings.ai.clone(), settings.web_search.clone(), window, cx);
            v.set_configs(
                settings.ai.clone(),
                settings.web_search.clone(),
                settings.embedding.clone(),
                cx,
            );
            v
        });
        let assistant_view = cx.new(|cx| {
            let mut v = AssistantView::new(settings.ai.clone(), window, cx);
            v.set_web_search_config(settings.web_search.clone(), cx);
            v.set_embedding_config(settings.embedding.clone(), cx);
            v
        });
        let source_inspector = cx.new(SourceInspectorView::new);
        let settings_view = cx.new(|cx| {
            SettingsView::new(
                settings.clone(),
                store.root_dir().to_path_buf(),
                window,
                cx,
            )
        });
        let resizable_state = cx.new(|_| ResizableState::default());

        let mut subs = Vec::new();
        subs.push(cx.on_app_quit(|this, _cx| {
            let store = this.store.clone();
            async move {
                let _ = store.flush();
            }
        }));
        subs.push(cx.observe_window_appearance(window, |_this, window, cx| {
            // Defer so our Apple Cobalt tokens win after gpui-component's built-in appearance hook.
            cx.defer_in(window, |this, window, cx| {
                apply_app_theme(&this.settings, window, cx);
                cx.notify();
            });
        }));
        subs.push(cx.on_focus_lost(window, |this, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| this.focus_handle.clone());
            target.focus(window, cx);
        }));
        subs.push(
            cx.subscribe_in(&practice_view, window, |this, _, event, window, cx| {
                this.handle_practice_event(event.clone(), window, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&review_view, window, |this, _, event, window, cx| {
                this.handle_review_event(event.clone(), window, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&sources_view, window, |this, _, event, window, cx| {
                this.handle_sources_event(event.clone(), window, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&assistant_view, window, |this, _, event, window, cx| {
                this.handle_assistant_event(event.clone(), window, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&source_inspector, window, |this, _, event, window, cx| {
                this.handle_source_inspector_event(event.clone(), window, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&settings_view, window, |this, _, event, window, cx| {
                this.handle_settings_event(event.clone(), window, cx);
            }),
        );

        let mut app = Self {
            store,
            settings,
            workspaces,
            active_workspace: initial_ws,
            workspace_banks,
            workspace_sources,
            active_bank,
            active_progress,
            cached_stats,
            active_nav: NavSection::Practice,
            sidebar_visible: true,
            right_drawer: None,
            resizable_state,
            exam_pool_dirty: true,
            exam_pool_loaded_ws: None,
            exam_pool_generation: 0,
            _exam_pool_task: None,
            practice_view,
            review_view,
            sources_view,
            assistant_view,
            source_inspector,
            settings_view,
            command_palette: None,
            focus_handle: cx.focus_handle().tab_stop(true),
            _dialog_sub: None,
            _subscriptions: subs,
        };

        app.push_workspace_and_bank_to_children(cx);
        app
    }

    // ---------- Public accessors & test helpers ----------

    pub fn active_nav(&self) -> NavSection {
        self.active_nav
    }

    pub fn workspace_count(&self) -> usize {
        self.workspaces.len()
    }

    pub fn active_bank_count(&self) -> usize {
        self.active_workspace
            .as_ref()
            .and_then(|ws| self.workspace_banks.get(&ws.id))
            .map_or(0, Vec::len)
    }

    pub fn right_drawer(&self) -> Option<RightDrawerTab> {
        self.right_drawer
    }

    pub fn font_size(&self) -> f32 {
        self.settings.practice.font_size
    }

    pub fn practice_view(&self) -> Entity<PracticeView> {
        self.practice_view.clone()
    }

    pub fn review_view(&self) -> Entity<ReviewView> {
        self.review_view.clone()
    }

    pub fn source_inspector_view(&self) -> Entity<SourceInspectorView> {
        self.source_inspector.clone()
    }

    pub fn wrong_question_ids(&self) -> Vec<String> {
        self.active_progress.wrong_question_ids()
    }

    pub fn create_workspace_by_name(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.store.create_workspace(name, "") {
            Ok(ws) => {
                let ws_name = ws.name.clone();
                self.refresh_workspace_registry();
                self.select_workspace(&ws.id, None, window, cx);
                window.push_notification(
                    Notification::success(format!("已创建学科「{ws_name}」")),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(Notification::error(format!("创建失败：{err}")), cx);
            }
        }
    }

    pub fn select_workspace_by_id(
        &mut self,
        ws_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_workspace(ws_id, None, window, cx);
    }

    pub fn import_bank_from_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws = match self.ensure_active_workspace() {
            Ok(w) => w,
            Err(err) => {
                window.push_notification(Notification::error(format!("创建学科失败：{err}")), cx);
                return;
            }
        };
        self.import_bank_into_workspace(&ws.id, path, window, cx);
    }

    pub fn inspect_citation(
        &mut self,
        cite: CitationRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match SourceLocationRef::try_from(&cite) {
            Ok(loc) => {
                self.inspect_source_location(loc, window, cx);
            }
            Err(_) => {
                if let Some(url) = cite.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                    cx.open_url(url);
                } else {
                    window.push_notification(
                        Notification::warning("该引用缺少可定位的本地出处信息"),
                        cx,
                    );
                }
            }
        }
    }

    pub fn inspect_source_location(
        &mut self,
        loc: SourceLocationRef,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = &self.active_workspace else {
            return;
        };
        let store = self.store.clone();
        let ws_id = ws.id.clone();

        self.right_drawer = Some(RightDrawerTab::SourceInspector);
        self.source_inspector.update(cx, |view, cx| {
            view.open_target(store, ws_id, loc.clone().into(), cx);
        });

        if self.active_nav == NavSection::Notebook {
            self.sources_view.update(cx, |view, cx| {
                view.open_chunk(loc, cx);
            });
        }
        cx.notify();
    }

    pub(crate) fn open_source_from_sidebar(
        &mut self,
        loc: SourceLocationRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_to(NavSection::Notebook, window, cx);
        self.sources_view.update(cx, |view, cx| {
            view.open_chunk(loc, cx);
        });
        cx.notify();
    }

    // ---------- Workspace, Bank & Stats Sync ----------

    pub(crate) fn recompute_cached_stats(&mut self) {
        self.cached_stats = self
            .active_bank
            .as_deref()
            .map(|bank| Arc::new(compute_bank_stats(bank, &self.active_progress)));
    }

    fn ensure_active_workspace(&mut self) -> anyhow::Result<WorkspaceMeta> {
        if let Some(ws) = &self.active_workspace {
            return Ok(ws.clone());
        }
        let ws = self.store.ensure_default_workspace()?;
        self.refresh_workspace_registry();
        self.active_workspace = Some(ws.clone());
        Ok(ws)
    }

    fn import_bank_into_workspace(
        &mut self,
        ws_id: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.store.import_bank_file_into_workspace(ws_id, path, None) {
            Ok(bank) => {
                let name = bank.meta.name.clone();
                let count = bank.questions.len();
                self.refresh_workspace_registry();
                self.invalidate_exam_pool(cx);
                self.select_workspace(ws_id, Some(&bank.meta.id), window, cx);
                window.push_notification(
                    Notification::success(format!("已导入「{name}」（共 {count} 题）")),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(Notification::error(format!("导入失败：{err}")), cx);
            }
        }
    }

    fn import_source_into_workspace(
        &mut self,
        ws_id: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let ws_id = ws_id.to_string();
        let path_owned = path.to_path_buf();
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("资料")
            .to_string();
        window.push_notification(Notification::info(format!("正在解析「{fname}」…")), cx);

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move { store.import_source_file(&ws_id, &path_owned) })
                .await;
            this.update_in(cx, |view, window, cx| match res {
                Ok(src) => {
                    let sname = src.meta.name.clone();
                    let n = src.meta.chunk_count;
                    view.refresh_workspace_registry();
                    view.sync_sources_and_ai_workspace(cx);
                    window.push_notification(
                        Notification::success(format!("已解析「{sname}」（{n} 个片段）")),
                        cx,
                    );
                    cx.notify();
                }
                Err(err) => {
                    window.push_notification(
                        Notification::error(format!("解析「{fname}」失败：{err}")),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    fn import_folder_into_workspace(
        &mut self,
        ws_id: &str,
        folder: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let ws_id_owned = ws_id.to_string();
        let folder_owned = folder.to_path_buf();
        window.push_notification(Notification::info("正在批量导入文件夹内容…"), cx);

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    store.import_folder_into_workspace(&ws_id_owned, &folder_owned)
                })
                .await;
            this.update_in(cx, |view, window, cx| match res {
                Ok(report) => {
                    view.refresh_workspace_registry();
                    view.invalidate_exam_pool(cx);
                    if let Some(first_bank) = report.imported_banks.first() {
                        view.select_workspace(
                            &first_bank.workspace_id,
                            Some(&first_bank.id),
                            window,
                            cx,
                        );
                    } else {
                        view.sync_sources_and_ai_workspace(cx);
                    }
                    let summary = format!(
                        "导入完成：{} 份题库，{} 份学习资料{}",
                        report.imported_banks.len(),
                        report.imported_sources.len(),
                        if report.errors.is_empty() {
                            String::new()
                        } else {
                            format!("（{} 个文件失败）", report.errors.len())
                        }
                    );
                    if report.errors.is_empty() {
                        window.push_notification(Notification::success(summary), cx);
                    } else {
                        window.push_notification(Notification::warning(summary), cx);
                    }
                    cx.notify();
                }
                Err(err) => {
                    window.push_notification(Notification::error(format!("导入失败：{err}")), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn handle_dropped_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dropped: Vec<PathBuf> = paths.paths().to_vec();
        if dropped.is_empty() {
            return;
        }

        let store = self.store.clone();
        let active_ws_id = self.active_workspace.as_ref().map(|w| w.id.clone());
        window.push_notification(
            Notification::info(format!("正在导入拖入的 {} 个项目…", dropped.len())),
            cx,
        );

        cx.spawn_in(window, async move |this, cx| {
            let result: anyhow::Result<DroppedImportSummary> = cx
                .background_spawn(async move {
                    let ws_id = match active_ws_id {
                        Some(id) => id,
                        None => store.ensure_default_workspace()?.id,
                    };
                    let mut summary = DroppedImportSummary {
                        ws_id: ws_id.clone(),
                        ..Default::default()
                    };

                    for path in dropped {
                        if path.is_dir() {
                            match store.import_folder_into_workspace(&ws_id, &path) {
                                Ok(report) => {
                                    summary.imported_banks.extend(report.imported_banks);
                                    summary.imported_sources.extend(report.imported_sources);
                                    summary.errors.extend(report.errors);
                                }
                                Err(err) => {
                                    summary.errors.push(format!(
                                        "{}：{err}",
                                        path.file_name()
                                            .and_then(|n| n.to_str())
                                            .unwrap_or("文件夹")
                                    ));
                                }
                            }
                            continue;
                        }

                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if ext == "json" {
                            match store.import_bank_file_into_workspace(&ws_id, &path, None) {
                                Ok(bank) => summary.imported_banks.push(bank.meta),
                                Err(err) => summary.errors.push(format!(
                                    "{}：{err}",
                                    path.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("JSON")
                                )),
                            }
                        } else if SourceKind::is_supported_extension(&path) {
                            match store.import_source_file(&ws_id, &path) {
                                Ok(src) => summary.imported_sources.push(src.meta),
                                Err(err) => summary.errors.push(format!(
                                    "{}：{err}",
                                    path.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("资料")
                                )),
                            }
                        } else {
                            summary.ignored_count += 1;
                        }
                    }

                    Ok(summary)
                })
                .await;

            this.update_in(cx, |view, window, cx| match result {
                Ok(summary) => {
                    view.refresh_workspace_registry();
                    view.invalidate_exam_pool(cx);

                    if let Some(first_bank) = summary.imported_banks.first() {
                        view.select_workspace(
                            &first_bank.workspace_id,
                            Some(&first_bank.id),
                            window,
                            cx,
                        );
                    } else if view.active_workspace.is_none() {
                        view.select_workspace(&summary.ws_id, None, window, cx);
                    } else {
                        view.sync_sources_and_ai_workspace(cx);
                    }

                    if summary.imported_banks.is_empty()
                        && summary.imported_sources.is_empty()
                        && summary.errors.is_empty()
                    {
                        window.push_notification(
                            Notification::warning(
                                "未检测到受支持的文件格式（支持 JSON 题库及 PDF/DOCX/PPTX/XLSX/MD/TXT）",
                            ),
                            cx,
                        );
                    } else {
                        let mut parts = Vec::new();
                        if !summary.imported_banks.is_empty() {
                            parts.push(format!("{} 份题库", summary.imported_banks.len()));
                        }
                        if !summary.imported_sources.is_empty() {
                            parts.push(format!("{} 份学习资料", summary.imported_sources.len()));
                        }
                        if !summary.errors.is_empty() {
                            parts.push(format!("{} 个失败", summary.errors.len()));
                        }
                        if summary.ignored_count > 0 {
                            parts.push(format!("{} 个忽略", summary.ignored_count));
                        }
                        let msg = format!("拖拽导入完成：{}", parts.join("，"));
                        if summary.errors.is_empty() {
                            window.push_notification(Notification::success(msg), cx);
                        } else {
                            window.push_notification(Notification::warning(msg), cx);
                        }
                    }
                    cx.notify();
                }
                Err(err) => {
                    window.push_notification(Notification::error(format!("拖拽导入失败：{err}")), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn refresh_workspace_registry(&mut self) {
        self.workspaces = self.store.list_workspaces().unwrap_or_default();
        self.workspace_banks.clear();
        self.workspace_sources.clear();
        for ws in &self.workspaces {
            self.workspace_banks.insert(
                ws.id.clone(),
                self.store
                    .list_banks_in_workspace(&ws.id)
                    .unwrap_or_default(),
            );
            self.workspace_sources.insert(
                ws.id.clone(),
                self.store.list_sources(&ws.id).unwrap_or_default(),
            );
        }
        if let Some(cur) = &self.active_workspace {
            self.active_workspace = self.workspaces.iter().find(|w| w.id == cur.id).cloned();
        }
    }

    pub(crate) fn select_workspace(
        &mut self,
        ws_id: &str,
        preferred_bank_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspaces.iter().find(|w| w.id == ws_id).cloned() else {
            return;
        };
        let ws_changed = self
            .active_workspace
            .as_ref()
            .is_none_or(|cur| cur.id != ws.id);

        let list = self
            .workspace_banks
            .get(&ws.id)
            .cloned()
            .unwrap_or_default();
        let target_bank_id = preferred_bank_id
            .filter(|id| list.iter().any(|b| b.id == *id))
            .map(ToString::to_string)
            .or_else(|| {
                self.active_bank
                    .as_ref()
                    .filter(|b| {
                        b.meta.workspace_id == ws.id && list.iter().any(|m| m.id == b.meta.id)
                    })
                    .map(|b| b.meta.id.clone())
            })
            .or_else(|| list.first().map(|b| b.id.clone()));

        let next_bank = target_bank_id
            .as_deref()
            .and_then(|bid| self.store.load_bank_in_workspace(&ws.id, bid).ok())
            .map(Arc::new);
        let next_progress = next_bank
            .as_ref()
            .map(|b| self.store.load_progress_in_workspace(&ws.id, &b.meta.id))
            .unwrap_or_default();

        self.active_workspace = Some(ws.clone());
        self.active_bank = next_bank;
        self.active_progress = next_progress;
        self.recompute_cached_stats();

        if ws_changed {
            self.exam_pool_dirty = true;
            self.exam_pool_loaded_ws = None;
            self.source_inspector.update(cx, |v, cx| v.clear(cx));
        }

        self.settings.last_workspace_id = Some(ws.id.clone());
        self.settings.last_bank_id = self.active_bank.as_ref().map(|b| b.meta.id.clone());
        let _ = self.store.save_settings(&self.settings);

        self.push_workspace_and_bank_to_children(cx);
        if self.active_nav == NavSection::MockExam {
            self.ensure_workspace_exam_pool_loaded(cx);
        } else if self.active_nav == NavSection::Practice {
            self.focus_practice(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn push_workspace_and_bank_to_children(&mut self, cx: &mut Context<Self>) {
        let bank = self.active_bank.clone();
        let stats = self.cached_stats.clone();
        let progress = self.active_progress.clone();

        self.practice_view.update(cx, |v, cx| {
            v.set_bank(bank.clone(), progress.clone(), cx);
        });
        self.review_view.update(cx, |v, cx| {
            v.set_data(bank, stats, progress, cx);
        });

        self.sync_workspace_banks_to_children(cx);
        self.sync_sources_and_ai_workspace(cx);
        let snap = self.practice_view.read(cx).current_snapshot();
        self.sync_ai_context(snap, cx);
    }

    pub(crate) fn sync_workspace_banks_to_children(&mut self, cx: &mut Context<Self>) {
        let banks = self
            .active_workspace
            .as_ref()
            .and_then(|ws| self.workspace_banks.get(&ws.id).cloned())
            .unwrap_or_default();
        self.sources_view.update(cx, |v, cx| {
            v.set_workspace_banks(banks.clone(), cx);
        });

        // Push lightweight workspace bank metadata immediately WITHOUT synchronously loading
        // all workspace banks into a combined exam pool. The full pool loads lazily on
        // background_spawn when entering MockExam.
        if let Some(ws) = &self.active_workspace {
            if self.exam_pool_dirty || self.exam_pool_loaded_ws.as_deref() != Some(ws.id.as_str())
            {
                let ws_name = ws.name.clone();
                let history = self.store.load_workspace_exam_history(&ws.id);
                self.practice_view.update(cx, |v, cx| {
                    v.set_workspace_exam_data(
                        Some(ws_name),
                        banks,
                        None,
                        HashMap::new(),
                        history,
                        cx,
                    );
                });
            }
        } else {
            self.practice_view.update(cx, |v, cx| {
                v.set_workspace_exam_data(None, Vec::new(), None, HashMap::new(), Vec::new(), cx);
            });
        }
    }

    pub(crate) fn invalidate_exam_pool(&mut self, cx: &mut Context<Self>) {
        self.exam_pool_dirty = true;
        self.exam_pool_loaded_ws = None;
        self.exam_pool_generation = self.exam_pool_generation.wrapping_add(1);
        self._exam_pool_task = None;
        if self.active_nav == NavSection::MockExam {
            self.ensure_workspace_exam_pool_loaded(cx);
        }
    }

    fn ensure_workspace_exam_pool_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        if !self.exam_pool_dirty && self.exam_pool_loaded_ws.as_deref() == Some(ws.id.as_str()) {
            return;
        }

        let banks = self
            .workspace_banks
            .get(&ws.id)
            .cloned()
            .unwrap_or_default();
        let store = self.store.clone();
        let ws_id = ws.id.clone();
        let ws_name = ws.name.clone();
        self.exam_pool_generation = self.exam_pool_generation.wrapping_add(1);
        let generation = self.exam_pool_generation;

        let task = cx.spawn(async move |this, cx| {
            let built = cx
                .background_spawn(async move {
                    let (pool, origins) = store
                        .build_workspace_exam_pool(&ws_id, &[])
                        .map(|(p, o)| (Some(Arc::new(p)), o))
                        .unwrap_or((None, HashMap::new()));
                    let history = store.load_workspace_exam_history(&ws_id);
                    (ws_id, ws_name, banks, pool, origins, history)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.exam_pool_generation != generation {
                    return;
                }
                let (loaded_ws_id, ws_name, banks, pool, origins, history) = built;
                if view
                    .active_workspace
                    .as_ref()
                    .is_some_and(|w| w.id == loaded_ws_id)
                {
                    view.exam_pool_dirty = false;
                    view.exam_pool_loaded_ws = Some(loaded_ws_id);
                    view.practice_view.update(cx, |v, cx| {
                        v.set_workspace_exam_data(
                            Some(ws_name),
                            banks,
                            pool,
                            origins,
                            history,
                            cx,
                        );
                    });
                    cx.notify();
                }
            });
        });
        self._exam_pool_task = Some(task);
    }

    pub(crate) fn sync_sources_and_ai_workspace(&mut self, cx: &mut Context<Self>) {
        let ws = self.active_workspace.clone();
        let sources = ws
            .as_ref()
            .and_then(|w| self.workspace_sources.get(&w.id).cloned())
            .unwrap_or_default();
        let enabled_n = sources.iter().filter(|s| s.enabled_for_ai).count();
        let store = self.store.clone();

        self.sources_view.update(cx, |v, cx| {
            v.set_workspace(store.clone(), ws.clone(), sources, cx);
        });
        self.assistant_view.update(cx, |v, cx| {
            v.set_workspace_context(
                store,
                ws.as_ref().map(|w| w.id.clone()),
                ws.as_ref().map(|w| w.name.clone()),
                enabled_n,
                cx,
            );
        });
    }

    fn sync_progress_to_children(&mut self, cx: &mut Context<Self>) {
        let progress = self.active_progress.clone();
        let stats = self.cached_stats.clone();
        self.practice_view
            .update(cx, |v, cx| v.sync_progress(progress.clone(), cx));
        self.review_view
            .update(cx, |v, cx| v.sync_progress(stats, progress, cx));
    }

    pub(crate) fn focus_practice(&self, window: &mut Window, cx: &mut Context<Self>) {
        let fh = self.practice_view.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
    }

    fn sync_ai_context(&mut self, snap: Option<QuestionSnapshot>, cx: &mut Context<Self>) {
        let bank_id = self.active_bank.as_ref().map(|b| b.meta.id.clone());
        let ctx = snap.map(|s| QuestionAiContext {
            question: s.question,
            user_selected: s.user_selected,
            has_submitted: s.has_submitted,
        });
        self.assistant_view
            .update(cx, |v, cx| v.set_question_context(bank_id, ctx, cx));
    }

    fn set_font_size(&mut self, next: f32, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = next.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (self.settings.practice.font_size - clamped).abs() < 0.01 {
            return;
        }
        self.settings.practice.font_size = clamped;
        let _ = self.store.save_settings(&self.settings);
        apply_app_theme(&self.settings, window, cx);
        self.settings_view
            .update(cx, |v, cx| v.sync_settings(self.settings.clone(), window, cx));
        cx.notify();
    }

    // ---------- File pickers ----------

    pub(crate) fn open_import_bank_picker(
        &mut self,
        target_ws_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws_id = match target_ws_id {
            Some(id) => id,
            None => match self.ensure_active_workspace() {
                Ok(ws) => ws.id,
                Err(err) => {
                    window.push_notification(Notification::error(format!("{err}")), cx);
                    return;
                }
            },
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择一个或多个 JSON 题库文件".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |view, window, cx| {
                    for path in paths {
                        view.import_bank_into_workspace(&ws_id, &path, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn open_import_sources_picker(
        &mut self,
        target_ws_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws_id = match target_ws_id {
            Some(id) => id,
            None => match self.ensure_active_workspace() {
                Ok(ws) => ws.id,
                Err(err) => {
                    window.push_notification(Notification::error(format!("{err}")), cx);
                    return;
                }
            },
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择学习资料（PDF / DOCX / DOC / PPTX / PPT / XLSX / MD / TXT）".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |view, window, cx| {
                    for path in paths {
                        view.import_source_into_workspace(&ws_id, &path, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn open_import_folder_picker(
        &mut self,
        target_ws_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws_id = match target_ws_id {
            Some(id) => id,
            None => match self.ensure_active_workspace() {
                Ok(ws) => ws.id,
                Err(err) => {
                    window.push_notification(Notification::error(format!("{err}")), cx);
                    return;
                }
            },
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择包含 JSON 题库与学习资料的文件夹".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(folder) = paths.into_iter().next()
            {
                this.update_in(cx, |view, window, cx| {
                    view.import_folder_into_workspace(&ws_id, &folder, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    // ---------- Event handlers ----------

    fn handle_practice_event(
        &mut self,
        event: PracticeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_id) = self.active_workspace.as_ref().map(|w| w.id.clone()) else {
            if matches!(event, PracticeEvent::RequestImportBank) {
                self.open_import_bank_picker(None, window, cx);
            }
            return;
        };

        match event {
            PracticeEvent::AnswerSubmitted {
                question_id,
                selected,
                is_correct,
            } => {
                let streak = self.settings.practice.wrong_book_mastery_streak;
                let _ = self.store.record_answer_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &question_id,
                    selected,
                    is_correct,
                    streak,
                );
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                cx.notify();
            }
            PracticeEvent::SubmitSelfGrade {
                question_id,
                is_correct,
            } => {
                let streak = self.settings.practice.wrong_book_mastery_streak;
                let marker = if is_correct { "掌握" } else { "未掌握" }.to_string();
                let _ = self.store.record_answer_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &question_id,
                    vec![marker],
                    is_correct,
                    streak,
                );
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                cx.notify();
            }
            PracticeEvent::FsrsRated {
                question_id,
                prior_state,
                rating,
            } => {
                let _ = self.store.record_fsrs_rating_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &question_id,
                    prior_state,
                    rating,
                );
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                cx.notify();
            }
            PracticeEvent::ExamFinished(result) => {
                let streak = self.settings.practice.wrong_book_mastery_streak;
                let score_msg = format!(
                    "交卷完成：得分 {:.1} / {:.1}（正确率 {:.0}%）",
                    result.earned_score,
                    result.max_score,
                    result.score_rate() * 100.0
                );
                let fallback_bank = self.active_bank.as_ref().map(|b| b.meta.id.as_str());
                let _ = self.store.record_workspace_exam_result(
                    &ws_id,
                    fallback_bank,
                    result,
                    streak,
                );
                if let Some(b) = &self.active_bank {
                    self.active_progress = self
                        .store
                        .load_progress_in_workspace(&ws_id, &b.meta.id);
                }
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                self.invalidate_exam_pool(cx);
                window.push_notification(Notification::info(score_msg), cx);
                cx.notify();
            }
            PracticeEvent::ToggleFavorite(qid) => {
                if let Ok(fav) = self.store.toggle_favorite_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &qid,
                ) {
                    self.recompute_cached_stats();
                    self.sync_progress_to_children(cx);
                    window.push_notification(
                        Notification::info(if fav { "已加入收藏" } else { "已取消收藏" }),
                        cx,
                    );
                    cx.notify();
                }
            }
            PracticeEvent::AskAi(snap) => {
                self.sync_ai_context(Some(snap), cx);
                self.right_drawer = Some(RightDrawerTab::AiTutor);
                self.assistant_view
                    .update(cx, |v, cx| v.focus_input(window, cx));
                cx.notify();
            }
            PracticeEvent::AskAiVariant(snap) => {
                let stem_preview: String = snap.question.stem.chars().take(48).collect();
                let topic = if snap.question.topic.trim().is_empty() {
                    format!("同类变式题：{stem_preview}")
                } else {
                    format!("{} · 同类变式题（{stem_preview}）", snap.question.topic)
                };
                self.navigate_to(NavSection::Notebook, window, cx);
                self.sources_view
                    .update(cx, |v, cx| v.open_generator_with_context(topic, cx));
                cx.notify();
            }
            PracticeEvent::InspectSource(loc) => {
                self.inspect_source_location(loc, window, cx);
            }
            PracticeEvent::QuestionChanged(snap) => {
                self.sync_ai_context(snap, cx);
                cx.notify();
            }
            PracticeEvent::ToggleAnswerSheet => {
                self.right_drawer = match self.right_drawer {
                    Some(RightDrawerTab::AnswerSheet) => None,
                    _ => Some(RightDrawerTab::AnswerSheet),
                };
                cx.notify();
            }
            PracticeEvent::RequestImportBank => {
                self.open_import_bank_picker(Some(ws_id), window, cx);
            }
        }
    }

    fn handle_review_event(
        &mut self,
        event: ReviewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_id) = self.active_workspace.as_ref().map(|w| w.id.clone()) else {
            if matches!(event, ReviewEvent::RequestImportBank) {
                self.open_import_bank_picker(None, window, cx);
            }
            return;
        };
        match event {
            ReviewEvent::PracticeSpacedReview => {
                self.active_nav = NavSection::Practice;
                self.practice_view
                    .update(cx, |v, cx| v.start_mode(PracticeMode::SpacedReview, None, cx));
                self.focus_practice(window, cx);
                cx.notify();
            }
            ReviewEvent::PracticeWrongBook => {
                self.active_nav = NavSection::Practice;
                self.practice_view
                    .update(cx, |v, cx| v.start_mode(PracticeMode::WrongReview, None, cx));
                self.focus_practice(window, cx);
                cx.notify();
            }
            ReviewEvent::PracticeFavorites => {
                self.active_nav = NavSection::Practice;
                self.practice_view
                    .update(cx, |v, cx| v.start_mode(PracticeMode::Favorites, None, cx));
                self.focus_practice(window, cx);
                cx.notify();
            }
            ReviewEvent::PracticeChapter(ch) => {
                self.active_nav = NavSection::Practice;
                self.practice_view
                    .update(cx, |v, cx| v.start_mode(PracticeMode::Chapter(ch), None, cx));
                self.focus_practice(window, cx);
                cx.notify();
            }
            ReviewEvent::OpenQuestion(qid) => {
                self.active_nav = NavSection::Practice;
                self.practice_view
                    .update(cx, |v, cx| v.open_question_by_id(&qid, cx));
                self.focus_practice(window, cx);
                cx.notify();
            }
            ReviewEvent::RemoveFromWrongBook(qid) => {
                let _ = self.store.remove_from_wrong_book_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &qid,
                );
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                window.push_notification(Notification::success("已标记掌握并移出错题本"), cx);
                cx.notify();
            }
            ReviewEvent::ToggleFavorite(qid) => {
                let _ = self.store.toggle_favorite_in_workspace(
                    &ws_id,
                    &mut self.active_progress,
                    &qid,
                );
                self.recompute_cached_stats();
                self.sync_progress_to_children(cx);
                cx.notify();
            }
            ReviewEvent::ExportWrongQuestions => {
                let Some(bank) = &self.active_bank else {
                    return;
                };
                let bank_id = bank.meta.id.clone();
                let default_name = format!("{}-错题集.json", bank.meta.name);
                let store = self.store.clone();
                let start_dir = self
                    .store
                    .workspace_dir(&ws_id)
                    .unwrap_or_else(|_| self.store.root_dir().to_path_buf());
                let rx = cx.prompt_for_new_path(&start_dir, Some(&default_name));
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = rx.await {
                        let res = cx
                            .background_spawn(async move {
                                store.export_wrong_questions_json_in_workspace(
                                    &ws_id, &bank_id, &path,
                                )
                            })
                            .await;
                        this.update_in(cx, |_, window, cx| match res {
                            Ok(n) => window.push_notification(
                                Notification::success(format!("已导出 {n} 道错题")),
                                cx,
                            ),
                            Err(err) => window.push_notification(
                                Notification::error(format!("导出失败：{err}")),
                                cx,
                            ),
                        })
                        .ok();
                    }
                })
                .detach();
            }
            ReviewEvent::AskAiQuestion(q) => {
                let q = *q;
                let prog = self.active_progress.questions.get(&q.id);
                let snap = QuestionSnapshot {
                    question: q,
                    user_selected: prog.map(|p| p.last_selected.clone()).unwrap_or_default(),
                    has_submitted: true,
                };
                self.sync_ai_context(Some(snap), cx);
                self.right_drawer = Some(RightDrawerTab::AiTutor);
                self.assistant_view
                    .update(cx, |v, cx| v.focus_input(window, cx));
                cx.notify();
            }
            ReviewEvent::InspectSource(loc) => {
                self.inspect_source_location(loc, window, cx);
            }
            ReviewEvent::RequestImportBank => {
                self.open_import_bank_picker(Some(ws_id), window, cx);
            }
        }
    }

    fn handle_sources_event(
        &mut self,
        event: SourcesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SourcesEvent::RequestImportSources => {
                self.open_import_sources_picker(None, window, cx);
            }
            SourcesEvent::RequestImportFolder => {
                self.open_import_folder_picker(None, window, cx);
            }
            SourcesEvent::ToggleSourceEnabled { source_id, enabled } => {
                if let Some(ws) = &self.active_workspace {
                    let _ = self.store.set_source_enabled(&ws.id, &source_id, enabled);
                    self.refresh_workspace_registry();
                    self.sync_sources_and_ai_workspace(cx);
                    cx.notify();
                }
            }
            SourcesEvent::DeleteSource { source_id, name } => {
                if let Some(ws) = self.active_workspace.clone() {
                    self.request_delete_source(ws.id, source_id, name, window, cx);
                }
            }
            SourcesEvent::AskAiAboutSnippet { prompt } => {
                self.sync_ai_context(None, cx);
                self.right_drawer = Some(RightDrawerTab::AiTutor);
                self.assistant_view.update(cx, |v, cx| {
                    v.send_prompt(prompt, cx);
                });
                cx.notify();
            }
            SourcesEvent::InspectSource(loc) => {
                self.inspect_source_location(loc, window, cx);
            }
            SourcesEvent::GeneratedBankSaved(bank) => {
                let ws_id = bank.meta.workspace_id.clone();
                let bank_id = bank.meta.id.clone();
                let count = bank.questions.len();
                let name = bank.meta.name.clone();
                self.refresh_workspace_registry();
                self.invalidate_exam_pool(cx);
                self.active_nav = NavSection::Practice;
                self.select_workspace(&ws_id, Some(&bank_id), window, cx);
                window.push_notification(
                    Notification::success(format!("已生成题库「{name}」（共 {count} 题）")),
                    cx,
                );
            }
            SourcesEvent::QuestionsAppendedToBank {
                bank_id,
                added_count,
            } => {
                self.refresh_workspace_registry();
                self.invalidate_exam_pool(cx);
                if let Some(ws) = self.active_workspace.clone() {
                    if self
                        .active_bank
                        .as_ref()
                        .is_some_and(|b| b.meta.id == bank_id)
                        && let Ok(reloaded) = self.store.load_bank_in_workspace(&ws.id, &bank_id)
                    {
                        self.active_bank = Some(Arc::new(reloaded));
                        self.recompute_cached_stats();
                        self.push_workspace_and_bank_to_children(cx);
                    } else {
                        self.sync_workspace_banks_to_children(cx);
                    }
                }
                window.push_notification(
                    Notification::success(format!("已向题库追加 {added_count} 道新题")),
                    cx,
                );
                cx.notify();
            }
            SourcesEvent::OpenSettings => {
                self.navigate_to(NavSection::Settings, window, cx);
            }
        }
    }

    fn handle_assistant_event(
        &mut self,
        event: AssistantEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AssistantEvent::InspectCitation(cite) => {
                self.inspect_citation(cite, window, cx);
            }
            AssistantEvent::GenerateQuizFromReply { topic, context } => {
                let resolved_topic = if !topic.trim().is_empty() {
                    topic
                } else {
                    context.chars().take(80).collect()
                };
                self.navigate_to(NavSection::Notebook, window, cx);
                self.sources_view
                    .update(cx, |v, cx| v.open_generator_with_context(resolved_topic, cx));
                cx.notify();
            }
            AssistantEvent::OpenSettings => {
                self.navigate_to(NavSection::Settings, window, cx);
            }
        }
    }

    fn handle_source_inspector_event(
        &mut self,
        event: SourceInspectorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SourceInspectorEvent::AskAi(target) => {
                let prompt = match target.quote.as_deref().map(str::trim) {
                    Some(q) if !q.is_empty() => format!(
                        "请结合资料《{}》（{}）中的以下内容为我详细讲解：\n{}",
                        target.source_name, target.location, q
                    ),
                    _ => format!(
                        "请围绕资料《{}》（{}）中的内容为我详细讲解核心考点与易错点。",
                        target.source_name, target.location
                    ),
                };
                self.right_drawer = Some(RightDrawerTab::AiTutor);
                self.assistant_view.update(cx, |v, cx| {
                    v.send_prompt(prompt, cx);
                });
                cx.notify();
            }
            SourceInspectorEvent::GenerateQuiz(target) => {
                let topic = if target.location.trim().is_empty() {
                    target.source_name
                } else {
                    format!("{} · {}", target.source_name, target.location)
                };
                self.navigate_to(NavSection::Notebook, window, cx);
                self.sources_view
                    .update(cx, |v, cx| v.open_generator_with_context(topic, cx));
                cx.notify();
            }
            SourceInspectorEvent::RevealInFinder(path) => {
                cx.reveal_path(&path);
            }
        }
    }

    fn handle_settings_event(
        &mut self,
        event: SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::SettingsChanged(next) => {
                let next = *next;
                let theme_or_font_changed = self.settings.theme != next.theme
                    || (self.settings.practice.font_size - next.practice.font_size).abs() > 0.01;
                self.settings = next.clone();
                let _ = self.store.save_settings(&self.settings);

                if theme_or_font_changed {
                    apply_app_theme(&self.settings, window, cx);
                }

                self.practice_view.update(cx, |v, cx| {
                    v.set_preferences(
                        next.practice.auto_advance_on_correct,
                        next.practice.show_explanation_immediately,
                    );
                    cx.notify();
                });
                self.assistant_view.update(cx, |v, cx| {
                    v.set_config(next.ai.clone(), cx);
                    v.set_web_search_config(next.web_search.clone(), cx);
                    v.set_embedding_config(next.embedding.clone(), cx);
                });
                self.sources_view.update(cx, |v, cx| {
                    v.set_configs(next.ai, next.web_search, next.embedding, cx);
                });
                cx.notify();
            }
            SettingsEvent::RebuildWorkspaceEmbeddings => {
                self.sources_view
                    .update(cx, |v, cx| v.rebuild_embeddings(cx));
                window.push_notification(
                    Notification::info("已开始重建当前学科的语义向量索引…"),
                    cx,
                );
            }
            SettingsEvent::ExportBackup { include_secrets } => {
                let store = self.store.clone();
                let start_dir = self.store.root_dir().to_path_buf();
                let rx = cx.prompt_for_new_path(&start_dir, Some("checkpoint-backup.json"));
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = rx.await {
                        let res = cx
                            .background_spawn(async move {
                                store.export_backup_with_options(&path, include_secrets)
                            })
                            .await;
                        this.update_in(cx, |_, window, cx| match res {
                            Ok(()) => window.push_notification(
                                Notification::success(if include_secrets {
                                    "完整备份已导出（包含 API 密钥）"
                                } else {
                                    "完整备份已导出（已脱敏去除 API 密钥）"
                                }),
                                cx,
                            ),
                            Err(err) => window.push_notification(
                                Notification::error(format!("导出失败：{err}")),
                                cx,
                            ),
                        })
                        .ok();
                    }
                })
                .detach();
            }
            SettingsEvent::ImportBackup => {
                let store = self.store.clone();
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("选择 Checkpoint 备份 JSON 文件".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = rx.await
                        && let Some(path) = paths.into_iter().next()
                    {
                        let res = cx
                            .background_spawn(async move { store.import_backup(&path) })
                            .await;
                        this.update_in(cx, |view, window, cx| match res {
                            Ok(count) => {
                                view.settings = view.store.load_settings();
                                apply_app_theme(&view.settings, window, cx);
                                view.settings_view.update(cx, |s, cx| {
                                    s.sync_settings(view.settings.clone(), window, cx)
                                });
                                view.assistant_view.update(cx, |a, cx| {
                                    a.set_config(view.settings.ai.clone(), cx);
                                    a.set_web_search_config(view.settings.web_search.clone(), cx);
                                    a.set_embedding_config(view.settings.embedding.clone(), cx);
                                });
                                view.sources_view.update(cx, |s, cx| {
                                    s.set_configs(
                                        view.settings.ai.clone(),
                                        view.settings.web_search.clone(),
                                        view.settings.embedding.clone(),
                                        cx,
                                    );
                                });
                                view.refresh_workspace_registry();
                                view.invalidate_exam_pool(cx);
                                if let Some(first_ws) =
                                    view.workspaces.first().map(|w| w.id.clone())
                                {
                                    view.select_workspace(&first_ws, None, window, cx);
                                }
                                window.push_notification(
                                    Notification::success(format!("已从备份恢复 {count} 个题库")),
                                    cx,
                                );
                            }
                            Err(err) => window.push_notification(
                                Notification::error(format!("恢复备份失败：{err}")),
                                cx,
                            ),
                        })
                        .ok();
                    }
                })
                .detach();
            }
            SettingsEvent::ResetCurrentBankProgress => {
                let (Some(ws), Some(bank)) = (&self.active_workspace, &self.active_bank) else {
                    return;
                };
                self.request_reset_bank_progress(
                    ws.id.clone(),
                    bank.meta.id.clone(),
                    bank.meta.name.clone(),
                    window,
                    cx,
                );
            }
        }
    }

    pub(crate) fn navigate_to(
        &mut self,
        nav: NavSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_nav = nav;
        if !matches!(nav, NavSection::Practice | NavSection::MockExam)
            && self.right_drawer == Some(RightDrawerTab::AnswerSheet)
        {
            self.right_drawer = None;
        }
        match nav {
            NavSection::Practice => {
                self.practice_view.update(cx, |v, cx| v.show_quiz(cx));
                self.focus_practice(window, cx);
            }
            NavSection::MockExam => {
                if self.right_drawer == Some(RightDrawerTab::AnswerSheet) {
                    self.right_drawer = None;
                }
                self.practice_view.update(cx, |v, cx| v.show_exam_setup(cx));
                self.ensure_workspace_exam_pool_loaded(cx);
            }
            NavSection::Review => {
                // Default to DueToday if there are due items, or keep current review tab.
                let due_n = self
                    .cached_stats
                    .as_deref()
                    .map_or(0, |s| s.due_today_count);
                let wrong_n = self
                    .cached_stats
                    .as_deref()
                    .map_or(0, |s| s.wrong_book_count);
                if self.review_view.read(cx).tab() == ReviewTab::DueToday
                    && due_n == 0
                    && wrong_n > 0
                {
                    self.review_view
                        .update(cx, |v, cx| v.set_tab(ReviewTab::WrongBook, cx));
                }
            }
            NavSection::Notebook => {
                self.sync_sources_and_ai_workspace(cx);
            }
            NavSection::Settings => {}
        }
        cx.notify();
    }

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = match self.settings.theme {
            ThemePreference::System => {
                if cx.theme().is_dark() {
                    ThemePreference::Light
                } else {
                    ThemePreference::Dark
                }
            }
            ThemePreference::Light => ThemePreference::Dark,
            ThemePreference::Dark => ThemePreference::Light,
        };
        let _ = self.store.save_settings(&self.settings);
        apply_app_theme(&self.settings, window, cx);
        self.settings_view
            .update(cx, |v, cx| v.sync_settings(self.settings.clone(), window, cx));
        cx.notify();
    }

    // ---------- Action handlers ----------

    fn on_open_command_palette(
        &mut self,
        _: &OpenCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_palette(window, cx);
    }

    fn on_import_bank(&mut self, _: &ImportBank, window: &mut Window, cx: &mut Context<Self>) {
        self.open_import_bank_picker(None, window, cx);
    }

    fn on_import_sources(
        &mut self,
        _: &ImportSources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_import_sources_picker(None, window, cx);
    }

    fn on_new_workspace(&mut self, _: &NewWorkspace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_workspace_dialog(window, cx);
    }

    fn on_open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to(NavSection::Settings, window, cx);
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    fn on_toggle_answer_sheet(
        &mut self,
        _: &ToggleAnswerSheet,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.right_drawer = match self.right_drawer {
            Some(RightDrawerTab::AnswerSheet) => None,
            _ => Some(RightDrawerTab::AnswerSheet),
        };
        cx.notify();
    }

    fn on_toggle_ai_drawer(
        &mut self,
        _: &ToggleAiDrawer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.right_drawer = match self.right_drawer {
            Some(RightDrawerTab::AiTutor) => None,
            _ => Some(RightDrawerTab::AiTutor),
        };
        if self.right_drawer == Some(RightDrawerTab::AiTutor) {
            self.assistant_view
                .update(cx, |v, cx| v.focus_input(window, cx));
        }
        cx.notify();
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(window, cx);
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        self.set_font_size(self.settings.practice.font_size + 1.0, window, cx);
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        self.set_font_size(self.settings.practice.font_size - 1.0, window, cx);
    }

    fn on_reset_zoom(&mut self, _: &ResetZoom, window: &mut Window, cx: &mut Context<Self>) {
        self.set_font_size(DEFAULT_FONT_SIZE, window, cx);
    }

    fn on_show_shortcuts(
        &mut self,
        _: &ShowShortcuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_shortcuts_dialog(window, cx);
    }

    // ---------- Right 3-Tab Auxiliary Drawer ----------

    fn render_right_drawer(
        &mut self,
        tab: RightDrawerTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let header = h_flex()
            .w_full()
            .justify_between()
            .px_2p5()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("drawer-tab-sheet")
                            .ghost()
                            .small()
                            .selected(tab == RightDrawerTab::AnswerSheet)
                            .aria_selected(tab == RightDrawerTab::AnswerSheet)
                            .icon(LucideIcon::LayoutGrid)
                            .label("答题卡")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.right_drawer = Some(RightDrawerTab::AnswerSheet);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("drawer-tab-ai")
                            .ghost()
                            .small()
                            .selected(tab == RightDrawerTab::AiTutor)
                            .aria_selected(tab == RightDrawerTab::AiTutor)
                            .icon(LucideIcon::Sparkles)
                            .label("AI 助教")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.right_drawer = Some(RightDrawerTab::AiTutor);
                                this.assistant_view
                                    .update(cx, |v, cx| v.focus_input(window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("drawer-tab-source")
                            .ghost()
                            .small()
                            .selected(tab == RightDrawerTab::SourceInspector)
                            .aria_selected(tab == RightDrawerTab::SourceInspector)
                            .icon(CheckpointIcon::SourceHighlight)
                            .label("原文")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.right_drawer = Some(RightDrawerTab::SourceInspector);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Button::new("drawer-close")
                    .ghost()
                    .small()
                    .icon(LucideIcon::X)
                    .accessibility_label("收起右侧面板")
                    .tooltip("收起面板")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.right_drawer = None;
                        cx.notify();
                    })),
            );

        let body = match tab {
            RightDrawerTab::AnswerSheet => {
                render_answer_sheet_panel(&self.practice_view, window, cx).into_any_element()
            }
            RightDrawerTab::AiTutor => self.assistant_view.clone().into_any_element(),
            RightDrawerTab::SourceInspector => self.source_inspector.clone().into_any_element(),
        };

        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().background)
            .border_l_1()
            .border_color(cx.theme().border)
            .child(header)
            .child(div().flex_1().min_h_0().w_full().child(body))
    }

    fn persist_split_widths(
        &mut self,
        state: &Entity<ResizableState>,
        rem_px: f32,
        cx: &mut Context<Self>,
    ) {
        let sizes = state.read(cx).sizes();
        if sizes.len() != 3 {
            return;
        }
        let sidebar_min = SIDEBAR_MIN_REM * rem_px;
        let sidebar_max = SIDEBAR_MAX_REM * rem_px;
        let drawer_min = DRAWER_MIN_REM * rem_px;
        let drawer_max = DRAWER_MAX_REM * rem_px;
        let scale = (rem_px / DEFAULT_FONT_SIZE).max(0.5);

        let mut changed = false;
        if self.sidebar_visible {
            let raw = f32::from(sizes[0]).clamp(sidebar_min, sidebar_max) / scale;
            let clamped = raw.clamp(SIDEBAR_MIN_REM * DEFAULT_FONT_SIZE, SIDEBAR_MAX_REM * DEFAULT_FONT_SIZE);
            if (self.settings.layout.sidebar_width - clamped).abs() >= 2.0 {
                self.settings.layout.sidebar_width = clamped;
                changed = true;
            }
        }
        if self.right_drawer.is_some() {
            let raw = f32::from(sizes[2]).clamp(drawer_min, drawer_max) / scale;
            let clamped = raw.clamp(DRAWER_MIN_REM * DEFAULT_FONT_SIZE, DRAWER_MAX_REM * DEFAULT_FONT_SIZE);
            if (self.settings.layout.right_drawer_width - clamped).abs() >= 2.0 {
                self.settings.layout.right_drawer_width = clamped;
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_settings(&self.settings);
        }
    }
}

fn apply_app_theme(settings: &AppSettings, window: &mut Window, cx: &mut App) {
    let font_size = settings.practice.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    apply_checkpoint_theme_preference(settings.theme, font_size, window, cx);
    Theme::update(cx, |theme| {
        theme.notification.margins.bottom = px(font_size * 4.2);
    });
}

impl Render for CheckpointApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = CheckpointThemeTokens::global(cx);
        let rem_px = f32::from(window.rem_size()).max(12.0);
        let zoom_scale = (rem_px / DEFAULT_FONT_SIZE).clamp(0.8, 1.6);

        let context_title = match (&self.active_workspace, &self.active_bank) {
            (Some(ws), Some(b)) => format!("{} / {}", ws.name, b.meta.name),
            (Some(ws), None) => ws.name.clone(),
            _ => "Checkpoint".to_string(),
        };

        // ZERO compute_bank_stats calls in render(): read cached_stats directly!
        let status_left = if let Some(stats) = self.cached_stats.as_deref() {
            let ws_name = self
                .active_workspace
                .as_ref()
                .map_or("", |w| w.name.as_str());
            if stats.due_today_count > 0 {
                format!(
                    "{ws_name} · 已刷 {}/{}（{:.0}%）· 待复习 {} · 错题 {}",
                    stats.attempted_questions,
                    stats.total_questions,
                    stats.coverage_rate() * 100.0,
                    stats.due_today_count,
                    stats.wrong_book_count
                )
            } else {
                format!(
                    "{ws_name} · 已刷 {}/{}（{:.0}%）· 错题 {}",
                    stats.attempted_questions,
                    stats.total_questions,
                    stats.coverage_rate() * 100.0,
                    stats.wrong_book_count
                )
            }
        } else if let Some(ws) = &self.active_workspace {
            format!("{} · 尚未导入题库", ws.name)
        } else {
            "未选择学科 · 拖入 JSON 题库或学习资料即可开始".to_string()
        };

        // Quiet Apple-HIG TitleBar with generous center drag region (NEVER tb-search!)
        let title_bar = TitleBar::new().child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .pr_3()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("tb-toggle-sidebar")
                                .ghost()
                                .small()
                                .icon(LucideIcon::PanelLeft)
                                .accessibility_label(if self.sidebar_visible {
                                    "收起左侧边栏"
                                } else {
                                    "展开左侧边栏"
                                })
                                .tooltip("切换侧边栏 (⌘\\)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar_visible = !this.sidebar_visible;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Icon::new(CheckpointIcon::BrandMark)
                                .small()
                                .text_color(tokens.cobalt_text),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(context_title),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("tb-command-palette")
                                .ghost()
                                .small()
                                .icon(LucideIcon::Search)
                                .label("⌘K")
                                .accessibility_label("打开全局命令面板")
                                .tooltip("命令面板与全局搜索 (⌘K)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_command_palette(window, cx);
                                })),
                        )
                        .child(
                            Button::new("tb-import")
                                .ghost()
                                .small()
                                .icon(LucideIcon::Upload)
                                .label("导入")
                                .tooltip("导入 JSON 题库到当前学科 (⌘O)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_import_bank_picker(None, window, cx);
                                })),
                        )
                        .child(
                            Button::new("tb-theme")
                                .ghost()
                                .small()
                                .icon(if cx.theme().is_dark() {
                                    LucideIcon::Sun
                                } else {
                                    LucideIcon::Moon
                                })
                                .accessibility_label(if cx.theme().is_dark() {
                                    "切换为浅色主题"
                                } else {
                                    "切换为深色主题"
                                })
                                .tooltip("切换浅色 / 深色主题")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_theme(window, cx);
                                })),
                        )
                        .child(
                            Button::new("tb-drawer")
                                .ghost()
                                .small()
                                .selected(self.right_drawer.is_some())
                                .aria_selected(self.right_drawer.is_some())
                                .icon(LucideIcon::PanelRight)
                                .accessibility_label(if self.right_drawer.is_some() {
                                    "收起右侧面板"
                                } else {
                                    "打开右侧面板"
                                })
                                .tooltip("切换右侧面板（答题卡 / AI 助教 / 原文）")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.right_drawer = if this.right_drawer.is_some() {
                                        None
                                    } else if matches!(
                                        this.active_nav,
                                        NavSection::Practice | NavSection::MockExam
                                    ) {
                                        Some(RightDrawerTab::AnswerSheet)
                                    } else {
                                        Some(RightDrawerTab::AiTutor)
                                    };
                                    cx.notify();
                                })),
                        ),
                ),
        );

        let main_content = match self.active_nav {
            NavSection::Practice | NavSection::MockExam => {
                self.practice_view.clone().into_any_element()
            }
            NavSection::Review => self.review_view.clone().into_any_element(),
            NavSection::Notebook => self.sources_view.clone().into_any_element(),
            NavSection::Settings => self.settings_view.clone().into_any_element(),
        };

        let sidebar_min = SIDEBAR_MIN_REM * rem_px;
        let sidebar_max = SIDEBAR_MAX_REM * rem_px;
        let sidebar_w = (self.settings.layout.sidebar_width * zoom_scale)
            .clamp(sidebar_min, sidebar_max);

        let drawer_min = DRAWER_MIN_REM * rem_px;
        let drawer_max = DRAWER_MAX_REM * rem_px;
        let drawer_w = (self.settings.layout.right_drawer_width * zoom_scale)
            .clamp(drawer_min, drawer_max);

        let sidebar_el = if self.sidebar_visible {
            self.render_sidebar(window, cx).into_any_element()
        } else {
            div().into_any_element()
        };
        let drawer_el = match self.right_drawer {
            Some(tab) => self.render_right_drawer(tab, window, cx).into_any_element(),
            None => div().into_any_element(),
        };

        let app_for_resize = cx.entity().downgrade();
        let split = h_resizable("main-workspace")
            .with_state(&self.resizable_state)
            .on_resize(move |state, window, cx| {
                let rem = f32::from(window.rem_size()).max(12.0);
                let _ = app_for_resize.update(cx, |this, cx| {
                    this.persist_split_widths(state, rem, cx);
                });
            })
            .child(
                resizable_panel()
                    .visible(self.sidebar_visible)
                    .size(px(sidebar_w))
                    .size_range(px(sidebar_min)..px(sidebar_max))
                    .child(sidebar_el),
            )
            .child(resizable_panel().child(main_content))
            .child(
                resizable_panel()
                    .visible(self.right_drawer.is_some())
                    .size(px(drawer_w))
                    .size_range(px(drawer_min)..px(drawer_max))
                    .child(drawer_el),
            );

        let status_bar = StatusBar::new().left(status_left);
        let drop_border = tokens.drop_zone_border;
        let drop_bg = tokens.drop_zone_bg;

        v_flex()
            .id("checkpoint-app-root")
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .key_context(APP_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .can_drop(|payload, _, _| payload.is::<ExternalPaths>())
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(drop_border).bg(drop_bg)
            })
            .on_drop::<ExternalPaths>(cx.listener(|this, paths, window, cx| {
                this.handle_dropped_paths(paths, window, cx);
            }))
            .on_action(cx.listener(Self::on_open_command_palette))
            .on_action(cx.listener(Self::on_import_bank))
            .on_action(cx.listener(Self::on_import_sources))
            .on_action(cx.listener(Self::on_new_workspace))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_answer_sheet))
            .on_action(cx.listener(Self::on_toggle_ai_drawer))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_reset_zoom))
            .on_action(cx.listener(Self::on_show_shortcuts))
            .child(title_bar)
            .child(div().flex_1().min_h_0().w_full().child(split))
            .child(status_bar)
    }
}
