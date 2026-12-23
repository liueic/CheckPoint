use crate::materials::RetrievedChunk;
use anyhow::{Context, Result, bail};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::Path;
use uuid::Uuid;

const MAGIC: &[u8; 5] = b"CKVEC";
const VERSION: u16 = 1;
const DTYPE_F32: u16 = 1;
const MAX_STRING_BYTES: usize = 64 * 1024;
const MAX_VECTOR_DIM: usize = 32_768;
const MAX_ENTRIES: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct VectorEntry {
    pub source_id: String,
    pub chunk_id: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorStoreData {
    pub model_id: String,
    pub dim: usize,
    pub entries: Vec<VectorEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorHeader {
    pub model_id: String,
    pub dim: usize,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorSearchHit {
    pub source_id: String,
    pub chunk_id: String,
    pub score: f32,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .context("向量缓存读取溢出")?;
        if end > self.buf.len() {
            bail!("向量缓存文件已截断");
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> Result<u16> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_string(&mut self) -> Result<String> {
        let len = self.read_u32()? as usize;
        if len > MAX_STRING_BYTES {
            bail!("向量缓存字符串长度异常");
        }
        let bytes = self.read_bytes(len)?;
        String::from_utf8(bytes.to_vec()).context("向量缓存包含非法 UTF-8")
    }

    fn read_f32(&mut self) -> Result<f32> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

fn parse_header(cursor: &mut Cursor<'_>) -> Result<VectorHeader> {
    let magic = cursor.read_bytes(MAGIC.len())?;
    if magic != MAGIC {
        bail!("无效的向量缓存文件头");
    }
    let version = cursor.read_u16()?;
    if version != VERSION {
        bail!("不支持的向量缓存版本：{version}");
    }
    let dtype = cursor.read_u16()?;
    if dtype != DTYPE_F32 {
        bail!("不支持的向量数据类型：{dtype}");
    }
    let dim = cursor.read_u32()? as usize;
    if dim == 0 || dim > MAX_VECTOR_DIM {
        bail!("非法的向量维度：{dim}");
    }
    let model_id = cursor.read_string()?;
    let count = cursor.read_u32()? as usize;
    if count > MAX_ENTRIES {
        bail!("向量条目数量异常：{count}");
    }
    Ok(VectorHeader {
        model_id,
        dim,
        count,
    })
}

pub fn read_vector_header(path: &Path) -> Result<Option<VectorHeader>> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(path).with_context(|| format!("读取向量缓存失败：{}", path.display()))?;
    let mut cursor = Cursor::new(&bytes);
    match parse_header(&mut cursor) {
        Ok(hdr) => Ok(Some(hdr)),
        Err(_) => Ok(None),
    }
}

pub fn read_vector_store(path: &Path) -> Result<Option<VectorStoreData>> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(path).with_context(|| format!("读取向量缓存失败：{}", path.display()))?;
    let mut cursor = Cursor::new(&bytes);
    let Ok(header) = parse_header(&mut cursor) else {
        return Ok(None);
    };

    let mut entries = Vec::with_capacity(header.count.min(4096));
    for _ in 0..header.count {
        let Ok(source_id) = cursor.read_string() else {
            return Ok(None);
        };
        let Ok(chunk_id) = cursor.read_string() else {
            return Ok(None);
        };
        let mut vector = Vec::with_capacity(header.dim);
        for _ in 0..header.dim {
            let Ok(v) = cursor.read_f32() else {
                return Ok(None);
            };
            vector.push(v);
        }
        entries.push(VectorEntry {
            source_id,
            chunk_id,
            vector,
        });
    }

    Ok(Some(VectorStoreData {
        model_id: header.model_id,
        dim: header.dim,
        entries,
    }))
}

pub fn write_vector_store_atomic(path: &Path, data: &VectorStoreData) -> Result<()> {
    if data.dim == 0 || data.dim > MAX_VECTOR_DIM {
        bail!("非法的向量维度：{}", data.dim);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let estimated = 32 + data.model_id.len() + data.entries.len() * (48 + data.dim * 4);
    let mut buf = Vec::with_capacity(estimated);
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&VERSION.to_le_bytes());
    buf.extend_from_slice(&DTYPE_F32.to_le_bytes());
    buf.extend_from_slice(&(data.dim as u32).to_le_bytes());

    let model_bytes = data.model_id.as_bytes();
    buf.extend_from_slice(&(model_bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(model_bytes);

    buf.extend_from_slice(&(data.entries.len() as u32).to_le_bytes());
    for entry in &data.entries {
        if entry.vector.len() != data.dim {
            bail!(
                "向量维度不一致：期望 {}，实际 {}",
                data.dim,
                entry.vector.len()
            );
        }
        let sid = entry.source_id.as_bytes();
        buf.extend_from_slice(&(sid.len() as u32).to_le_bytes());
        buf.extend_from_slice(sid);

        let cid = entry.chunk_id.as_bytes();
        buf.extend_from_slice(&(cid.len() as u32).to_le_bytes());
        buf.extend_from_slice(cid);

        for &v in &entry.vector {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("embeddings.bin");
    let tmp = path.with_file_name(format!("{file_name}.{}.tmp", Uuid::new_v4()));
    {
        let mut f = fs::File::create(&tmp)
            .with_context(|| format!("创建向量临时文件失败：{}", tmp.display()))?;
        f.write_all(&buf)
            .with_context(|| format!("写入向量临时文件失败：{}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("刷盘向量临时文件失败：{}", tmp.display()))?;
    }
    fs::rename(&tmp, path).with_context(|| format!("保存向量缓存失败：{}", path.display()))?;
    Ok(())
}

/// Upserts all chunk embeddings for a single source into the workspace's single binary store.
/// If the existing file uses a different model or dimension, it is cleanly replaced.
pub fn upsert_source_vectors(
    path: &Path,
    source_id: &str,
    model_id: &str,
    vectors: Vec<(String, Vec<f32>)>,
) -> Result<()> {
    if vectors.is_empty() {
        return delete_source_vectors(path, source_id);
    }
    let dim = vectors[0].1.len();
    if dim == 0 {
        bail!("向量维度不能为 0");
    }
    for (_, vec) in &vectors {
        if vec.len() != dim {
            bail!("同一批向量的维度不一致");
        }
    }

    let mut entries = match read_vector_store(path)? {
        Some(existing) if existing.model_id == model_id && existing.dim == dim => existing
            .entries
            .into_iter()
            .filter(|e| e.source_id != source_id)
            .collect(),
        _ => Vec::new(),
    };

    for (chunk_id, vector) in vectors {
        entries.push(VectorEntry {
            source_id: source_id.to_string(),
            chunk_id,
            vector,
        });
    }

    write_vector_store_atomic(
        path,
        &VectorStoreData {
            model_id: model_id.to_string(),
            dim,
            entries,
        },
    )
}

pub fn delete_source_vectors(path: &Path, source_id: &str) -> Result<()> {
    let Some(mut store) = read_vector_store(path)? else {
        return Ok(());
    };
    let prev_len = store.entries.len();
    store.entries.retain(|e| e.source_id != source_id);
    if store.entries.len() == prev_len {
        return Ok(());
    }
    if store.entries.is_empty() {
        let _ = fs::remove_file(path);
        return Ok(());
    }
    write_vector_store_atomic(path, &store)
}

pub fn has_source_embeddings(path: &Path, source_id: &str, model_id: &str) -> bool {
    let Ok(Some(store)) = read_vector_store(path) else {
        return false;
    };
    store.model_id == model_id && store.entries.iter().any(|e| e.source_id == source_id)
}

pub fn embedding_model_matches(path: &Path, model_id: &str) -> bool {
    let Ok(Some(hdr)) = read_vector_header(path) else {
        return false;
    };
    hdr.model_id == model_id && hdr.count > 0
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom <= 1e-12 || !denom.is_finite() {
        0.0
    } else {
        dot / denom
    }
}

/// Searches the workspace vector store by cosine similarity.
/// Returns an empty vector cleanly if the file is missing, `model_id` mismatches, or `dim != query.len()`.
pub fn search_vectors(
    path: &Path,
    query: &[f32],
    expected_model: Option<&str>,
    allowed_source_ids: &HashSet<&str>,
    limit: usize,
) -> Result<Vec<VectorSearchHit>> {
    if query.is_empty() || limit == 0 || allowed_source_ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(store) = read_vector_store(path)? else {
        return Ok(Vec::new());
    };
    if store.dim != query.len() {
        return Ok(Vec::new());
    }
    if let Some(model) = expected_model.map(str::trim).filter(|m| !m.is_empty())
        && store.model_id != model
    {
        return Ok(Vec::new());
    }

    let mut hits: Vec<VectorSearchHit> = store
        .entries
        .into_iter()
        .filter(|e| allowed_source_ids.contains(e.source_id.as_str()))
        .filter_map(|e| {
            let score = cosine_similarity(query, &e.vector);
            if score.is_finite() {
                Some(VectorSearchHit {
                    source_id: e.source_id,
                    chunk_id: e.chunk_id,
                    score,
                })
            } else {
                None
            }
        })
        .collect();

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.chunk_id.cmp(&b.chunk_id))
    });
    hits.truncate(limit);
    Ok(hits)
}

/// Combines BM25 and dense vector retrieval rankings using Reciprocal Rank Fusion:
/// `score = 1 / (60 + r_bm25) + 1 / (60 + r_vec)` (1-indexed ranks).
pub fn hybrid_search_rrf(
    bm25_hits: Vec<RetrievedChunk>,
    vec_hits: Vec<RetrievedChunk>,
    limit: usize,
) -> Vec<RetrievedChunk> {
    if limit == 0 {
        return Vec::new();
    }
    const K: f32 = 60.0;

    let mut merged: HashMap<(String, String), (RetrievedChunk, f32)> = HashMap::new();

    for (rank, chunk) in bm25_hits.into_iter().enumerate() {
        let rrf = 1.0 / (K + (rank + 1) as f32);
        let key = (chunk.source_id.clone(), chunk.chunk_id.clone());
        merged
            .entry(key)
            .and_modify(|(_, score)| *score += rrf)
            .or_insert((chunk, rrf));
    }

    for (rank, chunk) in vec_hits.into_iter().enumerate() {
        let rrf = 1.0 / (K + (rank + 1) as f32);
        let key = (chunk.source_id.clone(), chunk.chunk_id.clone());
        merged
            .entry(key)
            .and_modify(|(_, score)| *score += rrf)
            .or_insert((chunk, rrf));
    }

    let mut ranked: Vec<RetrievedChunk> = merged
        .into_values()
        .map(|(mut chunk, score)| {
            chunk.score = score;
            chunk
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.chunk_id.cmp(&b.chunk_id))
    });
    ranked.truncate(limit);
    ranked
}
