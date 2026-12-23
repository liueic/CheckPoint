use crate::fsrs::{FsrsCardState, FsrsRating};
use crate::materials::{
    RetrievedChunk, SourceKind, StudySource, StudySourceMeta, extract_outline,
    parse_study_material, sha256_hex,
};
use crate::records::{
    AiChatMessage, AiRole, BankProgressData, ChatThread, MockExamResult, QuestionProgress,
    safe_question_thread_id,
};
use crate::retriever::RetrieverCache;
use crate::schema::{Question, QuestionBank, QuestionBankMeta, parse_bank_json};
use crate::settings::AppSettings;
use crate::vectors;
use crate::workspace::{WorkspaceMeta, sanitize_folder_name, unique_folder_name};
use anyhow::{Context, Result, bail};
use chrono::{Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub type ExamOriginMap = HashMap<String, (String, String)>;

pub const DEFAULT_WORKSPACE_NAME: &str = "默认学科";
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupArchive {
    pub version: u32,
    pub exported_at: chrono::DateTime<Utc>,
    pub settings: AppSettings,
    #[serde(default)]
    pub workspaces: Vec<BackupWorkspaceEntry>,
    /// Legacy v1 backup format compatibility.
    #[serde(default)]
    pub banks: Vec<BackupBankEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupWorkspaceEntry {
    pub meta: WorkspaceMeta,
    #[serde(default)]
    pub banks: Vec<BackupBankEntry>,
    #[serde(default)]
    pub exam_history: Vec<MockExamResult>,
    #[serde(default)]
    pub sources: Vec<StudySource>,
    #[serde(default)]
    pub chat_threads: Vec<ChatThread>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupBankEntry {
    pub meta: QuestionBankMeta,
    pub questions: Vec<Question>,
    pub progress: BankProgressData,
}

#[derive(Debug, Clone, Default)]
pub struct FolderImportReport {
    pub imported_banks: Vec<QuestionBankMeta>,
    pub imported_sources: Vec<StudySourceMeta>,
    pub errors: Vec<String>,
}

enum WriteCommand {
    WriteDebounced {
        path: PathBuf,
        payload: String,
    },
    CancelPrefix {
        prefix: PathBuf,
        ack: mpsc::Sender<()>,
    },
    Flush {
        ack: mpsc::Sender<std::result::Result<(), String>>,
    },
    Shutdown {
        ack: mpsc::Sender<std::result::Result<(), String>>,
    },
}

fn spawn_storage_actor() -> (mpsc::Sender<WriteCommand>, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel::<WriteCommand>();
    let handle = thread::Builder::new()
        .name("checkpoint-storage-actor".to_string())
        .spawn(move || storage_actor_loop(rx))
        .expect("spawn checkpoint storage actor");
    (tx, handle)
}

fn flush_pending_map(
    pending: &mut HashMap<PathBuf, (String, Instant)>,
) -> std::result::Result<(), String> {
    let mut first_err: Option<String> = None;
    for (path, (payload, _)) in pending.drain() {
        if let Err(err) = write_bytes_atomic(&path, payload.as_bytes())
            && first_err.is_none()
        {
            first_err = Some(format!("{}: {err:#}", path.display()));
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn storage_actor_loop(rx: mpsc::Receiver<WriteCommand>) {
    let mut pending: HashMap<PathBuf, (String, Instant)> = HashMap::new();

    loop {
        let cmd = if pending.is_empty() {
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        } else {
            let now = Instant::now();
            let next_deadline = pending
                .values()
                .map(|(_, ts)| *ts + DEBOUNCE_WINDOW)
                .min()
                .unwrap_or(now);
            let wait = next_deadline.saturating_duration_since(now);
            match rx.recv_timeout(wait) {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let cutoff = Instant::now();
                    let ready: Vec<PathBuf> = pending
                        .iter()
                        .filter(|(_, (_, ts))| {
                            cutoff.saturating_duration_since(*ts) >= DEBOUNCE_WINDOW
                        })
                        .map(|(p, _)| p.clone())
                        .collect();
                    for path in ready {
                        if let Some((payload, _)) = pending.remove(&path) {
                            let _ = write_bytes_atomic(&path, payload.as_bytes());
                        }
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = flush_pending_map(&mut pending);
                    break;
                }
            }
        };

        match cmd {
            WriteCommand::WriteDebounced { path, payload } => {
                pending.insert(path, (payload, Instant::now()));
            }
            WriteCommand::CancelPrefix { prefix, ack } => {
                pending.retain(|p, _| !p.starts_with(&prefix));
                let _ = ack.send(());
            }
            WriteCommand::Flush { ack } => {
                let res = flush_pending_map(&mut pending);
                let _ = ack.send(res);
            }
            WriteCommand::Shutdown { ack } => {
                let res = flush_pending_map(&mut pending);
                let _ = ack.send(res);
                break;
            }
        }
    }
}

struct StoreInner {
    root: PathBuf,
    workspaces_cache: RwLock<Option<Vec<WorkspaceMeta>>>,
    /// Write-through cache for debounced writes so read-your-own-writes is always immediate.
    latest_cache: RwLock<HashMap<PathBuf, String>>,
    migrated_chat_workspaces: RwLock<HashSet<String>>,
    actor_tx: Mutex<Option<mpsc::Sender<WriteCommand>>>,
    actor_join: Mutex<Option<thread::JoinHandle<()>>>,
    retriever: RetrieverCache,
    vector_lock: Mutex<()>,
}

impl std::fmt::Debug for StoreInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreInner")
            .field("root", &self.root)
            .field("retriever", &self.retriever)
            .finish()
    }
}

impl Drop for StoreInner {
    fn drop(&mut self) {
        let tx = self.actor_tx.lock().ok().and_then(|mut g| g.take());
        if let Some(tx) = tx {
            let (ack_tx, ack_rx) = mpsc::channel();
            if tx.send(WriteCommand::Shutdown { ack: ack_tx }).is_ok() {
                let _ = ack_rx.recv();
            }
        }
        if let Ok(mut guard) = self.actor_join.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, Clone)]
pub struct LocalStore {
    inner: Arc<StoreInner>,
}

impl LocalStore {
    pub fn open_default() -> Result<Self> {
        let base = dirs::data_dir()
            .or_else(dirs::home_dir)
            .context("无法定位本机应用数据目录")?;
        Self::open_at(base.join("checkpoint"))
    }

    pub fn open_at(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(root.join("workspaces")).context("创建学科工作区目录失败")?;
        let (tx, join) = spawn_storage_actor();
        let inner = Arc::new(StoreInner {
            root,
            workspaces_cache: RwLock::new(None),
            latest_cache: RwLock::new(HashMap::new()),
            migrated_chat_workspaces: RwLock::new(HashSet::new()),
            actor_tx: Mutex::new(Some(tx)),
            actor_join: Mutex::new(Some(join)),
            retriever: RetrieverCache::new(),
            vector_lock: Mutex::new(()),
        });
        let store = Self { inner };
        store.migrate_legacy_if_needed()?;
        Ok(store)
    }

    pub fn root_dir(&self) -> &Path {
        &self.inner.root
    }

    /// Blocks until all pending debounced writes have been atomically persisted to disk.
    pub fn flush(&self) -> Result<()> {
        let tx = self
            .inner
            .actor_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(tx) = tx else {
            return Ok(());
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        tx.send(WriteCommand::Flush { ack: ack_tx })
            .context("发送刷盘指令失败")?;
        match ack_rx.recv().context("等待后台刷盘响应失败")? {
            Ok(()) => Ok(()),
            Err(msg) => bail!("后台刷盘失败：{msg}"),
        }
    }

    fn enqueue_debounced_json<T: Serialize + ?Sized>(
        &self,
        path: PathBuf,
        value: &T,
    ) -> Result<()> {
        let payload = serde_json::to_string_pretty(value).context("序列化 JSON 失败")?;
        if let Ok(mut cache) = self.inner.latest_cache.write() {
            cache.insert(path.clone(), payload.clone());
        }
        let tx = self
            .inner
            .actor_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tx) = tx
            && tx
                .send(WriteCommand::WriteDebounced {
                    path: path.clone(),
                    payload: payload.clone(),
                })
                .is_ok()
        {
            return Ok(());
        }
        write_bytes_atomic(&path, payload.as_bytes())
    }

    fn cancel_pending_prefix(&self, prefix: &Path) {
        if let Ok(mut cache) = self.inner.latest_cache.write() {
            cache.retain(|k, _| !k.starts_with(prefix));
        }
        let tx = self
            .inner
            .actor_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tx) = tx {
            let (ack_tx, ack_rx) = mpsc::channel();
            if tx
                .send(WriteCommand::CancelPrefix {
                    prefix: prefix.to_path_buf(),
                    ack: ack_tx,
                })
                .is_ok()
            {
                let _ = ack_rx.recv();
            }
        }
    }

    fn clear_cache_prefix(&self, prefix: &Path) {
        if let Ok(mut cache) = self.inner.latest_cache.write() {
            cache.retain(|k, _| !k.starts_with(prefix));
        }
    }

    fn read_cached_or_disk(&self, path: &Path) -> Option<String> {
        if let Ok(cache) = self.inner.latest_cache.read()
            && let Some(val) = cache.get(path)
        {
            return Some(val.clone());
        }
        fs::read_to_string(path).ok()
    }

    fn settings_path(&self) -> PathBuf {
        self.inner.root.join("settings.json")
    }

    fn workspaces_root(&self) -> PathBuf {
        self.inner.root.join("workspaces")
    }

    fn workspaces_index_path(&self) -> PathBuf {
        self.inner.root.join("workspaces.json")
    }

    fn legacy_index_path(&self) -> PathBuf {
        self.inner.root.join("index.json")
    }

    fn legacy_banks_dir(&self) -> PathBuf {
        self.inner.root.join("banks")
    }

    fn legacy_progress_dir(&self) -> PathBuf {
        self.inner.root.join("progress")
    }

    pub fn workspace_dir_for(&self, meta: &WorkspaceMeta) -> PathBuf {
        self.workspaces_root().join(&meta.folder_name)
    }

    pub fn workspace_dir(&self, workspace_id: &str) -> Result<PathBuf> {
        let meta = self.find_workspace(workspace_id)?;
        Ok(self.workspace_dir_for(&meta))
    }

    fn ws_banks_index_path(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("banks.json")
    }

    fn ws_bank_path(&self, ws_dir: &Path, bank_id: &str) -> PathBuf {
        ws_dir.join("banks").join(format!("{bank_id}.json"))
    }

    fn ws_progress_path(&self, ws_dir: &Path, bank_id: &str) -> PathBuf {
        ws_dir.join("progress").join(format!("{bank_id}.json"))
    }

    fn ws_exam_history_path(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("exams").join("history.json")
    }

    fn ws_sources_index_path(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("sources.json")
    }

    fn ws_source_path(&self, ws_dir: &Path, source_id: &str) -> PathBuf {
        ws_dir.join("sources").join(format!("{source_id}.json"))
    }

    fn ws_source_files_dir(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("sources").join("files")
    }

    fn ws_index_dir(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join(".index")
    }

    fn ws_vectors_path(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("vectors").join("embeddings.bin")
    }

    fn ws_chats_dir(&self, ws_dir: &Path) -> PathBuf {
        ws_dir.join("chats")
    }

    fn ws_chat_thread_path(&self, ws_dir: &Path, thread_id: &str) -> Result<PathBuf> {
        validate_safe_thread_id(thread_id)?;
        Ok(self.ws_chats_dir(ws_dir).join(format!("{thread_id}.json")))
    }

    fn ensure_workspace_dirs(&self, ws_dir: &Path) -> Result<()> {
        fs::create_dir_all(ws_dir.join("banks"))?;
        fs::create_dir_all(ws_dir.join("progress"))?;
        fs::create_dir_all(ws_dir.join("exams"))?;
        fs::create_dir_all(ws_dir.join("chats"))?;
        fs::create_dir_all(ws_dir.join("vectors"))?;
        fs::create_dir_all(self.ws_source_files_dir(ws_dir))?;
        Ok(())
    }

    /// Migrates pre-workspace flat `<root>/index.json`, `banks/`, and `progress/` into a
    /// physical `workspaces/默认学科/` folder without losing any records.
    fn migrate_legacy_if_needed(&self) -> Result<()> {
        let legacy_idx = self.legacy_index_path();
        if !legacy_idx.exists() {
            return Ok(());
        }
        let existing_ws = self.list_workspaces().unwrap_or_default();
        if !existing_ws.is_empty() {
            return Ok(());
        }

        let raw = fs::read_to_string(&legacy_idx).context("读取旧版题库索引失败")?;
        let mut legacy_metas: Vec<QuestionBankMeta> =
            serde_json::from_str(&raw).unwrap_or_default();

        if legacy_metas.is_empty() {
            let _ = fs::rename(&legacy_idx, self.inner.root.join("index.json.migrated"));
            return Ok(());
        }

        let ws = self.create_workspace(DEFAULT_WORKSPACE_NAME, "从旧版扁平题库自动迁移")?;
        let ws_dir = self.workspace_dir_for(&ws);
        self.ensure_workspace_dirs(&ws_dir)?;

        for meta in &mut legacy_metas {
            meta.workspace_id = ws.id.clone();
            let old_bank = self.legacy_banks_dir().join(format!("{}.json", meta.id));
            if old_bank.exists() {
                let _ = fs::copy(&old_bank, self.ws_bank_path(&ws_dir, &meta.id));
            }
            let old_prog = self.legacy_progress_dir().join(format!("{}.json", meta.id));
            if old_prog.exists() {
                let _ = fs::copy(&old_prog, self.ws_progress_path(&ws_dir, &meta.id));
            }
        }
        write_json_atomic(&self.ws_banks_index_path(&ws_dir), &legacy_metas)?;
        let _ = fs::rename(&legacy_idx, self.inner.root.join("index.json.migrated"));
        Ok(())
    }

    // ---------- Settings ----------

    pub fn load_settings(&self) -> AppSettings {
        let path = self.settings_path();
        self.read_cached_or_disk(&path)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.enqueue_debounced_json(self.settings_path(), settings)
    }

    // ---------- Workspaces (Physical Subject Folders) ----------

    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceMeta>> {
        if let Ok(guard) = self.inner.workspaces_cache.read()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }
        let path = self.workspaces_index_path();
        let metas = if !path.exists() {
            Vec::new()
        } else {
            let raw = fs::read_to_string(&path).context("读取学科索引失败")?;
            serde_json::from_str(&raw).context("解析学科索引失败")?
        };
        if let Ok(mut guard) = self.inner.workspaces_cache.write() {
            *guard = Some(metas.clone());
        }
        Ok(metas)
    }

    fn save_workspaces_index(&self, metas: &[WorkspaceMeta]) -> Result<()> {
        write_json_atomic(&self.workspaces_index_path(), metas)?;
        if let Ok(mut guard) = self.inner.workspaces_cache.write() {
            *guard = Some(metas.to_vec());
        }
        Ok(())
    }

    pub fn find_workspace(&self, workspace_id: &str) -> Result<WorkspaceMeta> {
        self.list_workspaces()?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .with_context(|| format!("找不到学科：{workspace_id}"))
    }

    pub fn ensure_default_workspace(&self) -> Result<WorkspaceMeta> {
        if let Some(first) = self.list_workspaces()?.into_iter().next() {
            return Ok(first);
        }
        self.create_workspace(DEFAULT_WORKSPACE_NAME, "")
    }

    pub fn create_workspace(&self, name: &str, description: &str) -> Result<WorkspaceMeta> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("学科名称不能为空");
        }
        let mut metas = self.list_workspaces()?;
        let existing_folders: HashSet<String> =
            metas.iter().map(|m| m.folder_name.clone()).collect();
        let folder_name = unique_folder_name(trimmed, &existing_folders);

        let meta = WorkspaceMeta {
            id: Uuid::new_v4().to_string(),
            name: trimmed.to_string(),
            folder_name,
            description: description.trim().to_string(),
            created_at: Utc::now(),
        };

        let ws_dir = self.workspace_dir_for(&meta);
        self.ensure_workspace_dirs(&ws_dir)?;
        write_json_atomic(&ws_dir.join("workspace.json"), &meta)?;
        write_json_atomic(
            &self.ws_banks_index_path(&ws_dir),
            &Vec::<QuestionBankMeta>::new(),
        )?;
        write_json_atomic(
            &self.ws_sources_index_path(&ws_dir),
            &Vec::<StudySourceMeta>::new(),
        )?;

        metas.push(meta.clone());
        self.save_workspaces_index(&metas)?;
        Ok(meta)
    }

    pub fn rename_workspace(&self, workspace_id: &str, new_name: &str) -> Result<WorkspaceMeta> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            bail!("学科名称不能为空");
        }
        self.flush()?;
        self.inner.retriever.evict_workspace(workspace_id);

        let mut metas = self.list_workspaces()?;
        let existing_folders: HashSet<String> = metas
            .iter()
            .filter(|m| m.id != workspace_id)
            .map(|m| m.folder_name.clone())
            .collect();

        let Some(pos) = metas.iter().position(|m| m.id == workspace_id) else {
            bail!("找不到学科：{workspace_id}");
        };

        let old_dir = self.workspace_dir_for(&metas[pos]);
        self.clear_cache_prefix(&old_dir);
        let desired_folder = sanitize_folder_name(trimmed);
        let next_folder = if desired_folder == metas[pos].folder_name {
            desired_folder
        } else {
            unique_folder_name(trimmed, &existing_folders)
        };
        let new_dir = self.workspaces_root().join(&next_folder);

        if old_dir != new_dir && old_dir.exists() {
            fs::rename(&old_dir, &new_dir).context("重命名学科文件夹失败")?;
        }
        metas[pos].name = trimmed.to_string();
        metas[pos].folder_name = next_folder;
        let updated = metas[pos].clone();
        write_json_atomic(&new_dir.join("workspace.json"), &updated)?;
        self.save_workspaces_index(&metas)?;
        Ok(updated)
    }

    pub fn delete_workspace(&self, workspace_id: &str) -> Result<()> {
        self.flush()?;
        self.inner.retriever.evict_workspace(workspace_id);

        let mut metas = self.list_workspaces()?;
        let Some(meta) = metas.iter().find(|m| m.id == workspace_id).cloned() else {
            return Ok(());
        };
        let ws_dir = self.workspace_dir_for(&meta);
        self.cancel_pending_prefix(&ws_dir);
        if let Ok(mut migrated) = self.inner.migrated_chat_workspaces.write() {
            migrated.remove(workspace_id);
        }

        metas.retain(|m| m.id != workspace_id);
        self.save_workspaces_index(&metas)?;
        if ws_dir.exists() {
            let _ = fs::remove_dir_all(ws_dir);
        }
        Ok(())
    }

    // ---------- Banks within Workspaces ----------

    pub fn list_banks_in_workspace(&self, workspace_id: &str) -> Result<Vec<QuestionBankMeta>> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let path = self.ws_banks_index_path(&ws_dir);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path).context("读取学科题库索引失败")?;
        let mut metas: Vec<QuestionBankMeta> =
            serde_json::from_str(&raw).context("解析学科题库索引失败")?;
        for m in &mut metas {
            if m.workspace_id.is_empty() {
                m.workspace_id = workspace_id.to_string();
            }
        }
        Ok(metas)
    }

    fn save_workspace_banks_index(&self, ws_dir: &Path, metas: &[QuestionBankMeta]) -> Result<()> {
        write_json_atomic(&self.ws_banks_index_path(ws_dir), metas)
    }

    pub fn load_bank_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
    ) -> Result<QuestionBank> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let metas = self.list_banks_in_workspace(workspace_id)?;
        let meta = metas
            .into_iter()
            .find(|m| m.id == bank_id)
            .with_context(|| format!("找不到题库：{bank_id}"))?;
        let raw =
            fs::read_to_string(self.ws_bank_path(&ws_dir, bank_id)).context("读取题库文件失败")?;
        let questions: Vec<Question> = serde_json::from_str(&raw).context("解析题库内容失败")?;
        Ok(QuestionBank::new(meta, questions))
    }

    pub fn import_bank_file_into_workspace(
        &self,
        workspace_id: &str,
        path: &Path,
        custom_name: Option<String>,
    ) -> Result<QuestionBank> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("读取文件失败：{}", path.display()))?;
        let default_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名题库")
            .to_string();
        let name = custom_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(default_name);
        self.import_bank_str_into_workspace(
            workspace_id,
            name,
            &raw,
            Some(path.display().to_string()),
        )
    }

    pub fn import_bank_str_into_workspace(
        &self,
        workspace_id: &str,
        fallback_name: String,
        raw: &str,
        source_file: Option<String>,
    ) -> Result<QuestionBank> {
        let parsed = parse_bank_json(raw)?;
        let name = parsed
            .suggested_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(fallback_name);
        self.save_questions_as_bank(
            workspace_id,
            name,
            parsed.description,
            parsed.questions,
            source_file,
        )
    }

    pub fn save_questions_as_bank(
        &self,
        workspace_id: &str,
        name: String,
        description: String,
        questions: Vec<Question>,
        source_file: Option<String>,
    ) -> Result<QuestionBank> {
        if questions.is_empty() {
            bail!("题库不能为空");
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;
        let bank_id = Uuid::new_v4().to_string();

        let meta = QuestionBankMeta {
            id: bank_id.clone(),
            workspace_id: workspace_id.to_string(),
            name: if name.trim().is_empty() {
                "未命名题库".to_string()
            } else {
                name.trim().to_string()
            },
            description,
            source_file,
            imported_at: Utc::now(),
            question_count: questions.len(),
        };

        write_json_atomic(&self.ws_bank_path(&ws_dir, &bank_id), &questions)?;

        let mut metas = self.list_banks_in_workspace(workspace_id)?;
        metas.insert(0, meta.clone());
        self.save_workspace_banks_index(&ws_dir, &metas)?;

        let progress = BankProgressData::new(&bank_id);
        write_json_atomic(&self.ws_progress_path(&ws_dir, &bank_id), &progress)?;

        Ok(QuestionBank::new(meta, questions))
    }

    /// Appends validated questions to an existing bank, deduplicating IDs and updating counts.
    pub fn append_questions_to_bank_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
        mut questions: Vec<Question>,
    ) -> Result<QuestionBank> {
        if questions.is_empty() {
            return self.load_bank_in_workspace(workspace_id, bank_id);
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        let mut bank = self.load_bank_in_workspace(workspace_id, bank_id)?;
        let mut seen_ids: HashSet<String> = bank.questions.iter().map(|q| q.id.clone()).collect();
        let start_num = bank.questions.len();

        for (offset, q) in questions.iter_mut().enumerate() {
            let mut candidate = q.id.trim().to_string();
            if candidate.is_empty() {
                candidate = format!("Q{:04}", start_num + offset + 1);
            }
            if seen_ids.contains(&candidate) {
                let mut suffix = 2usize;
                loop {
                    let next = format!("{candidate}_{suffix}");
                    if !seen_ids.contains(&next) {
                        candidate = next;
                        break;
                    }
                    suffix += 1;
                }
            }
            seen_ids.insert(candidate.clone());
            q.id = candidate;
        }

        bank.questions.extend(questions);
        bank.meta.question_count = bank.questions.len();
        bank.rebuild_index();
        bank.bump_revision();

        write_json_atomic(&self.ws_bank_path(&ws_dir, bank_id), &bank.questions)?;
        let mut metas = self.list_banks_in_workspace(workspace_id)?;
        if let Some(m) = metas.iter_mut().find(|m| m.id == bank_id) {
            m.question_count = bank.meta.question_count;
        }
        self.save_workspace_banks_index(&ws_dir, &metas)?;

        Ok(bank)
    }

    pub fn rename_bank_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
        new_name: String,
    ) -> Result<()> {
        let trimmed = new_name.trim().to_string();
        if trimmed.is_empty() {
            bail!("题库名称不能为空");
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        let mut metas = self.list_banks_in_workspace(workspace_id)?;
        let Some(meta) = metas.iter_mut().find(|m| m.id == bank_id) else {
            bail!("找不到题库：{bank_id}");
        };
        meta.name = trimmed;
        self.save_workspace_banks_index(&ws_dir, &metas)
    }

    pub fn delete_bank_in_workspace(&self, workspace_id: &str, bank_id: &str) -> Result<()> {
        self.flush()?;
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.cancel_pending_prefix(&self.ws_progress_path(&ws_dir, bank_id));
        let mut metas = self.list_banks_in_workspace(workspace_id)?;
        metas.retain(|m| m.id != bank_id);
        self.save_workspace_banks_index(&ws_dir, &metas)?;
        let _ = fs::remove_file(self.ws_bank_path(&ws_dir, bank_id));
        let _ = fs::remove_file(self.ws_progress_path(&ws_dir, bank_id));
        Ok(())
    }

    /// Recursively imports all `.json` question banks and supported study materials
    /// (PDF / DOCX / DOC / PPTX / PPT / XLSX / XLS / MD / TXT) from a local folder into a workspace.
    /// Indexes all newly imported sources into Tantivy in a SINGLE batch commit at the end.
    pub fn import_folder_into_workspace(
        &self,
        workspace_id: &str,
        folder: &Path,
    ) -> Result<FolderImportReport> {
        if !folder.is_dir() {
            bail!("选择的路径不是文件夹：{}", folder.display());
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        let mut report = FolderImportReport::default();
        let mut files = Vec::new();
        collect_files_recursive(folder, &mut files);
        files.sort();

        let mut newly_imported_sources: Vec<StudySource> = Vec::new();

        for path in files {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "json" {
                match self.import_bank_file_into_workspace(workspace_id, &path, None) {
                    Ok(bank) => report.imported_banks.push(bank.meta),
                    Err(err) => report.errors.push(format!(
                        "{}：{err}",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("JSON")
                    )),
                }
            } else if SourceKind::is_supported_extension(&path) {
                match self.import_source_file_without_indexing(workspace_id, &path) {
                    Ok((src, is_new)) => {
                        report.imported_sources.push(src.meta.clone());
                        if is_new {
                            newly_imported_sources.push(src);
                        }
                    }
                    Err(err) => report.errors.push(format!(
                        "{}：{err}",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("资料")
                    )),
                }
            }
        }

        if !newly_imported_sources.is_empty() {
            let index_dir = self.ws_index_dir(&ws_dir);
            if !self.inner.retriever.index_sources_batch(
                workspace_id,
                &index_dir,
                &newly_imported_sources,
            )? {
                let all = self.load_all_sources(workspace_id)?;
                self.inner
                    .retriever
                    .rebuild_workspace(workspace_id, &index_dir, &all)?;
            }
        }

        Ok(report)
    }

    /// Builds a combined question pool across selected banks in a workspace (empty = all banks).
    /// Returns the combined `QuestionBank` plus a map from composite question ID to
    /// `(origin_bank_id, origin_question_id)` so answers and wrong books route cleanly.
    pub fn build_workspace_exam_pool(
        &self,
        workspace_id: &str,
        bank_ids: &[String],
    ) -> Result<(QuestionBank, ExamOriginMap)> {
        let ws = self.find_workspace(workspace_id)?;
        let all_banks = self.list_banks_in_workspace(workspace_id)?;
        let filter: HashSet<&str> = bank_ids.iter().map(String::as_str).collect();
        let selected: Vec<QuestionBankMeta> = all_banks
            .into_iter()
            .filter(|b| filter.is_empty() || filter.contains(b.id.as_str()))
            .collect();

        let mut questions = Vec::new();
        let mut origin_map = HashMap::new();
        let multi_bank = selected.len() > 1;

        for meta in &selected {
            let Ok(bank) = self.load_bank_in_workspace(workspace_id, &meta.id) else {
                continue;
            };
            for mut q in bank.questions {
                let orig_qid = q.id.clone();
                let composite_id = if multi_bank {
                    format!("{}::{}", meta.id, orig_qid)
                } else {
                    orig_qid.clone()
                };
                origin_map.insert(composite_id.clone(), (meta.id.clone(), orig_qid));
                q.id = composite_id;
                if multi_bank && !q.source.contains(&meta.name) {
                    q.source = if q.source.is_empty() {
                        meta.name.clone()
                    } else {
                        format!("{} · {}", meta.name, q.source)
                    };
                }
                questions.push(q);
            }
        }

        let pool = QuestionBank::new(
            QuestionBankMeta {
                id: format!("ws-pool-{}", ws.id),
                workspace_id: ws.id,
                name: ws.name,
                description: ws.description,
                source_file: None,
                imported_at: Utc::now(),
                question_count: questions.len(),
            },
            questions,
        );
        Ok((pool, origin_map))
    }

    // ---------- Progress & Subject Exam History ----------

    pub fn load_progress_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
    ) -> BankProgressData {
        let Ok(ws_dir) = self.workspace_dir(workspace_id) else {
            return BankProgressData::new(bank_id);
        };
        let path = self.ws_progress_path(&ws_dir, bank_id);
        self.read_cached_or_disk(&path)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| BankProgressData::new(bank_id))
    }

    pub fn save_progress_in_workspace(
        &self,
        workspace_id: &str,
        progress: &BankProgressData,
    ) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let path = self.ws_progress_path(&ws_dir, &progress.bank_id);
        self.enqueue_debounced_json(path, progress)
    }

    pub fn record_answer_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
        selected: Vec<String>,
        is_correct: bool,
        mastery_streak: u32,
    ) -> Result<()> {
        let now = Utc::now();
        let entry = progress
            .questions
            .entry(question_id.to_string())
            .or_insert_with(|| QuestionProgress::new(question_id));
        entry.apply_attempt(selected, is_correct, mastery_streak, now);
        progress.last_question_id = Some(question_id.to_string());
        let date_key = Local::now().format("%Y-%m-%d").to_string();
        progress.record_daily(&date_key, is_correct);
        self.save_progress_in_workspace(workspace_id, progress)
    }

    pub fn record_fsrs_rating_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
        prior_state: Option<FsrsCardState>,
        rating: FsrsRating,
    ) -> Result<()> {
        let now = Utc::now();
        let entry = progress
            .questions
            .entry(question_id.to_string())
            .or_insert_with(|| QuestionProgress::new(question_id));
        entry.apply_fsrs_rating(prior_state, rating, now);
        self.save_progress_in_workspace(workspace_id, progress)
    }

    pub fn load_workspace_exam_history(&self, workspace_id: &str) -> Vec<MockExamResult> {
        let Ok(ws_dir) = self.workspace_dir(workspace_id) else {
            return Vec::new();
        };
        let path = self.ws_exam_history_path(&ws_dir);
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Persists a subject-level mock exam result into `exams/history.json` and updates each
    /// originating bank's progress/wrong book.
    pub fn record_workspace_exam_result(
        &self,
        workspace_id: &str,
        fallback_bank_id: Option<&str>,
        result: MockExamResult,
        mastery_streak: u32,
    ) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;
        let now = Utc::now();
        let date_key = Local::now().format("%Y-%m-%d").to_string();

        let mut progress_cache: HashMap<String, BankProgressData> = HashMap::new();

        for rec in &result.records {
            if rec.selected.is_empty() {
                continue;
            }
            let target_bank = rec
                .source_bank_id
                .as_deref()
                .or(fallback_bank_id)
                .map(ToString::to_string);
            let target_qid = rec
                .source_question_id
                .as_deref()
                .unwrap_or(rec.question_id.as_str())
                .to_string();

            let Some(bank_id) = target_bank else {
                continue;
            };
            let progress = progress_cache
                .entry(bank_id.clone())
                .or_insert_with(|| self.load_progress_in_workspace(workspace_id, &bank_id));
            let entry = progress
                .questions
                .entry(target_qid.clone())
                .or_insert_with(|| QuestionProgress::new(&target_qid));
            entry.apply_attempt(rec.selected.clone(), rec.is_correct, mastery_streak, now);
            progress.record_daily(&date_key, rec.is_correct);
        }

        for progress in progress_cache.values() {
            self.save_progress_in_workspace(workspace_id, progress)?;
        }

        let mut history = self.load_workspace_exam_history(workspace_id);
        history.insert(0, result);
        write_json_atomic(&self.ws_exam_history_path(&ws_dir), &history)
    }

    pub fn reset_bank_progress_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
    ) -> Result<BankProgressData> {
        let fresh = BankProgressData::new(bank_id);
        self.save_progress_in_workspace(workspace_id, &fresh)?;
        Ok(fresh)
    }

    pub fn export_wrong_questions_json_in_workspace(
        &self,
        workspace_id: &str,
        bank_id: &str,
        dest: &Path,
    ) -> Result<usize> {
        self.flush()?;
        let bank = self.load_bank_in_workspace(workspace_id, bank_id)?;
        let progress = self.load_progress_in_workspace(workspace_id, bank_id);
        let wrong_ids: HashSet<String> = progress.wrong_question_ids().into_iter().collect();
        let wrong_questions: Vec<&Question> = bank
            .questions
            .iter()
            .filter(|q| wrong_ids.contains(&q.id))
            .collect();
        let count = wrong_questions.len();
        write_json_atomic(dest, &wrong_questions)?;
        Ok(count)
    }

    // ---------- Study Sources, Tantivy+Jieba Cache & Vectors ----------

    pub fn list_sources(&self, workspace_id: &str) -> Result<Vec<StudySourceMeta>> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let path = self.ws_sources_index_path(&ws_dir);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path).context("读取学习资料索引失败")?;
        let metas: Vec<StudySourceMeta> =
            serde_json::from_str(&raw).context("解析学习资料索引失败")?;
        Ok(metas)
    }

    fn save_sources_index(&self, ws_dir: &Path, metas: &[StudySourceMeta]) -> Result<()> {
        write_json_atomic(&self.ws_sources_index_path(ws_dir), metas)
    }

    pub fn load_source(&self, workspace_id: &str, source_id: &str) -> Result<StudySource> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let raw = fs::read_to_string(self.ws_source_path(&ws_dir, source_id))
            .context("读取资料解析内容失败")?;
        serde_json::from_str(&raw).context("解析资料分块 JSON 失败")
    }

    pub fn load_all_sources(&self, workspace_id: &str) -> Result<Vec<StudySource>> {
        let metas = self.list_sources(workspace_id)?;
        let mut out = Vec::with_capacity(metas.len());
        for m in metas {
            if let Ok(mut src) = self.load_source(workspace_id, &m.id) {
                src.meta = m;
                out.push(src);
            }
        }
        Ok(out)
    }

    pub fn source_archived_file_path(
        &self,
        workspace_id: &str,
        source_id: &str,
    ) -> Result<Option<PathBuf>> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let files_dir = self.ws_source_files_dir(&ws_dir);
        let metas = self.list_sources(workspace_id)?;
        if let Some(meta) = metas.into_iter().find(|m| m.id == source_id)
            && !meta.archived_filename.is_empty()
        {
            let candidate = files_dir.join(&meta.archived_filename);
            if candidate.exists() {
                return Ok(Some(candidate));
            }
        }
        let prefix = format!("{}_", &source_id[..source_id.len().min(8)]);
        if let Ok(entries) = fs::read_dir(&files_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && name.starts_with(&prefix)
                {
                    return Ok(Some(entry.path()));
                }
            }
        }
        Ok(None)
    }

    fn import_source_file_without_indexing(
        &self,
        workspace_id: &str,
        path: &Path,
    ) -> Result<(StudySource, bool)> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;

        let raw_bytes =
            fs::read(path).with_context(|| format!("读取资料文件失败：{}", path.display()))?;
        let content_hash = sha256_hex(&raw_bytes);

        // Deduplicate by content_hash within the workspace.
        let mut metas = self.list_sources(workspace_id)?;
        if let Some(existing_meta) = metas
            .iter()
            .find(|m| !m.content_hash.is_empty() && m.content_hash == content_hash)
            .cloned()
            && let Ok(existing_src) = self.load_source(workspace_id, &existing_meta.id)
        {
            return Ok((existing_src, false));
        }

        let orig_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("material")
            .to_string();
        let display_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&orig_name)
            .to_string();

        let source_id = Uuid::new_v4().to_string();
        let (kind, chunks) = parse_study_material(path, &source_id, &display_name)?;
        let char_count: usize = chunks.iter().map(|c| c.text.chars().count()).sum();
        let outline = extract_outline(&chunks);

        // Keep an unmodified copy of the original file inside the subject folder.
        let safe_copy_name = format!("{}_{}", &source_id[..8], orig_name);
        let archived_filename = if fs::copy(
            path,
            self.ws_source_files_dir(&ws_dir).join(&safe_copy_name),
        )
        .is_ok()
        {
            safe_copy_name
        } else {
            String::new()
        };

        let meta = StudySourceMeta {
            id: source_id.clone(),
            workspace_id: workspace_id.to_string(),
            name: display_name,
            kind,
            original_file_name: orig_name,
            imported_at: Utc::now(),
            chunk_count: chunks.len(),
            char_count,
            enabled_for_ai: true,
            content_hash,
            archived_filename,
            outline,
        };
        let source = StudySource {
            meta: meta.clone(),
            chunks,
        };

        write_json_atomic(&self.ws_source_path(&ws_dir, &source_id), &source)?;
        metas.insert(0, meta);
        self.save_sources_index(&ws_dir, &metas)?;

        Ok((source, true))
    }

    pub fn import_source_file(&self, workspace_id: &str, path: &Path) -> Result<StudySource> {
        let (source, is_new) = self.import_source_file_without_indexing(workspace_id, path)?;
        if is_new {
            let ws_dir = self.workspace_dir(workspace_id)?;
            let index_dir = self.ws_index_dir(&ws_dir);
            if !self
                .inner
                .retriever
                .index_source_chunks(workspace_id, &index_dir, &source)?
            {
                let all = self.load_all_sources(workspace_id)?;
                self.inner
                    .retriever
                    .rebuild_workspace(workspace_id, &index_dir, &all)?;
            }
        }
        Ok(source)
    }

    pub fn set_source_enabled(
        &self,
        workspace_id: &str,
        source_id: &str,
        enabled: bool,
    ) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let mut metas = self.list_sources(workspace_id)?;
        let Some(meta) = metas.iter_mut().find(|m| m.id == source_id) else {
            bail!("找不到资料：{source_id}");
        };
        meta.enabled_for_ai = enabled;
        self.save_sources_index(&ws_dir, &metas)?;
        if let Ok(mut src) = self.load_source(workspace_id, source_id) {
            src.meta.enabled_for_ai = enabled;
            write_json_atomic(&self.ws_source_path(&ws_dir, source_id), &src)?;
        }
        Ok(())
    }

    pub fn delete_source(&self, workspace_id: &str, source_id: &str) -> Result<()> {
        self.flush()?;
        let ws_dir = self.workspace_dir(workspace_id)?;
        let mut metas = self.list_sources(workspace_id)?;
        let archived = metas
            .iter()
            .find(|m| m.id == source_id)
            .map(|m| m.archived_filename.clone())
            .unwrap_or_default();
        metas.retain(|m| m.id != source_id);
        self.save_sources_index(&ws_dir, &metas)?;
        let _ = fs::remove_file(self.ws_source_path(&ws_dir, source_id));

        if !archived.is_empty() {
            let _ = fs::remove_file(self.ws_source_files_dir(&ws_dir).join(&archived));
        }
        let prefix = format!("{}_", &source_id[..source_id.len().min(8)]);
        if let Ok(entries) = fs::read_dir(self.ws_source_files_dir(&ws_dir)) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && name.starts_with(&prefix)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }

        let index_dir = self.ws_index_dir(&ws_dir);
        self.inner
            .retriever
            .delete_source_from_index(workspace_id, &index_dir, source_id)?;

        {
            let _vguard = self
                .inner
                .vector_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = vectors::delete_source_vectors(&self.ws_vectors_path(&ws_dir), source_id);
        }
        Ok(())
    }

    /// Searches workspace study sources using ONLY lightweight `sources.json` metadata + resident
    /// `RetrieverCache` (never loading full source JSON files on steady-state searches).
    pub fn search_workspace_sources(
        &self,
        workspace_id: &str,
        query: &str,
        only_enabled_for_ai: bool,
        limit: usize,
    ) -> Result<Vec<RetrievedChunk>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        let metas = self.list_sources(workspace_id)?;
        if metas.is_empty() {
            return Ok(Vec::new());
        }
        let enabled_ids: Vec<String> = metas
            .into_iter()
            .filter(|m| !only_enabled_for_ai || m.enabled_for_ai)
            .map(|m| m.id)
            .collect();
        if enabled_ids.is_empty() {
            return Ok(Vec::new());
        }

        let index_dir = self.ws_index_dir(&ws_dir);
        if let Some(hits) =
            self.inner
                .retriever
                .search(workspace_id, &index_dir, &enabled_ids, query, limit)?
        {
            return Ok(hits);
        }

        // Lazy one-time rebuild if the index was deleted or uses an older schema version.
        let all = self.load_all_sources(workspace_id)?;
        self.inner
            .retriever
            .rebuild_workspace(workspace_id, &index_dir, &all)?;
        Ok(self
            .inner
            .retriever
            .search(workspace_id, &index_dir, &enabled_ids, query, limit)?
            .unwrap_or_default())
    }

    /// Hybrid BM25 + optional dense vector search fused via Reciprocal Rank Fusion (RRF).
    /// Reads only lightweight `sources.json`, resident `RetrieverCache`, and `vectors/embeddings.bin`.
    pub fn hybrid_search_workspace_sources(
        &self,
        workspace_id: &str,
        query: &str,
        query_embedding: Option<&[f32]>,
        only_enabled: bool,
        limit: usize,
    ) -> Result<Vec<RetrievedChunk>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(q_emb) = query_embedding.filter(|v| !v.is_empty()) else {
            return self.search_workspace_sources(workspace_id, query, only_enabled, limit);
        };

        let fetch_k = (limit * 3).max(15);
        let bm25_hits =
            self.search_workspace_sources(workspace_id, query, only_enabled, fetch_k)?;

        let ws_dir = self.workspace_dir(workspace_id)?;
        let metas = self.list_sources(workspace_id)?;
        let enabled_ids: HashSet<String> = metas
            .into_iter()
            .filter(|m| !only_enabled || m.enabled_for_ai)
            .map(|m| m.id)
            .collect();
        if enabled_ids.is_empty() {
            return Ok(Vec::new());
        }
        let enabled_refs: HashSet<&str> = enabled_ids.iter().map(String::as_str).collect();

        let settings = self.load_settings();
        let expected_model = settings.embedding.model.trim();
        let expected_model_opt = (!expected_model.is_empty()).then_some(expected_model);

        let vec_hits = {
            let _vguard = self
                .inner
                .vector_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            vectors::search_vectors(
                &self.ws_vectors_path(&ws_dir),
                q_emb,
                expected_model_opt,
                &enabled_refs,
                fetch_k,
            )?
        };
        if vec_hits.is_empty() {
            return Ok(bm25_hits.into_iter().take(limit).collect());
        }

        // Hydrate vector hits without loading full source JSON files: first from BM25 hits,
        // then from the resident Tantivy IndexReader by chunk_id.
        let bm25_by_id: HashMap<String, RetrievedChunk> = bm25_hits
            .iter()
            .map(|c| (c.chunk_id.clone(), c.clone()))
            .collect();
        let missing_ids: Vec<String> = vec_hits
            .iter()
            .filter(|h| !bm25_by_id.contains_key(&h.chunk_id))
            .map(|h| h.chunk_id.clone())
            .collect();

        let index_dir = self.ws_index_dir(&ws_dir);
        let hydrated = if missing_ids.is_empty() {
            HashMap::new()
        } else {
            self.inner
                .retriever
                .fetch_chunks_by_ids(workspace_id, &index_dir, &missing_ids)?
        };

        let mut vec_chunks = Vec::with_capacity(vec_hits.len());
        for hit in vec_hits {
            if let Some(mut c) = bm25_by_id
                .get(&hit.chunk_id)
                .or_else(|| hydrated.get(&hit.chunk_id))
                .cloned()
            {
                c.score = hit.score;
                vec_chunks.push(c);
            }
        }

        Ok(vectors::hybrid_search_rrf(bm25_hits, vec_chunks, limit))
    }

    pub fn save_source_embeddings(
        &self,
        workspace_id: &str,
        source_id: &str,
        model: &str,
        vectors_in: Vec<(String, Vec<f32>)>,
    ) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;
        let _vguard = self
            .inner
            .vector_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        vectors::upsert_source_vectors(&self.ws_vectors_path(&ws_dir), source_id, model, vectors_in)
    }

    pub fn has_source_embeddings(&self, workspace_id: &str, source_id: &str, model: &str) -> bool {
        let Ok(ws_dir) = self.workspace_dir(workspace_id) else {
            return false;
        };
        let _vguard = self
            .inner
            .vector_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        vectors::has_source_embeddings(&self.ws_vectors_path(&ws_dir), source_id, model)
    }

    pub fn embedding_model_matches(&self, workspace_id: &str, model: &str) -> bool {
        let Ok(ws_dir) = self.workspace_dir(workspace_id) else {
            return false;
        };
        let _vguard = self
            .inner
            .vector_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        vectors::embedding_model_matches(&self.ws_vectors_path(&ws_dir), model)
    }

    pub fn rebuild_workspace_search_index(&self, workspace_id: &str) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let all = self.load_all_sources(workspace_id)?;
        self.inner
            .retriever
            .rebuild_workspace(workspace_id, &self.ws_index_dir(&ws_dir), &all)
    }

    // ---------- Chat Threads (Split Storage + Auto Migration) ----------

    fn migrate_legacy_ai_chats_if_needed(&self, workspace_id: &str) -> Result<()> {
        if let Ok(guard) = self.inner.migrated_chat_workspaces.read()
            && guard.contains(workspace_id)
        {
            return Ok(());
        }
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;

        let banks = self.list_banks_in_workspace(workspace_id)?;
        for bank_meta in banks {
            let mut progress = self.load_progress_in_workspace(workspace_id, &bank_meta.id);
            if progress.ai_chats.is_empty() {
                continue;
            }
            let legacy_chats = std::mem::take(&mut progress.ai_chats);
            for (question_id, messages) in legacy_chats {
                if messages.is_empty() {
                    continue;
                }
                let thread_id = safe_question_thread_id(&bank_meta.id, &question_id);
                let path = self.ws_chat_thread_path(&ws_dir, &thread_id)?;
                if !path.exists() {
                    let updated_at = messages
                        .last()
                        .map(|m| m.created_at)
                        .unwrap_or_else(Utc::now);
                    let thread = ChatThread {
                        id: thread_id,
                        workspace_id: workspace_id.to_string(),
                        title: format!("题目 {question_id} 对话"),
                        question_id: Some(question_id),
                        messages,
                        updated_at,
                    };
                    write_json_atomic(&path, &thread)?;
                }
            }
            self.save_progress_in_workspace(workspace_id, &progress)?;
        }

        if let Ok(mut guard) = self.inner.migrated_chat_workspaces.write() {
            guard.insert(workspace_id.to_string());
        }
        Ok(())
    }

    pub fn list_chat_threads(&self, workspace_id: &str) -> Result<Vec<ChatThread>> {
        self.migrate_legacy_ai_chats_if_needed(workspace_id)?;
        let ws_dir = self.workspace_dir(workspace_id)?;
        let chats_dir = self.ws_chats_dir(&ws_dir);
        if !chats_dir.exists() {
            return Ok(Vec::new());
        }
        let mut threads = Vec::new();
        for entry in fs::read_dir(&chats_dir)?.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(thread) = serde_json::from_str::<ChatThread>(&raw)
            {
                threads.push(thread);
            }
        }
        threads.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(threads)
    }

    pub fn load_chat_thread(
        &self,
        workspace_id: &str,
        thread_id: &str,
    ) -> Result<Option<ChatThread>> {
        self.migrate_legacy_ai_chats_if_needed(workspace_id)?;
        let ws_dir = self.workspace_dir(workspace_id)?;
        let path = self.ws_chat_thread_path(&ws_dir, thread_id)?;
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path).context("读取对话线程失败")?;
        let thread: ChatThread = serde_json::from_str(&raw).context("解析对话线程 JSON 失败")?;
        Ok(Some(thread))
    }

    pub fn save_chat_thread(&self, workspace_id: &str, thread: &ChatThread) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        self.ensure_workspace_dirs(&ws_dir)?;
        let path = self.ws_chat_thread_path(&ws_dir, &thread.id)?;
        write_json_atomic(&path, thread)
    }

    pub fn delete_chat_thread(&self, workspace_id: &str, thread_id: &str) -> Result<()> {
        let ws_dir = self.workspace_dir(workspace_id)?;
        let path = self.ws_chat_thread_path(&ws_dir, thread_id)?;
        if path.exists() {
            fs::remove_file(path).context("删除对话线程失败")?;
        }
        Ok(())
    }

    // ---------- Shared progress helpers (workspace-agnostic) ----------

    pub fn toggle_favorite_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
    ) -> Result<bool> {
        let entry = progress
            .questions
            .entry(question_id.to_string())
            .or_insert_with(|| QuestionProgress::new(question_id));
        entry.favorite = !entry.favorite;
        let next = entry.favorite;
        self.save_progress_in_workspace(workspace_id, progress)?;
        Ok(next)
    }

    pub fn remove_from_wrong_book_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
    ) -> Result<()> {
        if let Some(entry) = progress.questions.get_mut(question_id) {
            entry.in_wrong_book = false;
            self.save_progress_in_workspace(workspace_id, progress)?;
        }
        Ok(())
    }

    pub fn append_ai_message_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
        role: AiRole,
        content: String,
    ) -> Result<()> {
        progress
            .ai_chats
            .entry(question_id.to_string())
            .or_default()
            .push(AiChatMessage::new(role, content));
        self.save_progress_in_workspace(workspace_id, progress)
    }

    pub fn clear_ai_chat_in_workspace(
        &self,
        workspace_id: &str,
        progress: &mut BankProgressData,
        question_id: &str,
    ) -> Result<()> {
        progress.ai_chats.remove(question_id);
        self.save_progress_in_workspace(workspace_id, progress)
    }

    // ---------- Convenience compatibility wrappers (default workspace) ----------

    pub fn list_banks(&self) -> Result<Vec<QuestionBankMeta>> {
        let mut all = Vec::new();
        for ws in self.list_workspaces()? {
            all.extend(self.list_banks_in_workspace(&ws.id)?);
        }
        Ok(all)
    }

    pub fn load_bank(&self, bank_id: &str) -> Result<QuestionBank> {
        for ws in self.list_workspaces()? {
            if let Ok(bank) = self.load_bank_in_workspace(&ws.id, bank_id) {
                return Ok(bank);
            }
        }
        bail!("找不到题库：{bank_id}")
    }

    pub fn import_bank_from_file(
        &self,
        path: &Path,
        custom_name: Option<String>,
    ) -> Result<QuestionBank> {
        let ws = self.ensure_default_workspace()?;
        self.import_bank_file_into_workspace(&ws.id, path, custom_name)
    }

    pub fn import_bank_from_str(
        &self,
        fallback_name: String,
        raw: &str,
        source_file: Option<String>,
    ) -> Result<QuestionBank> {
        let ws = self.ensure_default_workspace()?;
        self.import_bank_str_into_workspace(&ws.id, fallback_name, raw, source_file)
    }

    pub fn rename_bank(&self, bank_id: &str, new_name: String) -> Result<()> {
        for ws in self.list_workspaces()? {
            if self
                .list_banks_in_workspace(&ws.id)?
                .iter()
                .any(|m| m.id == bank_id)
            {
                return self.rename_bank_in_workspace(&ws.id, bank_id, new_name);
            }
        }
        bail!("找不到题库：{bank_id}")
    }

    pub fn delete_bank(&self, bank_id: &str) -> Result<()> {
        for ws in self.list_workspaces()? {
            if self
                .list_banks_in_workspace(&ws.id)?
                .iter()
                .any(|m| m.id == bank_id)
            {
                return self.delete_bank_in_workspace(&ws.id, bank_id);
            }
        }
        Ok(())
    }

    pub fn load_progress(&self, bank_id: &str) -> BankProgressData {
        if let Ok(workspaces) = self.list_workspaces() {
            for ws in workspaces {
                if self
                    .list_banks_in_workspace(&ws.id)
                    .is_ok_and(|list| list.iter().any(|m| m.id == bank_id))
                {
                    return self.load_progress_in_workspace(&ws.id, bank_id);
                }
            }
        }
        BankProgressData::new(bank_id)
    }

    pub fn save_progress(&self, progress: &BankProgressData) -> Result<()> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.save_progress_in_workspace(&bank.meta.workspace_id, progress)
    }

    pub fn record_answer(
        &self,
        progress: &mut BankProgressData,
        question_id: &str,
        selected: Vec<String>,
        is_correct: bool,
        mastery_streak: u32,
    ) -> Result<()> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.record_answer_in_workspace(
            &bank.meta.workspace_id,
            progress,
            question_id,
            selected,
            is_correct,
            mastery_streak,
        )
    }

    pub fn record_exam_result(
        &self,
        progress: &mut BankProgressData,
        result: MockExamResult,
        mastery_streak: u32,
    ) -> Result<()> {
        let now = Utc::now();
        let date_key = Local::now().format("%Y-%m-%d").to_string();
        for rec in &result.records {
            if rec.selected.is_empty() {
                continue;
            }
            let entry = progress
                .questions
                .entry(rec.question_id.clone())
                .or_insert_with(|| QuestionProgress::new(&rec.question_id));
            entry.apply_attempt(rec.selected.clone(), rec.is_correct, mastery_streak, now);
            progress.record_daily(&date_key, rec.is_correct);
        }
        progress.exam_history.insert(0, result);
        self.save_progress(progress)
    }

    pub fn toggle_favorite(
        &self,
        progress: &mut BankProgressData,
        question_id: &str,
    ) -> Result<bool> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.toggle_favorite_in_workspace(&bank.meta.workspace_id, progress, question_id)
    }

    pub fn remove_from_wrong_book(
        &self,
        progress: &mut BankProgressData,
        question_id: &str,
    ) -> Result<()> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.remove_from_wrong_book_in_workspace(&bank.meta.workspace_id, progress, question_id)
    }

    pub fn reset_bank_progress(&self, bank_id: &str) -> Result<BankProgressData> {
        let bank = self.load_bank(bank_id)?;
        self.reset_bank_progress_in_workspace(&bank.meta.workspace_id, bank_id)
    }

    pub fn append_ai_message(
        &self,
        progress: &mut BankProgressData,
        question_id: &str,
        role: AiRole,
        content: String,
    ) -> Result<()> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.append_ai_message_in_workspace(
            &bank.meta.workspace_id,
            progress,
            question_id,
            role,
            content,
        )
    }

    pub fn clear_ai_chat(&self, progress: &mut BankProgressData, question_id: &str) -> Result<()> {
        let bank = self.load_bank(&progress.bank_id)?;
        self.clear_ai_chat_in_workspace(&bank.meta.workspace_id, progress, question_id)
    }

    pub fn export_wrong_questions_json(&self, bank_id: &str, dest: &Path) -> Result<usize> {
        let bank = self.load_bank(bank_id)?;
        self.export_wrong_questions_json_in_workspace(&bank.meta.workspace_id, bank_id, dest)
    }

    // ---------- Backup v3 (compatible with v1 & v2) ----------

    pub fn export_backup(&self, dest: &Path) -> Result<()> {
        self.export_backup_with_options(dest, false)
    }

    pub fn export_backup_with_options(&self, dest: &Path, include_secrets: bool) -> Result<()> {
        self.flush()?;
        let loaded_settings = self.load_settings();
        let settings = if include_secrets {
            loaded_settings
        } else {
            loaded_settings.redacted()
        };
        let ws_metas = self.list_workspaces()?;
        let mut workspaces = Vec::with_capacity(ws_metas.len());

        for ws in ws_metas {
            let bank_metas = self.list_banks_in_workspace(&ws.id)?;
            let mut banks = Vec::with_capacity(bank_metas.len());
            for bm in bank_metas {
                if let Ok(bank) = self.load_bank_in_workspace(&ws.id, &bm.id) {
                    let progress = self.load_progress_in_workspace(&ws.id, &bm.id);
                    banks.push(BackupBankEntry {
                        meta: bank.meta,
                        questions: bank.questions,
                        progress,
                    });
                }
            }
            let exam_history = self.load_workspace_exam_history(&ws.id);
            let sources = self.load_all_sources(&ws.id).unwrap_or_default();
            let chat_threads = self.list_chat_threads(&ws.id).unwrap_or_default();
            workspaces.push(BackupWorkspaceEntry {
                meta: ws,
                banks,
                exam_history,
                sources,
                chat_threads,
            });
        }

        let archive = BackupArchive {
            version: 3,
            exported_at: Utc::now(),
            settings,
            workspaces,
            banks: Vec::new(),
        };
        write_json_atomic(dest, &archive)
    }

    pub fn import_backup(&self, src: &Path) -> Result<usize> {
        self.flush()?;
        let raw = fs::read_to_string(src)
            .with_context(|| format!("读取备份文件失败：{}", src.display()))?;
        let archive: BackupArchive =
            serde_json::from_str(&raw).context("解析备份文件失败，请确认是 Checkpoint 备份")?;

        let mut imported_banks = 0usize;

        if !archive.workspaces.is_empty() {
            let mut ws_metas = self.list_workspaces()?;
            for mut ws_entry in archive.workspaces {
                let ws_id = ws_entry.meta.id.clone();
                self.inner.retriever.evict_workspace(&ws_id);

                // Sanitize folder_name safely to prevent path traversal or collisions.
                let other_folders: HashSet<String> = ws_metas
                    .iter()
                    .filter(|m| m.id != ws_id)
                    .map(|m| m.folder_name.clone())
                    .collect();
                let desired = if ws_entry.meta.folder_name.trim().is_empty() {
                    &ws_entry.meta.name
                } else {
                    &ws_entry.meta.folder_name
                };
                let safe_base = sanitize_folder_name(desired);
                ws_entry.meta.folder_name = unique_folder_name(&safe_base, &other_folders);

                let ws_dir = self.workspace_dir_for(&ws_entry.meta);
                self.clear_cache_prefix(&ws_dir);
                self.ensure_workspace_dirs(&ws_dir)?;
                write_json_atomic(&ws_dir.join("workspace.json"), &ws_entry.meta)?;

                let mut bank_metas = self.list_banks_in_workspace(&ws_id).unwrap_or_default();
                for entry in ws_entry.banks {
                    let mut meta = entry.meta;
                    meta.workspace_id = ws_id.clone();
                    write_json_atomic(&self.ws_bank_path(&ws_dir, &meta.id), &entry.questions)?;
                    write_json_atomic(&self.ws_progress_path(&ws_dir, &meta.id), &entry.progress)?;
                    bank_metas.retain(|m| m.id != meta.id);
                    bank_metas.insert(0, meta);
                    imported_banks += 1;
                }
                self.save_workspace_banks_index(&ws_dir, &bank_metas)?;

                if !ws_entry.exam_history.is_empty() {
                    write_json_atomic(&self.ws_exam_history_path(&ws_dir), &ws_entry.exam_history)?;
                }

                if !ws_entry.sources.is_empty() {
                    let mut src_metas = Vec::new();
                    for src in &ws_entry.sources {
                        write_json_atomic(&self.ws_source_path(&ws_dir, &src.meta.id), src)?;
                        src_metas.push(src.meta.clone());
                    }
                    self.save_sources_index(&ws_dir, &src_metas)?;
                    let _ = self.inner.retriever.rebuild_workspace(
                        &ws_id,
                        &self.ws_index_dir(&ws_dir),
                        &ws_entry.sources,
                    );
                }

                for thread in &ws_entry.chat_threads {
                    if let Ok(path) = self.ws_chat_thread_path(&ws_dir, &thread.id) {
                        let _ = write_json_atomic(&path, thread);
                    }
                }

                ws_metas.retain(|m| m.id != ws_id);
                ws_metas.push(ws_entry.meta);
            }
            self.save_workspaces_index(&ws_metas)?;
        } else {
            // Legacy v1 archive -> import into default workspace.
            let ws = self.ensure_default_workspace()?;
            let ws_dir = self.workspace_dir_for(&ws);
            self.clear_cache_prefix(&ws_dir);
            let mut bank_metas = self.list_banks_in_workspace(&ws.id)?;
            for entry in archive.banks {
                let mut meta = entry.meta;
                meta.workspace_id = ws.id.clone();
                write_json_atomic(&self.ws_bank_path(&ws_dir, &meta.id), &entry.questions)?;
                write_json_atomic(&self.ws_progress_path(&ws_dir, &meta.id), &entry.progress)?;
                bank_metas.retain(|m| m.id != meta.id);
                bank_metas.insert(0, meta);
                imported_banks += 1;
            }
            self.save_workspace_banks_index(&ws_dir, &bank_metas)?;
        }

        self.save_settings(&archive.settings)?;
        self.flush()?;
        Ok(imported_banks)
    }
}

fn validate_safe_thread_id(thread_id: &str) -> Result<()> {
    if thread_id.is_empty()
        || thread_id.len() > 128
        || thread_id.contains('/')
        || thread_id.contains('\\')
        || thread_id.contains(':')
        || thread_id.contains("..")
    {
        bail!("非法的对话线程 ID：{thread_id}");
    }
    Ok(())
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            collect_files_recursive(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let tmp = path.with_file_name(format!("{file_name}.{}.tmp", Uuid::new_v4()));
    {
        let mut f = fs::File::create(&tmp)
            .with_context(|| format!("创建临时文件失败：{}", tmp.display()))?;
        f.write_all(data)
            .with_context(|| format!("写入临时文件失败：{}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("刷盘临时文件失败：{}", tmp.display()))?;
    }
    fs::rename(&tmp, path).with_context(|| format!("保存文件失败：{}", path.display()))?;
    Ok(())
}

fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let data = serde_json::to_string_pretty(value).context("序列化 JSON 失败")?;
    write_bytes_atomic(path, data.as_bytes())
}
