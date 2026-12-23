use checkpoint_ai::{test_connection, test_embedding_connection};
use checkpoint_core::{AppSettings, ThemePreference, WebSearchProvider};
use checkpoint_ui::CANVAS_MAX_W_REM;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    form::{Field, Form},
    h_flex,
    input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState},
    kbd::Kbd,
    scroll::ScrollableElement as _,
    switch::Switch,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use std::path::PathBuf;
use std::time::Duration;

pub const MIN_FONT_SIZE: f32 = 13.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_FONT_SIZE: f32 = 16.0;
const INPUT_DEBOUNCE_MS: u64 = 400;

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    SettingsChanged(Box<AppSettings>),
    RebuildWorkspaceEmbeddings,
    ExportBackup { include_secrets: bool },
    ImportBackup,
    ResetCurrentBankProgress,
}

#[derive(Debug, Clone)]
enum ConnectionTestState {
    Idle,
    Testing,
    Success(String),
    Failed(String),
}

pub struct SettingsView {
    settings: AppSettings,
    data_dir: PathBuf,
    base_url_input: Entity<InputState>,
    api_key_input: Entity<InputState>,
    model_input: Entity<InputState>,
    system_prompt_input: Entity<TextareaState>,
    emb_base_url_input: Entity<InputState>,
    emb_api_key_input: Entity<InputState>,
    emb_model_input: Entity<InputState>,
    web_key_input: Entity<InputState>,
    web_url_input: Entity<InputState>,
    test_state: ConnectionTestState,
    emb_test_state: ConnectionTestState,
    export_include_secrets: bool,
    syncing_inputs: bool,
    pending_text_changes: bool,
    _debounce_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        settings: AppSettings,
        data_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(settings.ai.base_url.clone())
        });
        let api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sk-...")
                .default_value(settings.ai.api_key.clone())
        });
        let model_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("gpt-4o-mini / deepseek-chat / qwen2.5")
                .default_value(settings.ai.model.clone())
        });
        let system_prompt_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder("自定义 AI 助教角色提示词…")
                .default_value(settings.ai.system_prompt.clone())
        });
        let emb_base_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1 或 http://127.0.0.1:11434/v1")
                .default_value(settings.embedding.base_url.clone())
        });
        let emb_api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sk-...（本地 Ollama 可留空）")
                .default_value(settings.embedding.api_key.clone())
        });
        let emb_model_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("text-embedding-3-small / bge-m3 / nomic-embed-text")
                .default_value(settings.embedding.model.clone())
        });
        let web_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Tavily / Brave API Key（SearXNG 可留空）")
                .default_value(settings.web_search.api_key.clone())
        });
        let web_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("可选自定义端点，例如 http://127.0.0.1:8080")
                .default_value(settings.web_search.base_url.clone())
        });

        let mut subs = Vec::new();
        subs.push(
            cx.subscribe_in(&base_url_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.ai.base_url == next {
                    return;
                }
                this.settings.ai.base_url = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&api_key_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.ai.api_key == next {
                    return;
                }
                this.settings.ai.api_key = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&model_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.ai.model == next {
                    return;
                }
                this.settings.ai.model = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&system_prompt_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.ai.system_prompt == next {
                    return;
                }
                this.settings.ai.system_prompt = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&emb_base_url_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.embedding.base_url == next {
                    return;
                }
                this.settings.embedding.base_url = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&emb_api_key_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.embedding.api_key == next {
                    return;
                }
                this.settings.embedding.api_key = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&emb_model_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.embedding.model == next {
                    return;
                }
                this.settings.embedding.model = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&web_key_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.web_search.api_key == next {
                    return;
                }
                this.settings.web_search.api_key = next;
                this.schedule_debounced_emit(cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&web_url_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) || this.syncing_inputs {
                    return;
                }
                let next = state.read(cx).value().to_string();
                if this.settings.web_search.base_url == next {
                    return;
                }
                this.settings.web_search.base_url = next;
                this.schedule_debounced_emit(cx);
            }),
        );

        Self {
            settings,
            data_dir,
            base_url_input,
            api_key_input,
            model_input,
            system_prompt_input,
            emb_base_url_input,
            emb_api_key_input,
            emb_model_input,
            web_key_input,
            web_url_input,
            test_state: ConnectionTestState::Idle,
            emb_test_state: ConnectionTestState::Idle,
            export_include_secrets: false,
            syncing_inputs: false,
            pending_text_changes: false,
            _debounce_task: None,
            _subscriptions: subs,
        }
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    fn sync_input_if_changed(
        input: &Entity<InputState>,
        expected: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if input.read(cx).value().as_ref() != expected {
            let value = expected.to_string();
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    fn sync_textarea_if_changed(
        input: &Entity<TextareaState>,
        expected: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if input.read(cx).value().as_ref() != expected {
            let value = expected.to_string();
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    pub fn sync_settings(
        &mut self,
        settings: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._debounce_task = None;
        self.pending_text_changes = false;
        self.settings = settings.clone();
        self.syncing_inputs = true;

        Self::sync_input_if_changed(&self.base_url_input, &settings.ai.base_url, window, cx);
        Self::sync_input_if_changed(&self.api_key_input, &settings.ai.api_key, window, cx);
        Self::sync_input_if_changed(&self.model_input, &settings.ai.model, window, cx);
        Self::sync_textarea_if_changed(
            &self.system_prompt_input,
            &settings.ai.system_prompt,
            window,
            cx,
        );
        Self::sync_input_if_changed(
            &self.emb_base_url_input,
            &settings.embedding.base_url,
            window,
            cx,
        );
        Self::sync_input_if_changed(
            &self.emb_api_key_input,
            &settings.embedding.api_key,
            window,
            cx,
        );
        Self::sync_input_if_changed(&self.emb_model_input, &settings.embedding.model, window, cx);
        Self::sync_input_if_changed(
            &self.web_key_input,
            &settings.web_search.api_key,
            window,
            cx,
        );
        Self::sync_input_if_changed(
            &self.web_url_input,
            &settings.web_search.base_url,
            window,
            cx,
        );

        self.syncing_inputs = false;
        cx.notify();
    }

    fn apply_preset(
        &mut self,
        base_url: &str,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.ai.base_url = base_url.to_string();
        self.settings.ai.model = model.to_string();
        self.syncing_inputs = true;
        Self::sync_input_if_changed(&self.base_url_input, base_url, window, cx);
        Self::sync_input_if_changed(&self.model_input, model, window, cx);
        self.syncing_inputs = false;
        self.test_state = ConnectionTestState::Idle;
        self.emit_changed_immediate(cx);
    }

    fn apply_embedding_preset(
        &mut self,
        base_url: &str,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.embedding.enabled = true;
        self.settings.embedding.model = model.to_string();

        let chat_base = self.settings.ai.base_url.trim().trim_end_matches('/');
        let preset_base = base_url.trim().trim_end_matches('/');
        let reuse_chat = chat_base.eq_ignore_ascii_case(preset_base);
        self.settings.embedding.use_chat_endpoint = reuse_chat;
        if !reuse_chat {
            self.settings.embedding.base_url = base_url.to_string();
        }

        self.syncing_inputs = true;
        Self::sync_input_if_changed(&self.emb_model_input, model, window, cx);
        if !reuse_chat {
            Self::sync_input_if_changed(&self.emb_base_url_input, base_url, window, cx);
        }
        self.syncing_inputs = false;
        self.emb_test_state = ConnectionTestState::Idle;
        self.emit_changed_immediate(cx);
    }

    fn set_font_size(&mut self, next: f32, cx: &mut Context<Self>) {
        self.settings.practice.font_size = next.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.emit_changed_immediate(cx);
    }

    fn schedule_debounced_emit(&mut self, cx: &mut Context<Self>) {
        self.pending_text_changes = true;
        self._debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(INPUT_DEBOUNCE_MS))
                .await;
            this.update(cx, |view, cx| {
                if view.pending_text_changes {
                    view.pending_text_changes = false;
                    view.emit_settings_changed(cx);
                }
            })
            .ok();
        }));
    }

    fn emit_changed_immediate(&mut self, cx: &mut Context<Self>) {
        self._debounce_task = None;
        self.pending_text_changes = false;
        self.emit_settings_changed(cx);
    }

    fn flush_pending_changes(&mut self, cx: &mut Context<Self>) {
        if self.pending_text_changes {
            self.emit_changed_immediate(cx);
        }
    }

    fn emit_settings_changed(&self, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::SettingsChanged(Box::new(
            self.settings.clone(),
        )));
        cx.notify();
    }

    fn run_connection_test(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_changes(cx);
        let cfg = self.settings.ai.clone();
        self.test_state = ConnectionTestState::Testing;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { test_connection(&cfg) })
                .await;
            this.update(cx, |view, cx| {
                view.test_state = match res {
                    Ok(reply) => ConnectionTestState::Success(reply),
                    Err(err) => ConnectionTestState::Failed(err.to_string()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_embedding_test(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_changes(cx);
        let emb_cfg = self.settings.embedding.clone();
        let ai_cfg = self.settings.ai.clone();
        self.emb_test_state = ConnectionTestState::Testing;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { test_embedding_connection(&emb_cfg, &ai_cfg) })
                .await;
            this.update(cx, |view, cx| {
                view.emb_test_state = match res {
                    Ok(dim) => ConnectionTestState::Success(format!("{dim} 维")),
                    Err(err) => ConnectionTestState::Failed(err.to_string()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn section_heading(title: &'static str, cx: &Context<SettingsView>) -> impl IntoElement {
    div()
        .text_base()
        .font_semibold()
        .text_color(cx.theme().foreground)
        .child(title)
}

fn setting_row(
    title: &'static str,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &Context<SettingsView>,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .justify_between()
        .gap_6()
        .py_2()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(description.into()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_testing = matches!(self.test_state, ConnectionTestState::Testing);
        let is_emb_testing = matches!(self.emb_test_state, ConnectionTestState::Testing);
        let streak = self.settings.practice.wrong_book_mastery_streak;
        let font_size = self.settings.practice.font_size;
        let emb_enabled = self.settings.embedding.enabled;
        let emb_use_chat = self.settings.embedding.use_chat_endpoint;
        let effective_emb_url = self
            .settings
            .embedding
            .effective_embeddings_url(&self.settings.ai);

        let test_badge = match &self.test_state {
            ConnectionTestState::Idle => None,
            ConnectionTestState::Testing => {
                Some(Tag::secondary().rounded_full().child("正在测试…"))
            }
            ConnectionTestState::Success(msg) => Some(
                Tag::success()
                    .rounded_full()
                    .child(format!("连接成功：{msg}")),
            ),
            ConnectionTestState::Failed(err) => {
                Some(Tag::danger().rounded_full().child(err.clone()))
            }
        };

        let emb_test_badge = match &self.emb_test_state {
            ConnectionTestState::Idle => None,
            ConnectionTestState::Testing => {
                Some(Tag::secondary().rounded_full().child("正在测试…"))
            }
            ConnectionTestState::Success(dim) => Some(
                Tag::success()
                    .rounded_full()
                    .child(format!("连接成功 · {dim}")),
            ),
            ConnectionTestState::Failed(err) => {
                Some(Tag::danger().rounded_full().child(err.clone()))
            }
        };

        let shortcuts: &[(&str, &str)] = &[
            ("A–F / 1–6", "选择对应选项（多选为勾选 / 取消）"),
            ("Enter", "多选提交答案，或进入下一题"),
            ("← / →", "切换上一题 / 下一题"),
            ("S", "收藏 / 取消收藏当前题目"),
            ("M", "标记 / 取消标记待复查"),
            ("⌘K", "打开全局命令面板（搜题 / 搜资料 / 切模式）"),
            ("⌘O", "导入题库文件"),
            ("⌘⇧O", "导入学习资料"),
            ("⌘⇧N", "新建学科工作区"),
            ("⌘\\", "展开 / 收起左侧边栏"),
            ("⌘J", "展开 / 收起答题卡"),
            ("⌘I / ⌘⇧I", "向 AI 提问 / 切换 AI 助教面板"),
            ("⌘+ / ⌘- / ⌘0", "放大 / 缩小 / 重置阅读字号"),
            ("⌘,", "打开设置"),
            ("⌘/", "查看快捷键速查弹窗"),
        ];

        let mut shortcut_rows = v_flex().w_full();
        for (keys, desc) in shortcuts {
            shortcut_rows = shortcut_rows.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .py_2()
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

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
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
                            .max_w(rems(CANVAS_MAX_W_REM))
                            .gap_8()
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child("设置"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("所有更改会自动保存到本地配置文件。"),
                                    ),
                            )
                            // Section 1: Appearance & readability
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_3()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(section_heading("外观与阅读体验", cx))
                                    .child(setting_row(
                                        "界面主题",
                                        "支持跟随系统、浅色与深色模式，也可在顶部工具栏随时切换",
                                        h_flex()
                                            .gap_2()
                                            .flex_wrap()
                                            .child(
                                                Button::new("theme-system")
                                                    .small()
                                                    .outline()
                                                    .icon(LucideIcon::Monitor)
                                                    .label("跟随系统")
                                                    .selected(
                                                        self.settings.theme
                                                            == ThemePreference::System,
                                                    )
                                                    .aria_selected(
                                                        self.settings.theme
                                                            == ThemePreference::System,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.theme =
                                                            ThemePreference::System;
                                                        this.emit_changed_immediate(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("theme-light")
                                                    .small()
                                                    .outline()
                                                    .icon(LucideIcon::Sun)
                                                    .label("浅色")
                                                    .selected(
                                                        self.settings.theme
                                                            == ThemePreference::Light,
                                                    )
                                                    .aria_selected(
                                                        self.settings.theme
                                                            == ThemePreference::Light,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.theme =
                                                            ThemePreference::Light;
                                                        this.emit_changed_immediate(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("theme-dark")
                                                    .small()
                                                    .outline()
                                                    .icon(LucideIcon::Moon)
                                                    .label("深色")
                                                    .selected(
                                                        self.settings.theme
                                                            == ThemePreference::Dark,
                                                    )
                                                    .aria_selected(
                                                        self.settings.theme
                                                            == ThemePreference::Dark,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.theme = ThemePreference::Dark;
                                                        this.emit_changed_immediate(cx);
                                                    })),
                                            ),
                                        cx,
                                    ))
                                    .child(setting_row(
                                        "基准字号（整体缩放）",
                                        "同步按比例缩放题干、选项、间距与控件（⌘+ / ⌘- / ⌘0）",
                                        h_flex()
                                            .gap_1p5()
                                            .flex_wrap()
                                            .child(
                                                Button::new("font-dec")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::Minus)
                                                    .accessibility_label("缩小字号")
                                                    .tooltip("缩小字号 (⌘-)")
                                                    .disabled(font_size <= MIN_FONT_SIZE)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_font_size(
                                                            this.settings.practice.font_size - 1.0,
                                                            cx,
                                                        );
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .w(rems(3.75))
                                                    .text_center()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .child(format!("{font_size:.0} pt")),
                                            )
                                            .child(
                                                Button::new("font-inc")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::Plus)
                                                    .accessibility_label("放大字号")
                                                    .tooltip("放大字号 (⌘+)")
                                                    .disabled(font_size >= MAX_FONT_SIZE)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_font_size(
                                                            this.settings.practice.font_size + 1.0,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                        cx,
                                    ))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .flex_wrap()
                                            .children(
                                                [
                                                    (14.0f32, "紧凑 14"),
                                                    (16.0, "标准 16"),
                                                    (18.0, "舒适 18"),
                                                    (20.0, "大字 20"),
                                                ]
                                                .into_iter()
                                                .map(|(val, label)| {
                                                    let active = (font_size - val).abs() < 0.5;
                                                    Button::new(SharedString::from(format!(
                                                        "font-preset-{}",
                                                        val as u32
                                                    )))
                                                    .small()
                                                    .outline()
                                                    .selected(active)
                                                    .aria_selected(active)
                                                    .label(label)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_font_size(val, cx);
                                                    }))
                                                }),
                                            ),
                                    ),
                            )
                            // Section 2: Practice behavior
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_3()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(section_heading("刷题偏好", cx))
                                    .child(setting_row(
                                        "立即显示参考解析",
                                        "关闭后仅在提交时给出对错提示，方便二刷时保持专注",
                                        Switch::new("sw-show-explain")
                                            .checked(
                                                self.settings
                                                    .practice
                                                    .show_explanation_immediately,
                                            )
                                            .tooltip("切换立即显示解析")
                                            .on_change(cx.listener(|this, val, _, cx| {
                                                this.settings
                                                    .practice
                                                    .show_explanation_immediately = *val;
                                                this.emit_changed_immediate(cx);
                                            })),
                                        cx,
                                    ))
                                    .child(setting_row(
                                        "答对后自动跳到下一题",
                                        "关闭时停留在当前题，方便对照解析与追问 AI",
                                        Switch::new("sw-auto-next")
                                            .checked(
                                                self.settings
                                                    .practice
                                                    .auto_advance_on_correct,
                                            )
                                            .tooltip("切换答对后自动跳题")
                                            .on_change(cx.listener(|this, val, _, cx| {
                                                this.settings
                                                    .practice
                                                    .auto_advance_on_correct = *val;
                                                this.emit_changed_immediate(cx);
                                            })),
                                        cx,
                                    ))
                                    .child(setting_row(
                                        "错题自动移出阈值",
                                        "连续答对达到该次数后自动移出错题本（0 表示仅手动移出）",
                                        h_flex()
                                            .gap_1p5()
                                            .children([0u32, 1, 2, 3].into_iter().map(|n| {
                                                let label = if n == 0 {
                                                    "手动".to_string()
                                                } else {
                                                    format!("{n} 次")
                                                };
                                                Button::new(SharedString::from(format!(
                                                    "streak-{n}"
                                                )))
                                                .small()
                                                .outline()
                                                .selected(streak == n)
                                                .aria_selected(streak == n)
                                                .label(label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings
                                                        .practice
                                                        .wrong_book_mastery_streak = n;
                                                    this.emit_changed_immediate(cx);
                                                }))
                                            })),
                                        cx,
                                    )),
                            )
                            // Section 3: AI Provider
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_4()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(section_heading("AI 助教（OpenAI 兼容接口）", cx))
                                            .child(
                                                h_flex()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("preset-openai")
                                                            .ghost()
                                                            .small()
                                                            .label("OpenAI")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_preset(
                                                                        "https://api.openai.com/v1",
                                                                        "gpt-4o-mini",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("preset-deepseek")
                                                            .ghost()
                                                            .small()
                                                            .label("DeepSeek")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_preset(
                                                                        "https://api.deepseek.com/v1",
                                                                        "deepseek-chat",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("preset-ollama")
                                                            .ghost()
                                                            .small()
                                                            .label("本地 Ollama")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_preset(
                                                                        "http://127.0.0.1:11434/v1",
                                                                        "qwen2.5:7b",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        Form::new()
                                            .child(
                                                Field::new()
                                                    .label("接口地址（Base URL）")
                                                    .description(
                                                        "例如 https://api.openai.com/v1 或兼容网关地址",
                                                    )
                                                    .child(
                                                        Input::new(&self.base_url_input)
                                                            .aria_label("AI 接口地址"),
                                                    ),
                                            )
                                            .child(
                                                Field::new()
                                                    .label("API Key")
                                                    .description(
                                                        "仅保存在本机配置文件中；使用本地 Ollama 时可留空",
                                                    )
                                                    .child(
                                                        Input::new(&self.api_key_input)
                                                            .aria_label("API Key")
                                                            .content_type(
                                                                InputContentType::Password,
                                                            )
                                                            .mask_toggle(),
                                                    ),
                                            )
                                            .child(
                                                Field::new()
                                                    .label("模型名称")
                                                    .child(
                                                        Input::new(&self.model_input)
                                                            .aria_label("模型名称"),
                                                    ),
                                            )
                                            .child(
                                                Field::new()
                                                    .label("系统提示词")
                                                    .description("指导 AI 助教如何讲解考点与辨析易混选项")
                                                    .child(
                                                        Textarea::new(&self.system_prompt_input)
                                                            .aria_label("系统提示词"),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_3()
                                            .flex_wrap()
                                            .child(
                                                Button::new("btn-test-ai")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::Zap)
                                                    .label("测试连接")
                                                    .loading(is_testing)
                                                    .disabled(is_testing)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_connection_test(cx);
                                                    })),
                                            )
                                            .when_some(test_badge, |this, badge| this.child(badge)),
                                    ),
                            )
                            // Section 3.2: Embedding Semantic Retrieval
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_4()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(section_heading("Embedding 语义检索", cx))
                                            .child(
                                                h_flex()
                                                    .gap_1()
                                                    .flex_wrap()
                                                    .child(
                                                        Button::new("emb-preset-openai")
                                                            .ghost()
                                                            .small()
                                                            .label("OpenAI text-embedding-3-small")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_embedding_preset(
                                                                        "https://api.openai.com/v1",
                                                                        "text-embedding-3-small",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("emb-preset-ollama-bge")
                                                            .ghost()
                                                            .small()
                                                            .label("Ollama bge-m3")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_embedding_preset(
                                                                        "http://127.0.0.1:11434/v1",
                                                                        "bge-m3",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("emb-preset-ollama-nomic")
                                                            .ghost()
                                                            .small()
                                                            .label("Ollama nomic-embed-text")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.apply_embedding_preset(
                                                                        "http://127.0.0.1:11434/v1",
                                                                        "nomic-embed-text",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(setting_row(
                                        "启用语义 Embedding 检索",
                                        "开启后与本地 BM25 融合为 RRF 混合检索；关闭时 100% 离线使用本地全文检索",
                                        Switch::new("sw-emb-enabled")
                                            .checked(emb_enabled)
                                            .tooltip("切换启用语义检索")
                                            .on_change(cx.listener(|this, val, _, cx| {
                                                this.settings.embedding.enabled = *val;
                                                this.emit_changed_immediate(cx);
                                            })),
                                        cx,
                                    ))
                                    .when(emb_enabled, |sec| {
                                        let reuse_desc = if emb_use_chat
                                            && !effective_emb_url.is_empty()
                                        {
                                            format!("将自动复用上方 AI 接口与密钥（{effective_emb_url}）")
                                        } else {
                                            "开启后直接复用主 AI 助教的接口地址与 API Key".to_string()
                                        };
                                        sec.child(setting_row(
                                            "复用主 AI 接口与密钥",
                                            reuse_desc,
                                            Switch::new("sw-emb-reuse")
                                                .checked(emb_use_chat)
                                                .tooltip("切换复用主 AI 接口")
                                                .on_change(cx.listener(|this, val, _, cx| {
                                                    this.settings.embedding.use_chat_endpoint =
                                                        *val;
                                                    this.emb_test_state =
                                                        ConnectionTestState::Idle;
                                                    this.emit_changed_immediate(cx);
                                                })),
                                            cx,
                                        ))
                                        .child(
                                            Form::new()
                                                .child(
                                                    Field::new()
                                                        .label("Embedding 模型名称")
                                                        .description(
                                                            "例如 text-embedding-3-small、bge-m3 或 nomic-embed-text",
                                                        )
                                                        .child(
                                                            Input::new(&self.emb_model_input)
                                                                .aria_label("Embedding 模型名称"),
                                                        ),
                                                )
                                                .when(!emb_use_chat, |form| {
                                                    form.child(
                                                        Field::new()
                                                            .label("Embedding 接口地址（Base URL）")
                                                            .description(
                                                                "填写 OpenAI 兼容 /embeddings 网关或本地 Ollama 地址",
                                                            )
                                                            .child(
                                                                Input::new(
                                                                    &self.emb_base_url_input,
                                                                )
                                                                .aria_label("Embedding 接口地址"),
                                                            ),
                                                    )
                                                    .child(
                                                        Field::new()
                                                            .label("Embedding API Key")
                                                            .description(
                                                                "仅保存在本机配置文件中；使用本地 Ollama 时可留空",
                                                            )
                                                            .child(
                                                                Input::new(&self.emb_api_key_input)
                                                                    .aria_label("Embedding API Key")
                                                                    .content_type(
                                                                        InputContentType::Password,
                                                                    )
                                                                    .mask_toggle(),
                                                            ),
                                                    )
                                                }),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .flex_wrap()
                                                .child(
                                                    Button::new("btn-test-emb")
                                                        .outline()
                                                        .small()
                                                        .icon(LucideIcon::Zap)
                                                        .label("测试 Embedding 连接")
                                                        .loading(is_emb_testing)
                                                        .disabled(is_emb_testing)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.run_embedding_test(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("btn-rebuild-embeddings")
                                                        .outline()
                                                        .small()
                                                        .icon(LucideIcon::RefreshCw)
                                                        .label("重建当前学科向量索引")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.flush_pending_changes(cx);
                                                            cx.emit(
                                                                SettingsEvent::RebuildWorkspaceEmbeddings,
                                                            );
                                                        })),
                                                )
                                                .when_some(emb_test_badge, |this, badge| {
                                                    this.child(badge)
                                                }),
                                        )
                                    }),
                            )
                            // Section 3.5: Web Search (Tavily / Brave / SearXNG)
                            .child({
                                let provider = self.settings.web_search.provider;
                                let max_results = self.settings.web_search.max_results;
                                let url_desc = match provider {
                                    WebSearchProvider::Searxng => {
                                        "填写自托管 SearXNG 实例地址，例如 http://127.0.0.1:8080"
                                    }
                                    WebSearchProvider::Tavily => {
                                        "可留空使用默认 https://api.tavily.com/search"
                                    }
                                    WebSearchProvider::Brave => {
                                        "可留空使用默认 https://api.search.brave.com/res/v1/web/search"
                                    }
                                    WebSearchProvider::Disabled => {
                                        "启用后，AI 助教与 AI 出题可按需调用官方搜索 API 获取最新资料"
                                    }
                                };

                                v_flex()
                                    .w_full()
                                    .gap_4()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(section_heading(
                                        "联网搜索（Tavily / Brave / SearXNG）",
                                        cx,
                                    ))
                                    .child(setting_row(
                                        "搜索服务商",
                                        "可随时切换；所有 Key 仅保存在本机配置文件中",
                                        h_flex()
                                            .gap_1p5()
                                            .flex_wrap()
                                            .children(
                                                [
                                                    WebSearchProvider::Disabled,
                                                    WebSearchProvider::Tavily,
                                                    WebSearchProvider::Brave,
                                                    WebSearchProvider::Searxng,
                                                ]
                                                .into_iter()
                                                .map(|p| {
                                                    let active = provider == p;
                                                    Button::new(SharedString::from(format!(
                                                        "web-prov-{:?}",
                                                        p
                                                    )))
                                                    .small()
                                                    .outline()
                                                    .selected(active)
                                                    .aria_selected(active)
                                                    .label(p.label())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.settings.web_search.provider = p;
                                                        this.emit_changed_immediate(cx);
                                                    }))
                                                }),
                                            ),
                                        cx,
                                    ))
                                    .when(provider != WebSearchProvider::Disabled, |sec| {
                                        sec.child(
                                            Form::new()
                                                .child(
                                                    Field::new()
                                                        .label("API Key")
                                                        .description(
                                                            if provider == WebSearchProvider::Searxng {
                                                                "自托管 SearXNG 通常无需 Key，仅在开启鉴权时填写"
                                                            } else {
                                                                "保存至本机 settings.json，不会上传至第三方"
                                                            },
                                                        )
                                                        .child(
                                                            Input::new(&self.web_key_input)
                                                                .aria_label("联网搜索 API Key")
                                                                .content_type(
                                                                    InputContentType::Password,
                                                                )
                                                                .mask_toggle(),
                                                        ),
                                                )
                                                .child(
                                                    Field::new()
                                                        .label("接口地址（Base URL）")
                                                        .description(url_desc)
                                                        .child(
                                                            Input::new(&self.web_url_input)
                                                                .aria_label("联网搜索接口地址"),
                                                        ),
                                                ),
                                        )
                                        .child(setting_row(
                                            "最大参考条数",
                                            "每次搜索注入 AI 上下文的网页摘要数量",
                                            h_flex()
                                                .gap_1p5()
                                                .children([3usize, 5, 8].into_iter().map(|n| {
                                                    let active = max_results == n;
                                                    Button::new(SharedString::from(format!(
                                                        "web-max-{n}"
                                                    )))
                                                    .small()
                                                    .outline()
                                                    .selected(active)
                                                    .aria_selected(active)
                                                    .label(format!("{n} 条"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.settings.web_search.max_results = n;
                                                        this.emit_changed_immediate(cx);
                                                    }))
                                                })),
                                            cx,
                                        ))
                                    })
                            })
                            // Section 4: Keyboard shortcuts quick reference
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_3()
                                    .pb_6()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(section_heading("快捷键速查", cx))
                                    .child(shortcut_rows),
                            )
                            // Section 5: Local data & backup
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_3()
                                    .child(section_heading("本地数据与备份", cx))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "数据目录：{}",
                                                self.data_dir.display()
                                            )),
                                    )
                                    .child(setting_row(
                                        "备份中包含 API Key（默认脱敏）",
                                        "默认关闭，导出备份时会自动移除 AI、Embedding 与联网搜索的 API Key",
                                        Switch::new("sw-export-secrets")
                                            .checked(self.export_include_secrets)
                                            .tooltip("切换导出备份时是否包含 API Key")
                                            .on_change(cx.listener(|this, val, _, cx| {
                                                this.export_include_secrets = *val;
                                                cx.notify();
                                            })),
                                        cx,
                                    ))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .flex_wrap()
                                            .child(
                                                Button::new("btn-reveal-dir")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::FolderOpen)
                                                    .label("打开数据目录")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        cx.reveal_path(&this.data_dir);
                                                    })),
                                            )
                                            .child(
                                                Button::new("btn-export-backup")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::Download)
                                                    .label("导出完整备份…")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.flush_pending_changes(cx);
                                                        cx.emit(SettingsEvent::ExportBackup {
                                                            include_secrets: this
                                                                .export_include_secrets,
                                                        });
                                                    })),
                                            )
                                            .child(
                                                Button::new("btn-import-backup")
                                                    .outline()
                                                    .small()
                                                    .icon(LucideIcon::Upload)
                                                    .label("从备份恢复…")
                                                    .on_click(cx.listener(|_, _, _, cx| {
                                                        cx.emit(SettingsEvent::ImportBackup);
                                                    })),
                                            )
                                            .child(
                                                Button::new("btn-reset-progress")
                                                    .danger()
                                                    .small()
                                                    .icon(LucideIcon::RotateCcw)
                                                    .label("清空当前题库进度…")
                                                    .on_click(cx.listener(|_, _, _, cx| {
                                                        cx.emit(
                                                            SettingsEvent::ResetCurrentBankProgress,
                                                        );
                                                    })),
                                            ),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        Bounds, EntityInputHandler as _, TestAppContext, WindowBounds, WindowOptions, px, size,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    async fn open_settings_view(
        cx: &mut TestAppContext,
        initial: AppSettings,
    ) -> (
        gpui_kit::AnyWindowHandle,
        Entity<SettingsView>,
        Rc<RefCell<Vec<SettingsEvent>>>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
        });

        let events: Rc<RefCell<Vec<SettingsEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let events_for_sub = events.clone();
        let data_dir = PathBuf::from("/tmp/checkpoint-settings-test");

        let (handle, view) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            Default::default(),
                            size(px(1100.), px(3200.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        let view = cx.new(|cx| SettingsView::new(initial, data_dir, window, cx));
                        cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                            events_for_sub.borrow_mut().push(event.clone());
                        })
                        .detach();
                        view
                    },
                )
            })
            .await
            .expect("open settings window");

        (handle, view, events)
    }

    #[gpui_kit::test]
    async fn sync_settings_never_reemits_settings_changed(cx: &mut TestAppContext) {
        let (handle, view, events) = open_settings_view(cx, AppSettings::default()).await;

        let mut external = AppSettings::default();
        external.ai.base_url = "https://api.deepseek.com/v1".into();
        external.ai.api_key = "sk-external".into();
        external.ai.model = "deepseek-chat".into();
        external.ai.system_prompt = "external prompt".into();
        external.embedding.enabled = true;
        external.embedding.use_chat_endpoint = false;
        external.embedding.base_url = "http://127.0.0.1:11434/v1".into();
        external.embedding.api_key = "emb-key".into();
        external.embedding.model = "bge-m3".into();
        external.web_search.api_key = "tvly-key".into();
        external.web_search.base_url = "https://search.example.com".into();

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.sync_settings(external.clone(), window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(Duration::from_millis(600));
        cx.run_until_parked();

        assert!(
            events.borrow().is_empty(),
            "sync_settings must never emit SettingsChanged, got: {:?}",
            events.borrow()
        );

        // Syncing identical settings again should also be a clean no-op
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.sync_settings(external, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert!(events.borrow().is_empty());
    }

    #[gpui_kit::test]
    async fn text_edits_are_debounced_400ms_and_coalesced(cx: &mut TestAppContext) {
        let (handle, view, events) = open_settings_view(cx, AppSettings::default()).await;

        cx.update_window(handle, |_, window, cx| {
            let model_input = view.read(cx).model_input.clone();
            model_input.update(cx, |s, cx| {
                s.replace_text_in_range(Some(0..s.value().len()), "gpt-4o", window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        // No emit immediately after first keystroke
        assert!(events.borrow().is_empty());

        // Advance 250ms (< 400ms) and type again — timer should reset
        cx.background_executor
            .advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        assert!(events.borrow().is_empty());

        cx.update_window(handle, |_, window, cx| {
            let model_input = view.read(cx).model_input.clone();
            model_input.update(cx, |s, cx| {
                s.replace_text_in_range(Some(0..s.value().len()), "gpt-4o-2025", window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        // Advance another 250ms (500ms since first edit, but only 250ms since second edit)
        cx.background_executor
            .advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        assert!(events.borrow().is_empty());

        // Advance another 200ms (450ms since second edit) -> single coalesced emit
        cx.background_executor
            .advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        let emitted = events.borrow();
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            SettingsEvent::SettingsChanged(s) => assert_eq!(s.ai.model, "gpt-4o-2025"),
            other => panic!("expected SettingsChanged, got {other:?}"),
        }
    }

    #[gpui_kit::test]
    async fn theme_font_embedding_and_safe_backup_controls_emit_expected_events(
        cx: &mut TestAppContext,
    ) {
        let (handle, view, events) = open_settings_view(cx, AppSettings::default()).await;

        // Immediate theme & font controls
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("theme-system").is_some());
            assert!(window.try_find("theme-light").is_some());
            assert!(window.try_find("theme-dark").is_some());
            assert!(window.try_find("font-preset-14").is_some());
            assert!(window.try_find("font-preset-16").is_some());
            assert!(window.try_find("font-preset-18").is_some());
            assert!(window.try_find("font-preset-20").is_some());
            assert!(window.try_find("font-dec").is_some());
            assert!(window.try_find("font-inc").is_some());

            window.click("theme-dark", cx);
            window.click("theme-system", cx);
            window.click("font-preset-18", cx);
        })
        .unwrap();
        cx.run_until_parked();

        {
            let emitted = events.borrow();
            assert_eq!(emitted.len(), 3);
            assert!(matches!(
                &emitted[0],
                SettingsEvent::SettingsChanged(s) if s.theme == ThemePreference::Dark
            ));
            assert!(matches!(
                &emitted[1],
                SettingsEvent::SettingsChanged(s) if s.theme == ThemePreference::System
            ));
            assert!(matches!(
                &emitted[2],
                SettingsEvent::SettingsChanged(s) if (s.practice.font_size - 18.0).abs() < 0.01
            ));
        }
        events.borrow_mut().clear();

        // Embedding preset enables embedding, configures Ollama bge-m3, reveals rebuild button
        cx.update_window(handle, |_, window, cx| {
            window.click("emb-preset-ollama-bge", cx);
            window.render_frame(cx);
            assert!(window.try_find("btn-test-emb").is_some());
            assert!(window.try_find("btn-rebuild-embeddings").is_some());
            window.click("btn-rebuild-embeddings", cx);
        })
        .unwrap();
        cx.run_until_parked();

        {
            let emitted = events.borrow();
            assert_eq!(emitted.len(), 2);
            match &emitted[0] {
                SettingsEvent::SettingsChanged(s) => {
                    assert!(s.embedding.enabled);
                    assert!(!s.embedding.use_chat_endpoint);
                    assert_eq!(s.embedding.base_url, "http://127.0.0.1:11434/v1");
                    assert_eq!(s.embedding.model, "bge-m3");
                }
                other => panic!("expected SettingsChanged, got {other:?}"),
            }
            assert!(matches!(
                &emitted[1],
                SettingsEvent::RebuildWorkspaceEmbeddings
            ));
        }
        events.borrow_mut().clear();

        // Safe backup export defaults to include_secrets = false, then toggles to true
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(!view.read(cx).export_include_secrets);
            window.click("btn-export-backup", cx);
            window.click("sw-export-secrets", cx);
            window.render_frame(cx);
            assert!(view.read(cx).export_include_secrets);
            window.click("btn-export-backup", cx);
        })
        .unwrap();
        cx.run_until_parked();

        let emitted = events.borrow();
        assert_eq!(emitted.len(), 2);
        assert!(matches!(
            &emitted[0],
            SettingsEvent::ExportBackup {
                include_secrets: false
            }
        ));
        assert!(matches!(
            &emitted[1],
            SettingsEvent::ExportBackup {
                include_secrets: true
            }
        ));
    }
}
