use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub temperature: f32,
    pub system_prompt: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
            temperature: 0.4,
            system_prompt: "你是一位严谨、清晰、善于归纳考点的中文学习助教。请结合当前题目的题干、选项与参考解析，用结构化的 Markdown 解答用户问题，重点区分易混选项并给出记忆抓手。".to_string(),
        }
    }
}

impl AiConfig {
    pub fn is_configured(&self) -> bool {
        !self.base_url.trim().is_empty() && !self.model.trim().is_empty()
    }

    pub fn chat_completions_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.ends_with("/chat/completions") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/chat/completions")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub use_chat_endpoint: bool,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            use_chat_endpoint: true,
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
        }
    }
}

impl EmbeddingConfig {
    pub fn effective_base_url<'a>(&'a self, chat: &'a AiConfig) -> &'a str {
        if self.use_chat_endpoint || self.base_url.trim().is_empty() {
            chat.base_url.trim()
        } else {
            self.base_url.trim()
        }
    }

    pub fn effective_embeddings_url(&self, chat: &AiConfig) -> String {
        let raw = self.effective_base_url(chat).trim_end_matches('/');
        if raw.is_empty() {
            return String::new();
        }
        if raw.ends_with("/embeddings") {
            raw.to_string()
        } else if let Some(prefix) = raw.strip_suffix("/chat/completions") {
            format!("{prefix}/embeddings")
        } else {
            format!("{raw}/embeddings")
        }
    }

    pub fn effective_api_key<'a>(&'a self, chat: &'a AiConfig) -> &'a str {
        if self.use_chat_endpoint || self.api_key.trim().is_empty() {
            chat.api_key.trim()
        } else {
            self.api_key.trim()
        }
    }

    pub fn is_configured(&self, chat: &AiConfig) -> bool {
        self.enabled
            && !self.model.trim().is_empty()
            && !self.effective_embeddings_url(chat).is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticePreferences {
    #[serde(default)]
    pub auto_advance_on_correct: bool,
    #[serde(default = "default_mastery_streak")]
    pub wrong_book_mastery_streak: u32,
    #[serde(default = "default_true")]
    pub show_explanation_immediately: bool,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
}

fn default_mastery_streak() -> u32 {
    2
}

fn default_true() -> bool {
    true
}

fn default_font_size() -> f32 {
    16.0
}

impl Default for PracticePreferences {
    fn default() -> Self {
        Self {
            auto_advance_on_correct: false,
            wrong_book_mastery_streak: default_mastery_streak(),
            show_explanation_immediately: true,
            font_size: default_font_size(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutPreferences {
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_right_drawer_width")]
    pub right_drawer_width: f32,
    #[serde(default = "default_notebook_split_ratios")]
    pub notebook_split_ratios: [f32; 3],
}

fn default_sidebar_width() -> f32 {
    256.0
}

fn default_right_drawer_width() -> f32 {
    380.0
}

fn default_notebook_split_ratios() -> [f32; 3] {
    [0.24, 0.44, 0.32]
}

impl Default for LayoutPreferences {
    fn default() -> Self {
        Self {
            sidebar_width: default_sidebar_width(),
            right_drawer_width: default_right_drawer_width(),
            notebook_split_ratios: default_notebook_split_ratios(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WebSearchProvider {
    #[default]
    Disabled,
    Tavily,
    Brave,
    Searxng,
}

impl WebSearchProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "关闭",
            Self::Tavily => "Tavily",
            Self::Brave => "Brave Search",
            Self::Searxng => "SearXNG",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchConfig {
    #[serde(default)]
    pub provider: WebSearchProvider,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "default_max_search_results")]
    pub max_results: usize,
}

fn default_max_search_results() -> usize {
    5
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            provider: WebSearchProvider::Disabled,
            api_key: String::new(),
            base_url: String::new(),
            max_results: default_max_search_results(),
        }
    }
}

impl WebSearchConfig {
    pub fn is_configured(&self) -> bool {
        match self.provider {
            WebSearchProvider::Disabled => false,
            WebSearchProvider::Tavily | WebSearchProvider::Brave => !self.api_key.trim().is_empty(),
            WebSearchProvider::Searxng => !self.base_url.trim().is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AppSettings {
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub embedding: EmbeddingConfig,
    #[serde(default)]
    pub web_search: WebSearchConfig,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub practice: PracticePreferences,
    #[serde(default)]
    pub layout: LayoutPreferences,
    #[serde(default)]
    pub last_workspace_id: Option<String>,
    #[serde(default)]
    pub last_bank_id: Option<String>,
    #[serde(default)]
    pub expanded_workspaces: Vec<String>,
}

impl AppSettings {
    /// Returns a copy with all API keys cleared for safe sharing/backup export.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.ai.api_key.clear();
        copy.embedding.api_key.clear();
        copy.web_search.api_key.clear();
        copy
    }
}
