use crate::records::CitationRecord;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Pdf,
    Docx,
    Doc,
    Pptx,
    Ppt,
    Xlsx,
    Xls,
    Markdown,
    Text,
}

impl SourceKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "pdf" => Some(Self::Pdf),
            "docx" => Some(Self::Docx),
            "doc" => Some(Self::Doc),
            "pptx" => Some(Self::Pptx),
            "ppt" => Some(Self::Ppt),
            "xlsx" => Some(Self::Xlsx),
            "xls" => Some(Self::Xls),
            "md" | "markdown" => Some(Self::Markdown),
            "txt" => Some(Self::Text),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Docx => "DOCX",
            Self::Doc => "DOC",
            Self::Pptx => "PPTX",
            Self::Ppt => "PPT",
            Self::Xlsx => "XLSX",
            Self::Xls => "XLS",
            Self::Markdown => "MD",
            Self::Text => "TXT",
        }
    }

    pub fn is_supported_extension(path: &Path) -> bool {
        Self::from_path(path).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkAnchor {
    pub source_id: String,
    pub chunk_id: String,
    pub source_name: String,
    pub location: String,
    #[serde(default)]
    pub page_or_slide: Option<u32>,
    #[serde(default)]
    pub section_path: Vec<String>,
    #[serde(default)]
    pub char_range: (usize, usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLocationRef {
    pub source_id: String,
    pub chunk_id: String,
    pub source_name: String,
    pub location: String,
    #[serde(default)]
    pub quote: Option<String>,
}

impl From<&ChunkAnchor> for SourceLocationRef {
    fn from(anchor: &ChunkAnchor) -> Self {
        Self {
            source_id: anchor.source_id.clone(),
            chunk_id: anchor.chunk_id.clone(),
            source_name: anchor.source_name.clone(),
            location: anchor.location.clone(),
            quote: None,
        }
    }
}

impl TryFrom<&CitationRecord> for SourceLocationRef {
    type Error = anyhow::Error;

    fn try_from(citation: &CitationRecord) -> Result<Self> {
        let source_id = citation
            .source_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("引用记录缺少 source_id")?;
        let chunk_id = citation
            .chunk_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("引用记录缺少 chunk_id")?;
        Ok(Self {
            source_id: source_id.to_string(),
            chunk_id: chunk_id.to_string(),
            source_name: citation.source_name.clone(),
            location: citation.location.clone(),
            quote: (!citation.quote.trim().is_empty()).then(|| citation.quote.clone()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceChunk {
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    pub location: String,
    pub text: String,
    #[serde(default)]
    pub page_or_slide: Option<u32>,
    #[serde(default)]
    pub section_path: Vec<String>,
    #[serde(default)]
    pub char_range: (usize, usize),
}

impl SourceChunk {
    pub fn anchor(&self) -> ChunkAnchor {
        ChunkAnchor {
            source_id: self.source_id.clone(),
            chunk_id: self.id.clone(),
            source_name: self.source_name.clone(),
            location: self.location.clone(),
            page_or_slide: self.page_or_slide,
            section_path: self.section_path.clone(),
            char_range: self.char_range,
        }
    }

    pub fn location_ref(&self) -> SourceLocationRef {
        SourceLocationRef {
            source_id: self.source_id.clone(),
            chunk_id: self.id.clone(),
            source_name: self.source_name.clone(),
            location: self.location.clone(),
            quote: Some(truncate_quote(&self.text, 140)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudySourceMeta {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub kind: SourceKind,
    pub original_file_name: String,
    pub imported_at: DateTime<Utc>,
    pub chunk_count: usize,
    pub char_count: usize,
    #[serde(default = "default_true")]
    pub enabled_for_ai: bool,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default)]
    pub archived_filename: String,
    #[serde(default)]
    pub outline: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudySource {
    pub meta: StudySourceMeta,
    pub chunks: Vec<SourceChunk>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievedChunk {
    pub source_id: String,
    pub source_name: String,
    pub chunk_id: String,
    pub location: String,
    pub text: String,
    pub score: f32,
    #[serde(default)]
    pub page_or_slide: Option<u32>,
    #[serde(default)]
    pub section_path: Vec<String>,
}

impl RetrievedChunk {
    pub fn anchor(&self) -> ChunkAnchor {
        ChunkAnchor {
            source_id: self.source_id.clone(),
            chunk_id: self.chunk_id.clone(),
            source_name: self.source_name.clone(),
            location: self.location.clone(),
            page_or_slide: self.page_or_slide,
            section_path: self.section_path.clone(),
            char_range: (0, self.text.chars().count()),
        }
    }

    pub fn location_ref(&self) -> SourceLocationRef {
        SourceLocationRef {
            source_id: self.source_id.clone(),
            chunk_id: self.chunk_id.clone(),
            source_name: self.source_name.clone(),
            location: self.location.clone(),
            quote: Some(truncate_quote(&self.text, 140)),
        }
    }
}

const TARGET_CHUNK_CHARS: usize = 680;
const SOFT_MAX_CHUNK_CHARS: usize = 840;
const CHUNK_OVERLAP_CHARS: usize = 120;
const MAX_OUTLINE_ITEMS: usize = 48;

/// Computes lowercase SHA-256 hex digest using `sha2::Sha256`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Extracts a concise deduplicated document outline from parsed chunks.
pub fn extract_outline(chunks: &[SourceChunk]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut outline = Vec::new();
    for chunk in chunks {
        let item = if !chunk.section_path.is_empty() {
            chunk.section_path.join(" / ")
        } else {
            chunk.location.trim().to_string()
        };
        if !item.is_empty() && seen.insert(item.clone()) {
            outline.push(item);
            if outline.len() >= MAX_OUTLINE_ITEMS {
                break;
            }
        }
    }
    outline
}

/// Parses a PDF, Office document (DOCX/DOC/PPTX/PPT/XLSX/XLS), Markdown, or plain text file
/// into structured chunks with human-readable location labels (page / slide / sheet / section).
pub fn parse_study_material(
    path: &Path,
    source_id: &str,
    source_name: &str,
) -> Result<(SourceKind, Vec<SourceChunk>)> {
    let Some(kind) = SourceKind::from_path(path) else {
        bail!(
            "不支持的资料格式：{}（支持 PDF、DOCX、DOC、PPTX、PPT、XLSX、XLS、MD、TXT）",
            path.display()
        );
    };

    let mut chunks = Vec::new();
    match kind {
        SourceKind::Pdf => {
            let doc = unpdf::parse_file(path)
                .with_context(|| format!("解析 PDF 失败：{}", path.display()))?;
            for page in &doc.pages {
                let text = normalize_whitespace(&page.plain_text());
                if text.is_empty() {
                    continue;
                }
                let page_no = Some(page.number);
                let loc = format!("第 {} 页", page.number);
                split_semantic_chunks(
                    &mut chunks,
                    source_id,
                    source_name,
                    &loc,
                    page_no,
                    &[],
                    &text,
                );
            }
            if chunks.is_empty() {
                bail!("PDF 中未提取到文字内容（可能是纯图片扫描件，当前暂未内置 OCR）");
            }
        }
        SourceKind::Docx
        | SourceKind::Doc
        | SourceKind::Pptx
        | SourceKind::Ppt
        | SourceKind::Xlsx
        | SourceKind::Xls => {
            let doc = undoc::parse_file(path)
                .with_context(|| format!("解析 Office 文档失败：{}", path.display()))?;
            let render_opts = undoc::render::RenderOptions::default();
            let empty_resources = HashMap::new();

            for (ix, section) in doc.sections.iter().enumerate() {
                let rendered = undoc::render::render_section_to_string(
                    section,
                    section.index,
                    doc.format,
                    &render_opts,
                    &empty_resources,
                );
                let mut combined = normalize_whitespace(&rendered);
                if let Some(notes) = &section.notes {
                    let note_text: String = notes
                        .iter()
                        .map(|p| p.plain_text())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let note_clean = normalize_whitespace(&note_text);
                    if !note_clean.is_empty() {
                        if !combined.is_empty() {
                            combined.push_str("\n\n[备注] ");
                        }
                        combined.push_str(&note_clean);
                    }
                }
                if combined.is_empty() {
                    continue;
                }
                let (loc, page_or_slide, section_path) = match kind {
                    SourceKind::Pptx | SourceKind::Ppt => {
                        let slide_no = (ix + 1) as u32;
                        if let Some(name) = section.name.as_deref().filter(|s| !s.trim().is_empty())
                        {
                            let t = name.trim().to_string();
                            (format!("幻灯片 {slide_no} · {t}"), Some(slide_no), vec![t])
                        } else {
                            (format!("幻灯片 {slide_no}"), Some(slide_no), Vec::new())
                        }
                    }
                    SourceKind::Xlsx | SourceKind::Xls => {
                        let loc = section
                            .name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|n| format!("工作表 {}", n.trim()))
                            .unwrap_or_else(|| format!("工作表 {}", ix + 1));
                        let path = vec![loc.clone()];
                        (loc, None, path)
                    }
                    _ => {
                        let loc = section
                            .name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|| format!("第 {} 节", ix + 1));
                        let path = vec![loc.clone()];
                        (loc, None, path)
                    }
                };
                split_semantic_chunks(
                    &mut chunks,
                    source_id,
                    source_name,
                    &loc,
                    page_or_slide,
                    &section_path,
                    &combined,
                );
            }

            if chunks.is_empty() {
                let fallback = normalize_whitespace(&doc.plain_text());
                if !fallback.is_empty() {
                    split_semantic_chunks(
                        &mut chunks,
                        source_id,
                        source_name,
                        "正文",
                        None,
                        &[],
                        &fallback,
                    );
                }
            }
            if chunks.is_empty() {
                bail!("文档中未提取到有效文字内容：{}", path.display());
            }
        }
        SourceKind::Markdown | SourceKind::Text => {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("读取文本资料失败：{}", path.display()))?;
            let clean = raw.trim_start_matches('\u{feff}');
            let mut section_ix = 1usize;
            for block in split_markdown_sections(clean) {
                let text = normalize_markdown_preserving_blocks(&block.body);
                if text.is_empty() {
                    continue;
                }
                let loc = block
                    .section_path
                    .last()
                    .cloned()
                    .unwrap_or_else(|| format!("第 {section_ix} 节"));
                split_semantic_chunks(
                    &mut chunks,
                    source_id,
                    source_name,
                    &loc,
                    None,
                    &block.section_path,
                    &text,
                );
                section_ix += 1;
            }
            if chunks.is_empty() {
                bail!("文本资料内容为空");
            }
        }
    }

    Ok((kind, chunks))
}

struct MdSection {
    section_path: Vec<String>,
    body: String,
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn parse_atx_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return None;
    }
    let level = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    if title.is_empty() {
        None
    } else {
        Some((level, title.to_string()))
    }
}

fn split_markdown_sections(raw: &str) -> Vec<MdSection> {
    let mut sections = Vec::new();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut current_path: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut active_fence: Option<(char, usize)> = None;

    for line in raw.replace("\r\n", "\n").replace('\r', "\n").lines() {
        if let Some((f_ch, f_len)) = active_fence {
            buf.push_str(line);
            buf.push('\n');
            if let Some((c, len)) = fence_marker(line)
                && c == f_ch
                && len >= f_len
                && line.trim().chars().all(|x| x == f_ch)
            {
                active_fence = None;
            }
            continue;
        }

        if let Some(marker) = fence_marker(line) {
            active_fence = Some(marker);
            buf.push_str(line);
            buf.push('\n');
            continue;
        }

        if let Some((level, title)) = parse_atx_heading(line) {
            if !buf.trim().is_empty() {
                sections.push(MdSection {
                    section_path: current_path.clone(),
                    body: std::mem::take(&mut buf),
                });
            }
            while let Some((prev_level, _)) = heading_stack.last() {
                if *prev_level >= level {
                    heading_stack.pop();
                } else {
                    break;
                }
            }
            heading_stack.push((level, title));
            current_path = heading_stack.iter().map(|(_, t)| t.clone()).collect();
            continue;
        }

        buf.push_str(line);
        buf.push('\n');
    }

    if !buf.trim().is_empty() {
        sections.push(MdSection {
            section_path: current_path,
            body: buf,
        });
    }
    sections
}

fn normalize_markdown_preserving_blocks(text: &str) -> String {
    let mut out = Vec::new();
    let mut blank_streak = 0usize;
    let mut active_fence: Option<(char, usize)> = None;

    for line in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        if let Some((f_ch, f_len)) = active_fence {
            out.push(line.trim_end().to_string());
            if let Some((c, len)) = fence_marker(line)
                && c == f_ch
                && len >= f_len
                && line.trim().chars().all(|x| x == f_ch)
            {
                active_fence = None;
            }
            blank_streak = 0;
            continue;
        }

        if let Some(marker) = fence_marker(line) {
            active_fence = Some(marker);
            blank_streak = 0;
            out.push(line.trim_end().to_string());
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank_streak += 1;
            if blank_streak <= 1 && !out.is_empty() {
                out.push(String::new());
            }
        } else {
            blank_streak = 0;
            out.push(trimmed.to_string());
        }
    }
    out.join("\n").trim().to_string()
}

fn normalize_whitespace(text: &str) -> String {
    let mut out = Vec::new();
    let mut blank_streak = 0usize;
    for line in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let t = line.trim();
        if t.is_empty() {
            blank_streak += 1;
            if blank_streak <= 1 && !out.is_empty() {
                out.push(String::new());
            }
        } else {
            blank_streak = 0;
            out.push(t.to_string());
        }
    }
    out.join("\n").trim().to_string()
}

#[derive(Debug, Clone)]
struct SemanticBlock {
    text: String,
    /// Atomic blocks (fenced code blocks & markdown tables) should not be split mid-block.
    atomic: bool,
}

fn is_table_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.matches('|').count() >= 2
}

/// Splits section text into semantic blocks: fenced code blocks, Markdown tables, and paragraphs.
fn extract_semantic_blocks(text: &str) -> Vec<SemanticBlock> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block.
        if let Some((f_ch, f_len)) = fence_marker(line) {
            let mut buf = vec![line];
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                buf.push(l);
                i += 1;
                if let Some((c, len)) = fence_marker(l)
                    && c == f_ch
                    && len >= f_len
                    && l.trim().chars().all(|x| x == f_ch)
                {
                    break;
                }
            }
            blocks.push(SemanticBlock {
                text: buf.join("\n"),
                atomic: true,
            });
            continue;
        }

        // Markdown table block.
        if is_table_line(line) {
            let mut buf = vec![line];
            i += 1;
            while i < lines.len() && is_table_line(lines[i]) {
                buf.push(lines[i]);
                i += 1;
            }
            blocks.push(SemanticBlock {
                text: buf.join("\n"),
                atomic: true,
            });
            continue;
        }

        // Regular paragraph (up to blank line, fence, or table).
        let mut buf = vec![line];
        i += 1;
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty() || fence_marker(l).is_some() || is_table_line(l) {
                break;
            }
            buf.push(l);
            i += 1;
        }
        blocks.push(SemanticBlock {
            text: buf.join("\n"),
            atomic: false,
        });
    }

    blocks
}

fn split_into_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();

    for i in 0..len {
        let ch = chars[i];
        buf.push(ch);

        let is_cjk_end = matches!(ch, '。' | '！' | '？' | '；');
        let is_ascii_end = matches!(ch, '.' | '!' | '?')
            && (i + 1 == len
                || chars[i + 1].is_whitespace()
                || matches!(chars[i + 1], '"' | '\'' | ')' | ']' | '”' | '’' | '）'));
        // Avoid splitting decimal numbers like "3.14".
        let is_decimal = ch == '.'
            && i > 0
            && i + 1 < len
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit();

        if (is_cjk_end || (is_ascii_end && !is_decimal)) && !buf.trim().is_empty() {
            sentences.push(buf.trim().to_string());
            buf.clear();
        }
    }
    if !buf.trim().is_empty() {
        sentences.push(buf.trim().to_string());
    }
    sentences
}

fn split_long_sentence(sentence: &str, max_chars: usize) -> Vec<String> {
    let total = sentence.chars().count();
    if total <= max_chars {
        return vec![sentence.to_string()];
    }

    // Try splitting on whitespace first.
    let words: Vec<&str> = sentence.split_whitespace().collect();
    if words.len() > 1 {
        let mut parts = Vec::new();
        let mut cur = String::new();
        for w in words {
            let cur_len = cur.chars().count();
            let w_len = w.chars().count();
            if !cur.is_empty() && cur_len + 1 + w_len > max_chars {
                parts.push(std::mem::take(&mut cur));
            }
            if w_len > max_chars {
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
                let chars: Vec<char> = w.chars().collect();
                for slice in chars.chunks(max_chars) {
                    parts.push(slice.iter().collect());
                }
            } else {
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(w);
            }
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
        return parts;
    }

    // Fallback for giant unbroken CJK/token string: split at commas or char boundaries.
    let chars: Vec<char> = sentence.chars().collect();
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let end = (start + max_chars).min(chars.len());
        let mut cut = end;
        if end < chars.len() {
            // Prefer cutting after a comma or pause mark near the end.
            let search_floor = start + max_chars / 2;
            for k in (search_floor..end).rev() {
                if matches!(chars[k], '，' | '、' | ',' | '：' | ':') {
                    cut = k + 1;
                    break;
                }
            }
        }
        let piece: String = chars[start..cut].iter().collect();
        if !piece.trim().is_empty() {
            parts.push(piece.trim().to_string());
        }
        start = cut;
    }
    parts
}

/// Extracts ~120 chars of semantic overlap from the tail of the previous chunk,
/// preferring sentence or whitespace boundaries and skipping atomic code/table tails.
fn semantic_overlap_tail(prev_text: &str, max_overlap: usize) -> String {
    if prev_text.contains("```") || prev_text.contains("~~~") {
        return String::new();
    }
    let sentences = split_into_sentences(prev_text);
    if sentences.len() > 1 {
        let mut chosen: Vec<&str> = Vec::new();
        let mut len = 0usize;
        for s in sentences.iter().rev() {
            let slen = s.chars().count();
            if len + slen <= max_overlap + 40 || chosen.is_empty() && slen <= max_overlap + 80 {
                chosen.push(s.as_str());
                len += slen + 1;
            } else {
                break;
            }
        }
        if !chosen.is_empty() && len <= max_overlap + 80 {
            chosen.reverse();
            return chosen.join(" ");
        }
    }

    let chars: Vec<char> = prev_text.chars().collect();
    if chars.len() <= max_overlap {
        return prev_text.trim().to_string();
    }
    let mut start = chars.len() - max_overlap;
    // Try snapping forward to whitespace or punctuation so we don't start mid-word.
    let snap_limit = (start + 24).min(chars.len());
    for k in start..snap_limit {
        if chars[k].is_whitespace() || matches!(chars[k], '，' | '。' | '；' | ',' | '.') {
            start = (k + 1).min(chars.len());
            break;
        }
    }
    chars[start..].iter().collect::<String>().trim().to_string()
}

/// Semantically chunks a section of text while respecting fenced code blocks, Markdown tables,
/// paragraph and sentence boundaries, and applying ~120 char semantic overlap.
pub fn split_semantic_chunks(
    chunks: &mut Vec<SourceChunk>,
    source_id: &str,
    source_name: &str,
    location: &str,
    page_or_slide: Option<u32>,
    section_path: &[String],
    text: &str,
) {
    let trimmed_text = text.trim();
    if trimmed_text.is_empty() {
        return;
    }

    let total_chars = trimmed_text.chars().count();
    if total_chars <= SOFT_MAX_CHUNK_CHARS {
        let id = format!("{source_id}-c{:04}", chunks.len() + 1);
        chunks.push(SourceChunk {
            id,
            source_id: source_id.to_string(),
            source_name: source_name.to_string(),
            location: location.to_string(),
            text: trimmed_text.to_string(),
            page_or_slide,
            section_path: section_path.to_vec(),
            char_range: (0, total_chars),
        });
        return;
    }

    let raw_blocks = extract_semantic_blocks(trimmed_text);
    let mut units: Vec<(String, bool)> = Vec::new();
    for block in raw_blocks {
        let blen = block.text.chars().count();
        if block.atomic || blen <= TARGET_CHUNK_CHARS {
            units.push((block.text, block.atomic));
        } else {
            for sentence in split_into_sentences(&block.text) {
                for part in split_long_sentence(&sentence, TARGET_CHUNK_CHARS) {
                    units.push((part, false));
                }
            }
        }
    }

    let mut emitted_texts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_has_atomic = false;

    for (unit, is_atomic) in units {
        let unit_len = unit.chars().count();
        let cur_len = current.chars().count();

        if !current.is_empty() && cur_len + 2 + unit_len > TARGET_CHUNK_CHARS {
            // Allow slight overflow up to SOFT_MAX_CHUNK_CHARS to avoid tiny orphan chunks.
            if cur_len + 2 + unit_len > SOFT_MAX_CHUNK_CHARS || is_atomic {
                let finalized = std::mem::take(&mut current);
                let overlap = if current_has_atomic || is_atomic {
                    String::new()
                } else {
                    semantic_overlap_tail(&finalized, CHUNK_OVERLAP_CHARS)
                };
                emitted_texts.push(finalized);
                current_has_atomic = false;
                if !overlap.is_empty()
                    && overlap.chars().count() + 2 + unit_len <= SOFT_MAX_CHUNK_CHARS
                {
                    current = overlap;
                }
            }
        }

        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(&unit);
        current_has_atomic |= is_atomic;
    }

    if !current.trim().is_empty() {
        emitted_texts.push(current);
    }

    // Track approximate character offsets monotonically across the section.
    let mut cursor_chars = 0usize;
    for chunk_text in emitted_texts {
        let cleaned = chunk_text.trim().to_string();
        if cleaned.is_empty() {
            continue;
        }
        let len = cleaned.chars().count();
        let start = cursor_chars.min(total_chars);
        let end = (start + len).min(total_chars);
        cursor_chars = end.saturating_sub(CHUNK_OVERLAP_CHARS / 2);

        let id = format!("{source_id}-c{:04}", chunks.len() + 1);
        chunks.push(SourceChunk {
            id,
            source_id: source_id.to_string(),
            source_name: source_name.to_string(),
            location: location.to_string(),
            text: cleaned,
            page_or_slide,
            section_path: section_path.to_vec(),
            char_range: (start, end),
        });
    }
}

fn truncate_quote(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
