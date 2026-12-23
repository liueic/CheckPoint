use crate::{ApiErrorPayload, send_json_with_retry};
use anyhow::{Context, Result, anyhow, bail};
use checkpoint_core::{AiConfig, EmbeddingConfig};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

const EMBEDDING_BATCH_SIZE: usize = 16;

#[derive(Debug, Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Debug, Deserialize)]
struct EmbeddingResponse {
    #[serde(default)]
    data: Vec<EmbeddingDataItem>,
    #[serde(default)]
    error: Option<ApiErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct EmbeddingDataItem {
    index: usize,
    embedding: Vec<f32>,
}

/// Calls an OpenAI-compatible `POST /embeddings` endpoint in batches of 16,
/// honoring cooperative cancellation between batches and returning vectors
/// in the exact original input order.
pub fn embed_texts(
    emb: &EmbeddingConfig,
    chat: &AiConfig,
    texts: &[String],
    cancel: Option<&AtomicBool>,
) -> Result<Vec<Vec<f32>>> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }

    let url = emb.effective_embeddings_url(chat);
    if url.is_empty() {
        bail!("请先配置 Embedding 接口地址（Base URL）");
    }
    let model = emb.model.trim();
    if model.is_empty() {
        bail!("请先填写 Embedding 模型名称（例如 text-embedding-3-small 或 bge-m3）");
    }
    let api_key = emb.effective_api_key(chat);

    let mut all_vectors: Vec<Vec<f32>> = Vec::with_capacity(texts.len());
    let mut expected_dim: Option<usize> = None;

    for batch in texts.chunks(EMBEDDING_BATCH_SIZE) {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            bail!("向量化任务已取消");
        }

        // Guard against empty input strings which many OpenAI-compatible servers reject with HTTP 400.
        let sanitized: Vec<String> = batch
            .iter()
            .map(|t| {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    " ".to_string()
                } else {
                    trimmed.to_string()
                }
            })
            .collect();

        let body = EmbeddingRequest {
            model,
            input: &sanitized,
        };

        let mut response = send_json_with_retry(
            &url,
            api_key,
            &body,
            None,
            cancel,
            None,
        )
        .with_context(|| format!("连接 Embedding 接口失败：{url}"))?;

        let status = response.status().as_u16();
        let raw = response
            .body_mut()
            .read_to_string()
            .context("读取 Embedding 响应失败")?;
        if status >= 400 {
            let snippet: String = raw.chars().take(280).collect();
            return Err(anyhow!("Embedding 接口返回错误（HTTP {status}）：{snippet}"));
        }

        let parsed: EmbeddingResponse =
            serde_json::from_str(&raw).context("解析 Embedding JSON 响应失败")?;
        if let Some(err) = parsed.error {
            return Err(anyhow!("Embedding 接口返回错误：{}", err.format_message()));
        }

        let batch_vectors = order_embedding_batch(parsed.data, batch.len())?;
        for vec in &batch_vectors {
            if vec.is_empty() {
                bail!("Embedding 接口返回了空向量");
            }
            match expected_dim {
                None => expected_dim = Some(vec.len()),
                Some(dim) if dim != vec.len() => {
                    bail!(
                        "Embedding 向量维度不一致：期望 {}，实际 {}",
                        dim,
                        vec.len()
                    );
                }
                Some(_) => {}
            }
        }
        all_vectors.extend(batch_vectors);
    }

    Ok(all_vectors)
}

/// Probes the configured Embedding endpoint with a short test string and returns the vector dimension.
pub fn test_embedding_connection(emb: &EmbeddingConfig, chat: &AiConfig) -> Result<usize> {
    let probe = vec!["Checkpoint embedding probe".to_string()];
    let vectors = embed_texts(emb, chat, &probe, None)?;
    let dim = vectors
        .first()
        .map(Vec::len)
        .filter(|&d| d > 0)
        .ok_or_else(|| anyhow!("Embedding 接口未返回有效向量"))?;
    Ok(dim)
}

fn order_embedding_batch(
    items: Vec<EmbeddingDataItem>,
    expected_len: usize,
) -> Result<Vec<Vec<f32>>> {
    if items.len() != expected_len {
        bail!(
            "Embedding 返回数量不匹配：请求 {} 条，实际返回 {} 条",
            expected_len,
            items.len()
        );
    }
    let mut ordered: Vec<Option<Vec<f32>>> = vec![None; expected_len];
    for item in items {
        if item.index >= expected_len {
            bail!(
                "Embedding 响应包含越界索引 {}（批次大小 {}）",
                item.index,
                expected_len
            );
        }
        if ordered[item.index].is_some() {
            bail!("Embedding 响应包含重复索引 {}", item.index);
        }
        ordered[item.index] = Some(item.embedding);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(ix, opt)| opt.ok_or_else(|| anyhow!("Embedding 响应缺少索引 {ix}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorders_out_of_order_embedding_items_by_index() {
        let items = vec![
            EmbeddingDataItem {
                index: 2,
                embedding: vec![3.0, 3.0],
            },
            EmbeddingDataItem {
                index: 0,
                embedding: vec![1.0, 1.0],
            },
            EmbeddingDataItem {
                index: 1,
                embedding: vec![2.0, 2.0],
            },
        ];
        let ordered = order_embedding_batch(items, 3).unwrap();
        assert_eq!(ordered[0], vec![1.0, 1.0]);
        assert_eq!(ordered[1], vec![2.0, 2.0]);
        assert_eq!(ordered[2], vec![3.0, 3.0]);
    }

    #[test]
    fn rejects_mismatched_or_duplicate_embedding_indices() {
        let dup = vec![
            EmbeddingDataItem {
                index: 0,
                embedding: vec![1.0],
            },
            EmbeddingDataItem {
                index: 0,
                embedding: vec![2.0],
            },
        ];
        assert!(order_embedding_batch(dup, 2).is_err());

        let short = vec![EmbeddingDataItem {
            index: 0,
            embedding: vec![1.0],
        }];
        assert!(order_embedding_batch(short, 2).is_err());
    }
}
