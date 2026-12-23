use crate::shared_agent;
use anyhow::{Context, Result, anyhow, bail};
use checkpoint_core::{WebSearchConfig, WebSearchProvider};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Debug, Serialize)]
struct TavilyRequest<'a> {
    api_key: &'a str,
    query: &'a str,
    max_results: usize,
    search_depth: &'static str,
}

#[derive(Debug, Deserialize)]
struct TavilyResponse {
    #[serde(default)]
    results: Vec<TavilyItem>,
}

#[derive(Debug, Deserialize)]
struct TavilyItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct BraveResponse {
    web: Option<BraveWeb>,
}

#[derive(Debug, Deserialize)]
struct BraveWeb {
    #[serde(default)]
    results: Vec<BraveItem>,
}

#[derive(Debug, Deserialize)]
struct BraveItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
struct SearxngResponse {
    #[serde(default)]
    results: Vec<SearxngItem>,
}

#[derive(Debug, Deserialize)]
struct SearxngItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: String,
}

/// Executes a web search against the user's configured API provider
/// (Tavily, Brave Search, or self-hosted SearXNG).
pub fn run_web_search(config: &WebSearchConfig, query: &str) -> Result<Vec<WebSearchResult>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    if !config.is_configured() {
        bail!("尚未配置联网搜索接口，请前往「设置 → 联网搜索」选择服务商并填写 Key 或地址。");
    }
    let limit = config.max_results.clamp(1, 10);

    let agent = shared_agent();

    match config.provider {
        WebSearchProvider::Disabled => {
            bail!("联网搜索已关闭，请先在「设置 → 联网搜索」中启用。")
        }
        WebSearchProvider::Tavily => {
            let endpoint = if config.base_url.trim().is_empty() {
                "https://api.tavily.com/search".to_string()
            } else {
                let b = config.base_url.trim().trim_end_matches('/');
                if b.ends_with("/search") {
                    b.to_string()
                } else {
                    format!("{b}/search")
                }
            };
            let body = TavilyRequest {
                api_key: config.api_key.trim(),
                query: q,
                max_results: limit,
                search_depth: "basic",
            };
            let mut resp = agent
                .post(&endpoint)
                .header("Content-Type", "application/json")
                .send_json(&body)
                .with_context(|| format!("连接 Tavily 搜索失败：{endpoint}"))?;
            let status = resp.status().as_u16();
            let raw = resp.body_mut().read_to_string().unwrap_or_default();
            if status >= 400 {
                let snippet: String = raw.chars().take(240).collect();
                return Err(anyhow!("Tavily 返回错误（HTTP {status}）：{snippet}"));
            }
            let parsed: TavilyResponse =
                serde_json::from_str(&raw).context("解析 Tavily 响应失败")?;
            Ok(parsed
                .results
                .into_iter()
                .take(limit)
                .map(|item| WebSearchResult {
                    title: item.title,
                    url: item.url,
                    snippet: item.content,
                })
                .collect())
        }
        WebSearchProvider::Brave => {
            let base = if config.base_url.trim().is_empty() {
                "https://api.search.brave.com/res/v1/web/search"
            } else {
                config.base_url.trim().trim_end_matches('/')
            };
            let url = format!("{base}?q={}&count={limit}", url_encode(q));
            let mut resp = agent
                .get(&url)
                .header("Accept", "application/json")
                .header("X-Subscription-Token", config.api_key.trim())
                .call()
                .with_context(|| "连接 Brave Search 失败".to_string())?;
            let status = resp.status().as_u16();
            let raw = resp.body_mut().read_to_string().unwrap_or_default();
            if status >= 400 {
                let snippet: String = raw.chars().take(240).collect();
                return Err(anyhow!("Brave Search 返回错误（HTTP {status}）：{snippet}"));
            }
            let parsed: BraveResponse =
                serde_json::from_str(&raw).context("解析 Brave Search 响应失败")?;
            Ok(parsed
                .web
                .map(|w| w.results)
                .unwrap_or_default()
                .into_iter()
                .take(limit)
                .map(|item| WebSearchResult {
                    title: item.title,
                    url: item.url,
                    snippet: item.description,
                })
                .collect())
        }
        WebSearchProvider::Searxng => {
            let base = config.base_url.trim().trim_end_matches('/');
            let endpoint = if base.ends_with("/search") {
                format!("{base}?q={}&format=json", url_encode(q))
            } else {
                format!("{base}/search?q={}&format=json", url_encode(q))
            };
            let mut req = agent.get(&endpoint).header("Accept", "application/json");
            let key = config.api_key.trim();
            if !key.is_empty() {
                req = req.header("Authorization", &format!("Bearer {key}"));
            }
            let mut resp = req
                .call()
                .with_context(|| format!("连接 SearXNG 实例失败：{base}"))?;
            let status = resp.status().as_u16();
            let raw = resp.body_mut().read_to_string().unwrap_or_default();
            if status >= 400 {
                let snippet: String = raw.chars().take(240).collect();
                return Err(anyhow!("SearXNG 返回错误（HTTP {status}）：{snippet}"));
            }
            let parsed: SearxngResponse = serde_json::from_str(&raw)
                .context("解析 SearXNG JSON 响应失败（请确认已启用 format=json）")?;
            Ok(parsed
                .results
                .into_iter()
                .take(limit)
                .map(|item| WebSearchResult {
                    title: item.title,
                    url: item.url,
                    snippet: item.content,
                })
                .collect())
        }
    }
}

pub fn format_web_results_context(results: &[WebSearchResult]) -> String {
    if results.is_empty() {
        return String::new();
    }
    let mut lines = vec!["【联网搜索结果】".to_string()];
    for (ix, item) in results.iter().enumerate() {
        let snippet: String = item.snippet.chars().take(360).collect();
        lines.push(format!(
            "[W{}] {} ({})\n{}",
            ix + 1,
            item.title.trim(),
            item.url.trim(),
            snippet.trim()
        ));
    }
    lines.join("\n\n")
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_cjk_query_safely() {
        let encoded = url_encode("毛概 实事求是");
        assert!(encoded.contains('+'));
        assert!(encoded.contains('%'));
        assert!(!encoded.contains(' '));
    }
}
