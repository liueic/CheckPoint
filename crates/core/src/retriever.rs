use crate::materials::{RetrievedChunk, SourceChunk, StudySource};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value as _,
};
use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, TextAnalyzer};
use tantivy::{Index, IndexReader, ReloadPolicy, TantivyDocument, Term};

const TOKENIZER_NAME: &str = "jieba";
const SCHEMA_VERSION_FILE: &str = ".schema_version";
const SCHEMA_VERSION: &str = "2";
const SECTION_PATH_SEP: &str = "\u{1f}";

static SHARED_JIEBA: OnceLock<tantivy_jieba::JiebaTokenizer> = OnceLock::new();

#[derive(Clone, Copy)]
struct IndexFields {
    chunk_id: Field,
    source_id: Field,
    source_name: Field,
    location: Field,
    section_path: Field,
    page_or_slide: Field,
    body: Field,
}

impl IndexFields {
    fn from_schema(schema: &Schema) -> Result<Self> {
        Ok(Self {
            chunk_id: schema
                .get_field("chunk_id")
                .context("索引缺少 chunk_id 字段")?,
            source_id: schema
                .get_field("source_id")
                .context("索引缺少 source_id 字段")?,
            source_name: schema
                .get_field("source_name")
                .context("索引缺少 source_name 字段")?,
            location: schema
                .get_field("location")
                .context("索引缺少 location 字段")?,
            section_path: schema
                .get_field("section_path")
                .context("索引缺少 section_path 字段")?,
            page_or_slide: schema
                .get_field("page_or_slide")
                .context("索引缺少 page_or_slide 字段")?,
            body: schema.get_field("body").context("索引缺少 body 字段")?,
        })
    }
}

fn build_schema() -> Schema {
    let mut builder = Schema::builder();
    let text_indexing = TextFieldIndexing::default()
        .set_tokenizer(TOKENIZER_NAME)
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let text_opts = TextOptions::default()
        .set_indexing_options(text_indexing)
        .set_stored();

    builder.add_text_field("chunk_id", STRING | STORED);
    builder.add_text_field("source_id", STRING | STORED);
    builder.add_text_field("source_name", text_opts.clone());
    builder.add_text_field("location", text_opts.clone());
    builder.add_text_field("section_path", text_opts.clone());
    builder.add_u64_field("page_or_slide", STORED);
    builder.add_text_field("body", text_opts);
    builder.build()
}

fn register_jieba(index: &Index) {
    let tokenizer = SHARED_JIEBA
        .get_or_init(tantivy_jieba::JiebaTokenizer::new)
        .clone();
    let analyzer = TextAnalyzer::builder(tokenizer)
        .filter(RemoveLongFilter::limit(48))
        .filter(LowerCaser)
        .build();
    index.tokenizers().register(TOKENIZER_NAME, analyzer);
}

fn schema_version_matches(index_dir: &Path) -> bool {
    fs::read_to_string(index_dir.join(SCHEMA_VERSION_FILE))
        .map(|s| s.trim() == SCHEMA_VERSION)
        .unwrap_or(false)
}

fn chunk_to_doc(fields: IndexFields, chunk: &SourceChunk) -> TantivyDocument {
    let mut doc = TantivyDocument::new();
    doc.add_text(fields.chunk_id, &chunk.id);
    doc.add_text(fields.source_id, &chunk.source_id);
    doc.add_text(fields.source_name, &chunk.source_name);
    doc.add_text(fields.location, &chunk.location);
    let section_joined = chunk.section_path.join(SECTION_PATH_SEP);
    doc.add_text(fields.section_path, &section_joined);
    if let Some(page) = chunk.page_or_slide {
        doc.add_u64(fields.page_or_slide, page as u64);
    }
    doc.add_text(fields.body, &chunk.text);
    doc
}

fn doc_to_retrieved_chunk(
    fields: IndexFields,
    doc: &TantivyDocument,
    score: f32,
) -> RetrievedChunk {
    let chunk_id = doc
        .get_first(fields.chunk_id)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let source_id = doc
        .get_first(fields.source_id)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let source_name = doc
        .get_first(fields.source_name)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let location = doc
        .get_first(fields.location)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let section_raw = doc
        .get_first(fields.section_path)
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let section_path: Vec<String> = if section_raw.is_empty() {
        Vec::new()
    } else {
        section_raw
            .split(SECTION_PATH_SEP)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect()
    };
    let page_or_slide = doc
        .get_first(fields.page_or_slide)
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok());
    let text = doc
        .get_first(fields.body)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    RetrievedChunk {
        source_id,
        source_name,
        chunk_id,
        location,
        text,
        score,
        page_or_slide,
        section_path,
    }
}

struct WorkspaceIndexHandle {
    index_dir: PathBuf,
    write_lock: Mutex<()>,
    index: Index,
    reader: IndexReader,
    fields: IndexFields,
}

impl WorkspaceIndexHandle {
    fn open_existing(index_dir: &Path) -> Result<Option<Self>> {
        if !index_dir.exists() || !schema_version_matches(index_dir) {
            return Ok(None);
        }
        let Ok(index) = Index::open_in_dir(index_dir) else {
            return Ok(None);
        };
        let Ok(fields) = IndexFields::from_schema(&index.schema()) else {
            return Ok(None);
        };
        register_jieba(&index);
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .context("初始化手动重载 Tantivy IndexReader 失败")?;
        Ok(Some(Self {
            index_dir: index_dir.to_path_buf(),
            write_lock: Mutex::new(()),
            index,
            reader,
            fields,
        }))
    }

    fn create_fresh(index_dir: &Path, sources: &[StudySource]) -> Result<Self> {
        if index_dir.exists() {
            let _ = fs::remove_dir_all(index_dir);
        }
        fs::create_dir_all(index_dir).context("创建本地检索索引目录失败")?;

        let schema = build_schema();
        let fields = IndexFields::from_schema(&schema)?;
        let index = Index::create_in_dir(index_dir, schema).context("初始化 Tantivy 索引失败")?;
        register_jieba(&index);

        let mut writer = index
            .writer::<TantivyDocument>(20_000_000)
            .context("创建索引写入器失败")?;
        for src in sources {
            for chunk in &src.chunks {
                writer.add_document(chunk_to_doc(fields, chunk))?;
            }
        }
        writer.commit().context("提交 Tantivy 索引失败")?;
        drop(writer);

        fs::write(index_dir.join(SCHEMA_VERSION_FILE), SCHEMA_VERSION)
            .context("写入检索索引 schema 版本失败")?;

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .context("初始化 Tantivy IndexReader 失败")?;

        Ok(Self {
            index_dir: index_dir.to_path_buf(),
            write_lock: Mutex::new(()),
            index,
            reader,
            fields,
        })
    }

    fn search_with_filter(
        &self,
        enabled_source_ids: &[String],
        cleaned_query: &str,
        limit: usize,
    ) -> Result<Vec<RetrievedChunk>> {
        if enabled_source_ids.is_empty() || cleaned_query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let searcher = self.reader.searcher();
        let fields = self.fields;
        let search_fields = vec![
            fields.source_name,
            fields.location,
            fields.section_path,
            fields.body,
        ];

        let build_source_filter = || -> Box<dyn Query> {
            let clauses: Vec<(Occur, Box<dyn Query>)> = enabled_source_ids
                .iter()
                .map(|sid| {
                    let term = Term::from_field_text(fields.source_id, sid);
                    (
                        Occur::Should,
                        Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                    )
                })
                .collect();
            Box::new(BooleanQuery::new(clauses))
        };

        let mut and_parser = QueryParser::for_index(&self.index, search_fields.clone());
        and_parser.set_conjunction_by_default();
        and_parser.set_field_boost(fields.source_name, 1.6);
        and_parser.set_field_boost(fields.section_path, 1.4);
        and_parser.set_field_boost(fields.location, 1.2);
        let parsed_and = and_parser.parse_query_lenient(cleaned_query).0;

        let combined_and = BooleanQuery::new(vec![
            (Occur::Must, build_source_filter()),
            (Occur::Must, parsed_and),
        ]);

        let collector = TopDocs::with_limit(limit).order_by_score();
        let mut top_docs = searcher.search(&combined_and, &collector)?;

        if top_docs.is_empty() {
            let mut or_parser = QueryParser::for_index(&self.index, search_fields);
            or_parser.set_field_boost(fields.source_name, 1.6);
            or_parser.set_field_boost(fields.section_path, 1.4);
            or_parser.set_field_boost(fields.location, 1.2);
            let parsed_or = or_parser.parse_query_lenient(cleaned_query).0;
            let combined_or = BooleanQuery::new(vec![
                (Occur::Must, build_source_filter()),
                (Occur::Must, parsed_or),
            ]);
            top_docs = searcher.search(&combined_or, &collector)?;
        }

        let mut results = Vec::with_capacity(top_docs.len());
        for (score, doc_addr) in top_docs {
            let doc: TantivyDocument = searcher.doc(doc_addr)?;
            results.push(doc_to_retrieved_chunk(fields, &doc, score));
        }
        Ok(results)
    }

    fn fetch_chunks_by_ids(&self, chunk_ids: &[String]) -> Result<HashMap<String, RetrievedChunk>> {
        if chunk_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let searcher = self.reader.searcher();
        let fields = self.fields;
        let clauses: Vec<(Occur, Box<dyn Query>)> = chunk_ids
            .iter()
            .map(|cid| {
                let term = Term::from_field_text(fields.chunk_id, cid);
                (
                    Occur::Should,
                    Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                )
            })
            .collect();
        let query = BooleanQuery::new(clauses);
        let collector = TopDocs::with_limit(chunk_ids.len()).order_by_score();
        let top_docs = searcher.search(&query, &collector)?;
        let mut out = HashMap::with_capacity(top_docs.len());
        for (score, addr) in top_docs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let chunk = doc_to_retrieved_chunk(fields, &doc, score);
            out.insert(chunk.chunk_id.clone(), chunk);
        }
        Ok(out)
    }
}

/// Process-wide resident cache of per-workspace Tantivy + Jieba index handles.
#[derive(Default)]
pub struct RetrieverCache {
    handles: RwLock<HashMap<String, Arc<WorkspaceIndexHandle>>>,
}

impl std::fmt::Debug for RetrieverCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.handles.read().map(|g| g.len()).unwrap_or(0);
        f.debug_struct("RetrieverCache")
            .field("cached_workspaces", &count)
            .finish()
    }
}

impl RetrieverCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evict_workspace(&self, workspace_id: &str) {
        if let Ok(mut guard) = self.handles.write() {
            guard.remove(workspace_id);
        }
    }

    fn get_cached(
        &self,
        workspace_id: &str,
        index_dir: &Path,
    ) -> Option<Arc<WorkspaceIndexHandle>> {
        let guard = self.handles.read().ok()?;
        let handle = guard.get(workspace_id)?;
        if handle.index_dir == index_dir {
            Some(Arc::clone(handle))
        } else {
            None
        }
    }

    fn get_or_open(
        &self,
        workspace_id: &str,
        index_dir: &Path,
    ) -> Result<Option<Arc<WorkspaceIndexHandle>>> {
        if let Some(handle) = self.get_cached(workspace_id, index_dir) {
            return Ok(Some(handle));
        }
        let Some(opened) = WorkspaceIndexHandle::open_existing(index_dir)? else {
            return Ok(None);
        };
        let arc = Arc::new(opened);
        if let Ok(mut guard) = self.handles.write() {
            guard.insert(workspace_id.to_string(), Arc::clone(&arc));
        }
        Ok(Some(arc))
    }

    /// Rebuilds the disposable workspace index from scratch in one commit and caches the handle.
    pub fn rebuild_workspace(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        sources: &[StudySource],
    ) -> Result<()> {
        self.evict_workspace(workspace_id);
        let fresh = Arc::new(WorkspaceIndexHandle::create_fresh(index_dir, sources)?);
        if let Ok(mut guard) = self.handles.write() {
            guard.insert(workspace_id.to_string(), fresh);
        }
        Ok(())
    }

    /// Upserts a batch of sources into an existing v2 index in a single commit + manual reload.
    /// Returns `Ok(false)` if no valid v2 index exists yet (caller should trigger a full rebuild).
    pub fn index_sources_batch(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        sources: &[StudySource],
    ) -> Result<bool> {
        if sources.is_empty() {
            return Ok(true);
        }
        let Some(handle) = self.get_or_open(workspace_id, index_dir)? else {
            return Ok(false);
        };
        let _guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut writer = handle
            .index
            .writer::<TantivyDocument>(20_000_000)
            .context("创建索引写入器失败")?;
        for src in sources {
            let term = Term::from_field_text(handle.fields.source_id, &src.meta.id);
            writer.delete_term(term);
            for chunk in &src.chunks {
                writer.add_document(chunk_to_doc(handle.fields, chunk))?;
            }
        }
        writer.commit().context("批量提交 Tantivy 索引失败")?;
        drop(writer);
        handle
            .reader
            .reload()
            .context("重载 Tantivy IndexReader 失败")?;
        Ok(true)
    }

    /// Upserts a single source's chunks into an existing v2 index (delete by `source_id` + add + commit + reload).
    /// Returns `Ok(false)` if no valid v2 index exists yet.
    pub fn index_source_chunks(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        source: &StudySource,
    ) -> Result<bool> {
        self.index_sources_batch(workspace_id, index_dir, std::slice::from_ref(source))
    }

    /// Deletes all indexed chunks belonging to `source_id` in one commit + manual reload.
    pub fn delete_source_from_index(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        source_id: &str,
    ) -> Result<()> {
        let Some(handle) = self.get_or_open(workspace_id, index_dir)? else {
            return Ok(());
        };
        let _guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut writer = handle
            .index
            .writer::<TantivyDocument>(15_000_000)
            .context("创建索引写入器失败")?;
        let term = Term::from_field_text(handle.fields.source_id, source_id);
        writer.delete_term(term);
        writer.commit().context("提交删除资料索引失败")?;
        drop(writer);
        handle
            .reader
            .reload()
            .context("重载 Tantivy IndexReader 失败")?;
        Ok(())
    }

    /// Searches the cached v2 workspace index with `BooleanQuery` pre-filtering on `enabled_source_ids`.
    /// Returns `Ok(None)` if the index is missing or has an outdated schema version.
    pub fn search(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        enabled_source_ids: &[String],
        query: &str,
        limit: usize,
    ) -> Result<Option<Vec<RetrievedChunk>>> {
        if enabled_source_ids.is_empty() || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        let cleaned = sanitize_query_text(query);
        if cleaned.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let Some(handle) = self.get_or_open(workspace_id, index_dir)? else {
            return Ok(None);
        };
        let hits = handle.search_with_filter(enabled_source_ids, &cleaned, limit)?;
        Ok(Some(hits))
    }

    /// Fetches stored chunk documents by `chunk_id` directly from the cached index reader.
    pub fn fetch_chunks_by_ids(
        &self,
        workspace_id: &str,
        index_dir: &Path,
        chunk_ids: &[String],
    ) -> Result<HashMap<String, RetrievedChunk>> {
        let Some(handle) = self.get_or_open(workspace_id, index_dir)? else {
            return Ok(HashMap::new());
        };
        handle.fetch_chunks_by_ids(chunk_ids)
    }
}

/// Rebuilds the disposable per-workspace Tantivy + Jieba index directory from source chunks.
/// Safe to delete and regenerate at any time without risking source data or progress.
pub fn rebuild_workspace_index(index_dir: &Path, sources: &[StudySource]) -> Result<()> {
    let _ = WorkspaceIndexHandle::create_fresh(index_dir, sources)?;
    Ok(())
}

/// Searches the workspace's Tantivy + Jieba index, transparently rebuilding it if missing or stale.
pub fn search_workspace_index(
    index_dir: &Path,
    sources: &[StudySource],
    query: &str,
    only_enabled_for_ai: bool,
    limit: usize,
) -> Result<Vec<RetrievedChunk>> {
    if sources.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let cleaned_query = sanitize_query_text(query);
    if cleaned_query.is_empty() {
        return Ok(Vec::new());
    }

    let enabled_ids: Vec<String> = sources
        .iter()
        .filter(|s| !only_enabled_for_ai || s.meta.enabled_for_ai)
        .map(|s| s.meta.id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if enabled_ids.is_empty() {
        return Ok(Vec::new());
    }

    let handle = match WorkspaceIndexHandle::open_existing(index_dir)? {
        Some(h) => h,
        None => WorkspaceIndexHandle::create_fresh(index_dir, sources)?,
    };

    handle.search_with_filter(&enabled_ids, &cleaned_query, limit)
}

/// Strips Tantivy operator characters so natural Chinese/English questions never fail parsing.
fn sanitize_query_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(
            ch,
            ':' | '^'
                | '"'
                | '\\'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '+'
                | '-'
                | '!'
                | '*'
                | '?'
                | '~'
                | '/'
                | '，'
                | '。'
                | '？'
                | '！'
                | '；'
                | '：'
                | '、'
                | '（'
                | '）'
                | '“'
                | '”'
                | '《'
                | '》'
        ) || ch.is_ascii_punctuation()
        {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
