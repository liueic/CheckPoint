pub mod fsrs;
pub mod materials;
pub mod records;
pub mod retriever;
pub mod schema;
pub mod session;
pub mod settings;
pub mod stats;
pub mod store;
pub mod vectors;
pub mod workspace;

pub use fsrs::{
    CardState, FsrsCardState, FsrsRating, preview_interval_label, retrievability, schedule_card,
};
pub use materials::{
    ChunkAnchor, RetrievedChunk, SourceChunk, SourceKind, SourceLocationRef, StudySource,
    StudySourceMeta, extract_outline, parse_study_material, sha256_hex, split_semantic_chunks,
};
pub use records::{
    AiChatMessage, AiRole, BankProgressData, ChatThread, CitationRecord, DailyStudyStat,
    ExamAnswerRecord, MockExamConfig, MockExamResult, QuestionProgress, new_notebook_thread_id,
    safe_question_thread_id,
};
pub use retriever::{RetrieverCache, rebuild_workspace_index, search_workspace_index};
pub use schema::{
    ChapterSummary, ParsedBankPayload, Question, QuestionBank, QuestionBankMeta, QuestionType,
    parse_bank_json,
};
pub use session::{PracticeMode, PracticeSession, grade_question};
pub use settings::{
    AiConfig, AppSettings, EmbeddingConfig, LayoutPreferences, PracticePreferences,
    ThemePreference, WebSearchConfig, WebSearchProvider,
};
pub use stats::{BankStats, GroupStat, compute_bank_stats};
pub use store::{
    BackupArchive, BackupBankEntry, BackupWorkspaceEntry, DEFAULT_WORKSPACE_NAME,
    FolderImportReport, LocalStore,
};
pub use vectors::{VectorEntry, VectorHeader, VectorSearchHit, VectorStoreData, hybrid_search_rrf};
pub use workspace::{WorkspaceMeta, sanitize_folder_name, unique_folder_name};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use std::path::Path;
    use tempfile::TempDir;

    fn sample_json() -> &'static str {
        r#"[
            {
                "id": "T001",
                "type": "single",
                "chapter": "导论",
                "topic": "基础概念",
                "difficulty": "基础",
                "stem": "Rust 的所有权机制在何时检查？",
                "options": { "A": "编译期", "B": "运行期", "C": "链接期", "D": "加载期" },
                "answer": ["A"],
                "explanation": "Rust 在编译期通过借用检查器验证所有权规则。",
                "source": "测试题库",
                "tags": ["核心", "高频"]
            },
            {
                "id": "T002",
                "type": "multiple",
                "chapter": "导论",
                "topic": "多选测试",
                "difficulty": "中等",
                "stem": "下列哪些属于基本类型？",
                "options": { "A": "i32", "B": "bool", "C": "String", "D": "char" },
                "answer": ["A", "B", "D"],
                "explanation": "i32、bool、char 是原始标量类型。",
                "tags": ["多选"]
            },
            {
                "id": "T003",
                "type": "judge",
                "chapter": "第一章",
                "topic": "判断测试",
                "difficulty": "基础",
                "stem": "Cargo.toml 用于描述 Rust 包配置。",
                "options": { "A": "正确", "B": "错误" },
                "answer": ["A"],
                "explanation": "正确。",
                "tags": ["判断"]
            }
        ]"#
    }

    #[test]
    fn parses_real_xigai_question_bank_if_present() {
        let real_path = Path::new("/Users/liueic/Documents/Biology/习概/习概选择题题库.json");
        if !real_path.exists() {
            return;
        }
        let raw = std::fs::read_to_string(real_path).expect("read real bank");
        let parsed = parse_bank_json(&raw).expect("parse real bank");
        assert_eq!(parsed.questions.len(), 228);
        assert_eq!(parsed.questions[0].id, "XG001");
        assert_eq!(parsed.questions[0].question_type, QuestionType::Single);
        assert_eq!(parsed.questions[5].question_type, QuestionType::Multiple);
        assert_eq!(parsed.questions[9].question_type, QuestionType::Judge);
    }

    #[test]
    fn validates_and_normalizes_json() {
        let parsed = parse_bank_json(sample_json()).unwrap();
        assert_eq!(parsed.questions.len(), 3);
        assert_eq!(parsed.questions[1].normalized_answer(), vec!["A", "B", "D"]);

        let bad = r#"[{"id":"X1","stem":"空答案","options":{"A":"1"},"answer":["Z"]}]"#;
        assert!(parse_bank_json(bad).is_err());
    }

    #[test]
    fn parses_extended_question_types_and_o1_bank_index() {
        let json = r#"[
            {
                "id": "FB1",
                "type": "fill_blank",
                "stem": "DNA 复制采用 ____ 机制。",
                "answer": ["半保留复制", "Semi-conservative replication"],
                "explanation": "Meselson-Stahl 实验证明了半保留复制。"
            },
            {
                "id": "SA1",
                "type": "short_answer",
                "stem": "简述原核生物操纵子的组成。",
                "explanation": "包括启动子、操纵基因与结构基因。"
            },
            {
                "id": "FC1",
                "type": "flashcard",
                "stem": "什么是 FSRS？",
                "answer": ["Free Spaced Repetition Scheduler"]
            }
        ]"#;
        let parsed = parse_bank_json(json).unwrap();
        assert_eq!(parsed.questions.len(), 3);
        assert_eq!(parsed.questions[0].question_type, QuestionType::FillBlank);
        assert_eq!(parsed.questions[1].question_type, QuestionType::ShortAnswer);
        assert_eq!(parsed.questions[2].question_type, QuestionType::ShortAnswer);
        assert!(parsed.questions[0].options.is_empty());
        assert!(parsed.questions[1].question_type.is_self_graded());
        assert!(!parsed.questions[0].question_type.is_objective());

        // FillBlank grading: trimmed, case-insensitive, matches any accepted answer.
        assert!(grade_question(
            &parsed.questions[0],
            &["  semi-conservative   REPLICATION ".to_string()]
        ));
        assert!(grade_question(
            &parsed.questions[0],
            &["半保留复制".to_string()]
        ));
        assert!(!grade_question(
            &parsed.questions[0],
            &["全保留复制".to_string()]
        ));

        // Bank O(1) lookup + serde round-trip automatically rebuilds id_index.
        let meta = QuestionBankMeta {
            id: "b1".into(),
            workspace_id: "w1".into(),
            name: "扩展题型".into(),
            description: String::new(),
            source_file: None,
            imported_at: Utc::now(),
            question_count: parsed.questions.len(),
        };
        let mut bank = QuestionBank::new(meta, parsed.questions);
        assert_eq!(bank.revision(), 1);
        assert_eq!(bank.question_by_id("FB1").unwrap().id, "FB1");
        assert_eq!(bank.question_by_id("FC1").unwrap().id, "FC1");
        assert!(bank.question_by_id("NOPE").is_none());

        bank.bump_revision();
        assert_eq!(bank.revision(), 2);

        let serialized = serde_json::to_string(&bank).unwrap();
        let deserialized: QuestionBank = serde_json::from_str(&serialized).unwrap();
        assert_eq!(deserialized.question_by_id("SA1").unwrap().id, "SA1");
        assert_eq!(deserialized.type_count(QuestionType::ShortAnswer), 2);
        assert_eq!(deserialized.type_count(QuestionType::FillBlank), 1);

        // Invalid FillBlank (empty answer) and ShortAnswer (neither answer nor explanation) fail.
        assert!(parse_bank_json(r#"[{"type":"fill_blank","stem":"空填空","answer":[]}]"#).is_err());
        assert!(
            parse_bank_json(
                r#"[{"type":"short_answer","stem":"空简答","answer":[],"explanation":""}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn fsrs5_scheduler_and_manual_rerate_without_double_count() {
        let t0 = Utc::now();

        let c_again = schedule_card(None, FsrsRating::Again, t0);
        let c_hard = schedule_card(None, FsrsRating::Hard, t0);
        let c_good = schedule_card(None, FsrsRating::Good, t0);
        let c_easy = schedule_card(None, FsrsRating::Easy, t0);

        assert_eq!(c_again.state, CardState::Learning);
        assert!(c_again.due_at >= t0 + Duration::minutes(1));
        assert_eq!(c_hard.state, CardState::Learning);
        assert!(c_hard.due_at >= t0 + Duration::minutes(1));
        assert_eq!(c_good.state, CardState::Review);
        assert!(c_good.due_at >= t0 + Duration::days(1));
        assert_eq!(c_easy.state, CardState::Review);
        assert!(c_easy.due_at > c_good.due_at);
        assert!(c_easy.difficulty < c_good.difficulty);
        assert!(c_good.difficulty < c_again.difficulty);

        // Retrievability at t=S equals 0.9.
        let r_at_s = retrievability(c_good.stability, c_good.stability);
        assert!((r_at_s - 0.9).abs() < 1e-5);

        // Recall after interval grows stability; lapse reduces stability and increments lapses.
        let t1 = c_good.due_at;
        let c_recalled = schedule_card(Some(&c_good), FsrsRating::Good, t1);
        assert!(c_recalled.stability > c_good.stability);
        assert_eq!(c_recalled.reps, 2);
        assert_eq!(c_recalled.lapses, 0);

        let c_forgot = schedule_card(Some(&c_good), FsrsRating::Again, t1);
        assert_eq!(c_forgot.state, CardState::Relearning);
        assert_eq!(c_forgot.lapses, 1);
        assert!(c_forgot.stability <= c_good.stability);
        assert!(c_forgot.due_at >= t1 + Duration::minutes(1));

        // Manual re-rating from prior snapshot must not double-count reps.
        let mut qp = QuestionProgress::new("Q1");
        let prior = qp.fsrs.clone();
        qp.apply_attempt(vec!["A".into()], true, 2, t0);
        assert_eq!(qp.fsrs.as_ref().unwrap().reps, 1);
        qp.apply_fsrs_rating(prior, FsrsRating::Hard, t0);
        assert_eq!(qp.fsrs.as_ref().unwrap().reps, 1);
        assert_eq!(qp.fsrs.as_ref().unwrap().state, CardState::Learning);
    }

    #[test]
    fn due_questions_sorted_most_overdue_first_and_forecast() {
        let now = Utc::now();
        let mut progress = BankProgressData::new("b1");

        let mut p_old = QuestionProgress::new("Q_OLD");
        p_old.fsrs = Some(FsrsCardState {
            stability: 3.0,
            difficulty: 5.0,
            reps: 1,
            lapses: 0,
            state: CardState::Review,
            due_at: now - Duration::days(3),
            last_review: Some(now - Duration::days(6)),
        });

        let mut p_recent = QuestionProgress::new("Q_RECENT");
        p_recent.fsrs = Some(FsrsCardState {
            stability: 3.0,
            difficulty: 5.0,
            reps: 1,
            lapses: 0,
            state: CardState::Review,
            due_at: now - Duration::hours(2),
            last_review: Some(now - Duration::days(3)),
        });

        let mut p_future = QuestionProgress::new("Q_FUTURE");
        p_future.fsrs = Some(FsrsCardState {
            stability: 25.0,
            difficulty: 4.0,
            reps: 3,
            lapses: 0,
            state: CardState::Review,
            due_at: now + Duration::days(2),
            last_review: Some(now),
        });

        progress.questions.insert("Q_RECENT".into(), p_recent);
        progress.questions.insert("Q_OLD".into(), p_old);
        progress.questions.insert("Q_FUTURE".into(), p_future);

        let due = progress.due_question_ids(now);
        assert_eq!(due, vec!["Q_OLD", "Q_RECENT"]);

        let forecast = progress.forecast_7_days(now);
        assert_eq!(forecast.len(), 7);
        assert_eq!(forecast[0].1, 2);
        assert_eq!(forecast[2].1, 1);
    }

    #[test]
    fn semantic_chunker_preserves_code_fences_tables_and_section_paths() {
        let dir = TempDir::new().unwrap();
        let md_path = dir.path().join("notes.md");
        let long_para =
            "这是一段用于测试中文语义切块的长文本，保证句子边界不会在句中被强行截断。".repeat(25);
        let content = format!(
            "# 第一章 分子生物学\n## 1.1 DNA 复制\n### 1.1.1 关键代码与表格\n\n```python\n# 这不是标题，而是代码注释\ndef replicate(dna):\n    return dna[::-1]\n```\n\n| 酶名称 | 功能 |\n| --- | --- |\n| 解旋酶 | 解开双链 |\n| DNA聚合酶 | 合成新链 |\n\n{long_para}\n\n## 1.2 转录\n原核生物转录由 RNA 聚合酶催化。\n"
        );
        std::fs::write(&md_path, content).unwrap();

        let (kind, chunks) = parse_study_material(&md_path, "src1", "notes").unwrap();
        assert_eq!(kind, SourceKind::Markdown);
        assert!(chunks.len() >= 3);

        // Code comment `# 这不是标题` must NOT become a section heading.
        assert!(
            chunks
                .iter()
                .all(|c| !c.section_path.iter().any(|h| h.contains("这不是标题")))
        );

        // Fenced code block must stay intact in a single chunk.
        let code_chunk = chunks
            .iter()
            .find(|c| c.text.contains("def replicate"))
            .expect("code chunk present");
        assert!(code_chunk.text.contains("```python"));
        assert!(code_chunk.text.contains("return dna[::-1]"));
        assert_eq!(
            code_chunk.section_path,
            vec!["第一章 分子生物学", "1.1 DNA 复制", "1.1.1 关键代码与表格"]
        );

        // Table must stay intact in a single chunk.
        let table_chunk = chunks
            .iter()
            .find(|c| c.text.contains("| 解旋酶 |"))
            .expect("table chunk present");
        assert!(table_chunk.text.contains("| DNA聚合酶 |"));

        // Outline extraction deduplicates headings cleanly.
        let outline = extract_outline(&chunks);
        assert!(outline.iter().any(|o| o.contains("1.1.1 关键代码与表格")));
        assert!(outline.iter().any(|o| o.contains("1.2 转录")));
    }

    #[test]
    fn wrong_review_preserves_priority_order_and_spaced_review_works() {
        let parsed = parse_bank_json(sample_json()).unwrap();
        let meta = QuestionBankMeta {
            id: "b1".into(),
            workspace_id: "w1".into(),
            name: "排序测试".into(),
            description: String::new(),
            source_file: None,
            imported_at: Utc::now(),
            question_count: parsed.questions.len(),
        };
        let bank = QuestionBank::new(meta, parsed.questions);
        let mut progress = BankProgressData::new("b1");
        let now = Utc::now();

        // T003 has 3 wrong attempts, T001 has 1 wrong attempt -> WrongReview must put T003 first!
        let mut p1 = QuestionProgress::new("T001");
        p1.apply_attempt(vec!["B".into()], false, 2, now - Duration::hours(2));
        let mut p3 = QuestionProgress::new("T003");
        p3.apply_attempt(vec!["B".into()], false, 2, now - Duration::hours(5));
        p3.apply_attempt(vec!["B".into()], false, 2, now - Duration::hours(4));
        p3.apply_attempt(vec!["B".into()], false, 2, now - Duration::hours(3));
        // Make both overdue for SpacedReview (T003 due earlier than T001).
        p3.fsrs.as_mut().unwrap().due_at = now - Duration::hours(3);
        p1.fsrs.as_mut().unwrap().due_at = now - Duration::hours(1);

        progress.questions.insert("T001".into(), p1);
        progress.questions.insert("T003".into(), p3);

        let wrong_session =
            PracticeSession::build(&bank, &progress, PracticeMode::WrongReview, None);
        assert_eq!(wrong_session.question_ids, vec!["T003", "T001"]);

        let spaced_session =
            PracticeSession::build(&bank, &progress, PracticeMode::SpacedReview, None);
        assert_eq!(spaced_session.question_ids, vec!["T003", "T001"]);
    }

    #[test]
    fn vector_store_hybrid_rrf_and_model_mismatch_fallback() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let ws = store.create_workspace("检索测试", "").unwrap();

        let md1 = dir.path().join("doc1.md");
        std::fs::write(
            &md1,
            "# 细胞呼吸\n线粒体是有氧呼吸的主要场所，三羧酸循环发生在线粒体基质中。",
        )
        .unwrap();
        let md2 = dir.path().join("doc2.md");
        std::fs::write(
            &md2,
            "# 光合作用\n叶绿体利用光能将二氧化碳和水转化为有机物并释放氧气。",
        )
        .unwrap();

        let s1 = store.import_source_file(&ws.id, &md1).unwrap();
        let s2 = store.import_source_file(&ws.id, &md2).unwrap();

        // Save 3D embeddings under model-a.
        store
            .save_source_embeddings(
                &ws.id,
                &s1.meta.id,
                "model-a",
                vec![(s1.chunks[0].id.clone(), vec![1.0, 0.0, 0.0])],
            )
            .unwrap();
        store
            .save_source_embeddings(
                &ws.id,
                &s2.meta.id,
                "model-a",
                vec![(s2.chunks[0].id.clone(), vec![0.0, 1.0, 0.0])],
            )
            .unwrap();

        assert!(store.has_source_embeddings(&ws.id, &s1.meta.id, "model-a"));
        assert!(!store.has_source_embeddings(&ws.id, &s1.meta.id, "model-b"));
        assert!(store.embedding_model_matches(&ws.id, "model-a"));

        // Hybrid search with query embedding pointing strongly toward doc2 even with unrelated lexical query.
        let mut settings = store.load_settings();
        settings.embedding.model = "model-a".into();
        store.save_settings(&settings).unwrap();

        let hits = store
            .hybrid_search_workspace_sources(&ws.id, "线粒体", Some(&[0.0, 1.0, 0.0]), true, 5)
            .unwrap();
        assert_eq!(hits.len(), 2);

        // Wrong vector dimension or mismatched model cleanly falls back to BM25 without error.
        let dim_mismatch = store
            .hybrid_search_workspace_sources(&ws.id, "线粒体", Some(&[1.0, 0.0]), true, 5)
            .unwrap();
        assert_eq!(dim_mismatch.len(), 1);
        assert_eq!(dim_mismatch[0].source_id, s1.meta.id);

        settings.embedding.model = "model-b".into();
        store.save_settings(&settings).unwrap();
        let model_mismatch = store
            .hybrid_search_workspace_sources(&ws.id, "线粒体", Some(&[0.0, 1.0, 0.0]), true, 5)
            .unwrap();
        assert_eq!(model_mismatch.len(), 1);
        assert_eq!(model_mismatch[0].source_id, s1.meta.id);
    }

    #[test]
    fn store_debounced_read_your_writes_flush_chats_dedup_and_redacted_backup() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let ws = store.create_workspace("细胞生物学", "").unwrap();

        // Write settings with secret API key -> immediate read-your-own-writes before 300ms debounce.
        let mut settings = store.load_settings();
        settings.ai.api_key = "sk-super-secret".into();
        settings.embedding.api_key = "sk-emb-secret".into();
        settings.web_search.api_key = "tvly-secret".into();
        store.save_settings(&settings).unwrap();
        assert_eq!(store.load_settings().ai.api_key, "sk-super-secret");

        // Import source + verify content_hash deduplication + folder batch import.
        let folder = dir.path().join("batch");
        std::fs::create_dir_all(&folder).unwrap();
        let f1 = folder.join("a.md");
        let f2 = folder.join("a_copy.md");
        let f3 = folder.join("b.md");
        std::fs::write(&f1, "# 细胞膜\n磷脂双分子层构成细胞膜基本骨架。").unwrap();
        std::fs::write(&f2, "# 细胞膜\n磷脂双分子层构成细胞膜基本骨架。").unwrap();
        std::fs::write(&f3, "# 核糖体\n核糖体是蛋白质合成场所。").unwrap();

        let report = store.import_folder_into_workspace(&ws.id, &folder).unwrap();
        assert_eq!(report.errors.len(), 0);
        // Deduplicated by SHA-256 content_hash: only 2 distinct sources stored!
        assert_eq!(store.list_sources(&ws.id).unwrap().len(), 2);

        // Search works immediately after batch commit and respects Tantivy pre-filtering.
        let hits = store
            .search_workspace_sources(&ws.id, "核糖体 蛋白质", true, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].text.contains("核糖体"));

        // ChatThread CRUD + safe question thread ID (no colons).
        let qtid = safe_question_thread_id("bank:1", "Q:001");
        assert!(!qtid.contains(':'));
        let thread = ChatThread {
            id: qtid.clone(),
            workspace_id: ws.id.clone(),
            title: "讨论题 Q001".into(),
            question_id: Some("Q:001".into()),
            messages: vec![AiChatMessage::new(AiRole::User, "为什么选 A？")],
            updated_at: Utc::now(),
        };
        store.save_chat_thread(&ws.id, &thread).unwrap();
        assert_eq!(store.list_chat_threads(&ws.id).unwrap().len(), 1);
        assert_eq!(
            store
                .load_chat_thread(&ws.id, &qtid)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            1
        );

        // Backup v3 redacts secrets by default and includes chat threads.
        let backup_redacted = dir.path().join("backup_redacted.json");
        store.export_backup(&backup_redacted).unwrap();
        let raw_redacted = std::fs::read_to_string(&backup_redacted).unwrap();
        assert!(!raw_redacted.contains("sk-super-secret"));
        assert!(!raw_redacted.contains("sk-emb-secret"));
        assert!(!raw_redacted.contains("tvly-secret"));

        let backup_full = dir.path().join("backup_full.json");
        store
            .export_backup_with_options(&backup_full, true)
            .unwrap();
        let raw_full = std::fs::read_to_string(&backup_full).unwrap();
        assert!(raw_full.contains("sk-super-secret"));

        // Restore into a fresh store restores chat threads cleanly.
        let dir2 = TempDir::new().unwrap();
        let store2 = LocalStore::open_at(dir2.path().to_path_buf()).unwrap();
        store2.import_backup(&backup_redacted).unwrap();
        let restored_threads = store2.list_chat_threads(&ws.id).unwrap();
        assert_eq!(restored_threads.len(), 1);
        assert_eq!(restored_threads[0].id, qtid);

        // Rename workspace flushes and evicts retriever cleanly; search still works after rename.
        let renamed = store
            .rename_workspace(&ws.id, "细胞生物学（新版）")
            .unwrap();
        assert_eq!(renamed.name, "细胞生物学（新版）");
        let hits_after_rename = store
            .search_workspace_sources(&ws.id, "磷脂双分子层", true, 5)
            .unwrap();
        assert_eq!(hits_after_rename.len(), 1);

        // Append questions to existing bank works cleanly and deduplicates IDs.
        let bank = store
            .import_bank_str_into_workspace(&ws.id, "原题库".into(), sample_json(), None)
            .unwrap();
        let extra = parse_bank_json(sample_json()).unwrap().questions;
        let updated_bank = store
            .append_questions_to_bank_in_workspace(&ws.id, &bank.meta.id, extra)
            .unwrap();
        assert_eq!(updated_bank.questions.len(), 6);
        assert!(updated_bank.question_by_id("T001_2").is_some());

        // Drop flushes debounced writes to disk.
        let root_path = dir.path().to_path_buf();
        drop(store);
        let reopened = LocalStore::open_at(root_path).unwrap();
        assert_eq!(reopened.load_settings().ai.api_key, "sk-super-secret");
    }

    #[test]
    fn store_import_practice_wrong_book_and_stats() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let bank = store
            .import_bank_from_str("示例题库".into(), sample_json(), None)
            .unwrap();
        assert_eq!(store.list_banks().unwrap().len(), 1);
        assert_eq!(bank.chapters().len(), 2);

        let mut progress = store.load_progress(&bank.meta.id);
        let mut session = PracticeSession::build(&bank, &progress, PracticeMode::Sequential, None);

        // Answer Q1 wrong -> enters wrong book.
        let q1 = bank.question_by_id("T001").unwrap();
        assert!(session.toggle_option(q1, "B"));
        let (sel, ok) = session.submit_current(q1).unwrap();
        assert!(!ok);
        store
            .record_answer(&mut progress, &q1.id, sel, ok, 2)
            .unwrap();
        assert_eq!(progress.wrong_question_ids(), vec!["T001"]);

        // Answer Q1 right twice -> leaves wrong book.
        store
            .record_answer(&mut progress, &q1.id, vec!["A".into()], true, 2)
            .unwrap();
        assert_eq!(progress.wrong_question_ids(), vec!["T001"]);
        store
            .record_answer(&mut progress, &q1.id, vec!["A".into()], true, 2)
            .unwrap();
        assert!(progress.wrong_question_ids().is_empty());

        // Toggle favorite.
        assert!(store.toggle_favorite(&mut progress, "T002").unwrap());
        assert_eq!(progress.favorite_question_ids(), vec!["T002"]);

        let stats = compute_bank_stats(&bank, &progress);
        assert_eq!(stats.total_questions, 3);
        assert_eq!(stats.attempted_questions, 1);
        assert_eq!(stats.favorite_count, 1);
        assert_eq!(stats.total_attempts, 3);
        assert_eq!(stats.total_correct, 2);

        // Backup round-trip into a fresh store.
        let backup_file = dir.path().join("backup.json");
        store.export_backup(&backup_file).unwrap();
        let dir2 = TempDir::new().unwrap();
        let store2 = LocalStore::open_at(dir2.path().to_path_buf()).unwrap();
        assert_eq!(store2.import_backup(&backup_file).unwrap(), 1);
        assert_eq!(store2.list_banks().unwrap().len(), 1);
    }

    #[test]
    fn mock_exam_scoring_and_history() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let bank = store
            .import_bank_from_str("模拟考测试".into(), sample_json(), None)
            .unwrap();
        let mut progress = store.load_progress(&bank.meta.id);

        let cfg = MockExamConfig {
            title: "期中测验".into(),
            bank_ids: vec![],
            chapters: vec![],
            single_count: 1,
            multiple_count: 1,
            judge_count: 1,
            single_score: 1.0,
            multiple_score: 2.0,
            judge_score: 1.0,
            duration_minutes: 30,
            shuffle_questions: false,
        };
        let mut session =
            PracticeSession::build(&bank, &progress, PracticeMode::MockExam(cfg), None);
        assert_eq!(session.len(), 3);

        session.toggle_option(bank.question_by_id("T001").unwrap(), "A");
        session.toggle_option(bank.question_by_id("T002").unwrap(), "A");
        session.toggle_option(bank.question_by_id("T002").unwrap(), "B");
        session.toggle_option(bank.question_by_id("T002").unwrap(), "D");
        session.toggle_option(bank.question_by_id("T003").unwrap(), "B"); // wrong

        let result = session.finish_exam(&bank).unwrap();
        assert_eq!(result.correct_count, 2);
        assert!((result.earned_score - 3.0).abs() < 1e-4);
        assert!((result.max_score - 4.0).abs() < 1e-4);

        store.record_exam_result(&mut progress, result, 2).unwrap();
        assert_eq!(progress.exam_history.len(), 1);
        assert_eq!(progress.wrong_question_ids(), vec!["T003"]);
    }

    #[test]
    fn workspace_folders_sources_and_tantivy_chinese_search() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();

        let ws = store.create_workspace("分子生物学", "期末复习").unwrap();
        assert_eq!(ws.folder_name, "分子生物学");
        assert!(store.workspace_dir(&ws.id).unwrap().ends_with("分子生物学"));

        let md_path = dir.path().join("DNA复制讲义.md");
        std::fs::write(
            &md_path,
            "# DNA 半保留复制\nDNA 复制采用半保留复制机制，由解旋酶解开双链，DNA 聚合酶沿 5' 到 3' 方向合成新链。\n\n# 转录调控\n原核生物操纵子包括启动子、操纵基因与结构基因。",
        )
        .unwrap();

        let src = store.import_source_file(&ws.id, &md_path).unwrap();
        assert_eq!(src.meta.kind, SourceKind::Markdown);
        assert!(src.meta.chunk_count >= 2);

        let hits = store
            .search_workspace_sources(&ws.id, "半保留复制 解旋酶", true, 5)
            .unwrap();
        assert!(!hits.is_empty());
        assert!(hits[0].text.contains("半保留复制"));

        // Disabling source excludes it from AI-only retrieval.
        store
            .set_source_enabled(&ws.id, &src.meta.id, false)
            .unwrap();
        let hits_disabled = store
            .search_workspace_sources(&ws.id, "半保留复制", true, 5)
            .unwrap();
        assert!(hits_disabled.is_empty());

        // Multi-bank exam pool prevents duplicate ID collisions.
        let b1 = store
            .import_bank_str_into_workspace(&ws.id, "期中".into(), sample_json(), None)
            .unwrap();
        let b2 = store
            .import_bank_str_into_workspace(&ws.id, "期末".into(), sample_json(), None)
            .unwrap();
        let (pool, origins) = store.build_workspace_exam_pool(&ws.id, &[]).unwrap();
        assert_eq!(pool.questions.len(), 6);
        assert_eq!(origins.len(), 6);
        assert!(origins.values().any(|(bid, _)| bid == &b1.meta.id));
        assert!(origins.values().any(|(bid, _)| bid == &b2.meta.id));
    }

    #[test]
    fn migrates_legacy_flat_store_into_default_workspace() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("banks")).unwrap();
        std::fs::create_dir_all(dir.path().join("progress")).unwrap();
        let meta_json = r#"[{
            "id": "legacy-1",
            "name": "旧题库",
            "imported_at": "2026-01-01T00:00:00Z",
            "question_count": 3
        }]"#;
        std::fs::write(dir.path().join("index.json"), meta_json).unwrap();
        let parsed = parse_bank_json(sample_json()).unwrap();
        std::fs::write(
            dir.path().join("banks/legacy-1.json"),
            serde_json::to_string(&parsed.questions).unwrap(),
        )
        .unwrap();

        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let workspaces = store.list_workspaces().unwrap();
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].name, DEFAULT_WORKSPACE_NAME);
        let banks = store.list_banks_in_workspace(&workspaces[0].id).unwrap();
        assert_eq!(banks.len(), 1);
        assert_eq!(banks[0].id, "legacy-1");
        assert!(!dir.path().join("index.json").exists());
    }

    #[test]
    fn tantivy_schema_v1_migration_and_prefilter_limit_accuracy() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let ws = store.create_workspace("索引测试", "").unwrap();

        let d1 = dir.path().join("disabled.md");
        std::fs::write(&d1, "# 主题\n量子力学 量子力学 量子力学 量子力学 叠加态").unwrap();
        let d2 = dir.path().join("enabled.md");
        std::fs::write(&d2, "# 主题\n量子力学基础概念").unwrap();

        let s1 = store.import_source_file(&ws.id, &d1).unwrap();
        let s2 = store.import_source_file(&ws.id, &d2).unwrap();

        // Disable the higher-scoring document and request limit=1 -> BooleanQuery pre-filter
        // MUST return the enabled document instead of post-filtering to empty!
        store
            .set_source_enabled(&ws.id, &s1.meta.id, false)
            .unwrap();
        let hits = store
            .search_workspace_sources(&ws.id, "量子力学", true, 1)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_id, s2.meta.id);

        // Simulate stale schema v1 on disk -> reopening store safely rebuilds to v2 without panic.
        let index_dir = store.workspace_dir(&ws.id).unwrap().join(".index");
        std::fs::write(index_dir.join(".schema_version"), "1").unwrap();
        let store2 = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let hits2 = store2
            .search_workspace_sources(&ws.id, "量子力学", true, 1)
            .unwrap();
        assert_eq!(hits2.len(), 1);
        assert_eq!(hits2[0].source_id, s2.meta.id);
        assert_eq!(
            std::fs::read_to_string(index_dir.join(".schema_version"))
                .unwrap()
                .trim(),
            "2"
        );

        // Deleting a source removes it from both Tantivy index and embeddings.bin.
        store2
            .save_source_embeddings(
                &ws.id,
                &s2.meta.id,
                "emb-v1",
                vec![(s2.chunks[0].id.clone(), vec![0.5, 0.5])],
            )
            .unwrap();
        assert!(store2.has_source_embeddings(&ws.id, &s2.meta.id, "emb-v1"));
        store2.delete_source(&ws.id, &s2.meta.id).unwrap();
        assert!(!store2.has_source_embeddings(&ws.id, &s2.meta.id, "emb-v1"));
        let hits_after_del = store2
            .search_workspace_sources(&ws.id, "量子力学", true, 5)
            .unwrap();
        assert!(hits_after_del.is_empty());
    }

    #[test]
    fn migrates_legacy_progress_ai_chats_and_sanitizes_backup_folder_names() {
        let dir = TempDir::new().unwrap();
        let store = LocalStore::open_at(dir.path().to_path_buf()).unwrap();
        let ws = store.create_workspace("化学", "").unwrap();
        let bank = store
            .import_bank_str_into_workspace(&ws.id, "有机化学".into(), sample_json(), None)
            .unwrap();

        let mut progress = store.load_progress_in_workspace(&ws.id, &bank.meta.id);
        store
            .append_ai_message_in_workspace(
                &ws.id,
                &mut progress,
                "T001",
                AiRole::User,
                "旧版追问记录".into(),
            )
            .unwrap();
        store.flush().unwrap();

        // Calling list_chat_threads auto-migrates legacy progress.ai_chats into chats/*.json.
        let threads = store.list_chat_threads(&ws.id).unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].question_id.as_deref(), Some("T001"));
        assert_eq!(threads[0].messages[0].content, "旧版追问记录");

        // Legacy ai_chats is cleared and skipped when empty on serialization.
        store.flush().unwrap();
        let reloaded_prog = store.load_progress_in_workspace(&ws.id, &bank.meta.id);
        assert!(reloaded_prog.ai_chats.is_empty());
        let prog_json = serde_json::to_string(&reloaded_prog).unwrap();
        assert!(!prog_json.contains("ai_chats"));

        // Backup import sanitizes hostile folder_name values (no path traversal).
        let backup_path = dir.path().join("hostile_backup.json");
        store.export_backup(&backup_path).unwrap();
        let mut archive: BackupArchive =
            serde_json::from_str(&std::fs::read_to_string(&backup_path).unwrap()).unwrap();
        archive.workspaces[0].meta.folder_name = "../../etc/evil:dir".into();
        std::fs::write(&backup_path, serde_json::to_string(&archive).unwrap()).unwrap();

        let dir2 = TempDir::new().unwrap();
        let store2 = LocalStore::open_at(dir2.path().to_path_buf()).unwrap();
        store2.import_backup(&backup_path).unwrap();
        let restored_ws = store2.list_workspaces().unwrap();
        assert_eq!(restored_ws.len(), 1);
        assert!(!restored_ws[0].folder_name.contains(".."));
        assert!(!restored_ws[0].folder_name.contains('/'));
        assert!(!restored_ws[0].folder_name.contains(':'));
    }

    #[test]
    fn embeddings_config_citations_self_grade_and_extended_stats() {
        let chat = AiConfig {
            base_url: "https://api.example.com/v1/chat/completions".into(),
            api_key: "chat-key".into(),
            model: "gpt-4o-mini".into(),
            ..Default::default()
        };
        let mut emb = EmbeddingConfig::default();
        assert!(!emb.is_configured(&chat));
        emb.enabled = true;
        emb.model = "text-embedding-3-small".into();
        assert!(emb.is_configured(&chat));
        assert_eq!(
            emb.effective_embeddings_url(&chat),
            "https://api.example.com/v1/embeddings"
        );
        assert_eq!(emb.effective_api_key(&chat), "chat-key");

        // CitationRecord -> SourceLocationRef conversion.
        let local_cit = CitationRecord {
            label: "S1".into(),
            source_id: Some("src-1".into()),
            chunk_id: Some("src-1-c0001".into()),
            source_name: "讲义.pdf".into(),
            location: "第 3 页".into(),
            quote: "关键定义".into(),
            url: None,
        };
        let loc_ref = SourceLocationRef::try_from(&local_cit).unwrap();
        assert_eq!(loc_ref.chunk_id, "src-1-c0001");
        assert_eq!(loc_ref.quote.as_deref(), Some("关键定义"));

        let web_cit = CitationRecord {
            label: "W1".into(),
            source_id: None,
            chunk_id: None,
            source_name: "Web".into(),
            location: "https://example.com".into(),
            quote: "snippet".into(),
            url: Some("https://example.com".into()),
        };
        assert!(SourceLocationRef::try_from(&web_cit).is_err());

        // Self-grade + dynamic 5-type stats + FSRS counters.
        let json = r#"[
            {"id":"Q1","type":"single","stem":"S","options":{"A":"1"},"answer":["A"]},
            {"id":"Q2","type":"fill_blank","stem":"F","answer":["ans"]},
            {"id":"Q3","type":"short_answer","stem":"SA","explanation":"参考解析"}
        ]"#;
        let parsed = parse_bank_json(json).unwrap();
        let bank = QuestionBank::new(
            QuestionBankMeta {
                id: "b-mix".into(),
                workspace_id: "w1".into(),
                name: "混合题型".into(),
                description: String::new(),
                source_file: None,
                imported_at: Utc::now(),
                question_count: parsed.questions.len(),
            },
            parsed.questions,
        );
        let mut progress = BankProgressData::new("b-mix");
        let mut session = PracticeSession::build(&bank, &progress, PracticeMode::Sequential, None);
        let q3 = bank.question_by_id("Q3").unwrap();
        let (sel, ok) = session.submit_self_grade(q3, true).unwrap();
        assert!(ok);
        progress
            .questions
            .entry("Q3".into())
            .or_insert_with(|| QuestionProgress::new("Q3"))
            .apply_attempt(sel, ok, 2, Utc::now());
        // Mark Q3 as mature FSRS card.
        progress
            .questions
            .get_mut("Q3")
            .unwrap()
            .fsrs
            .as_mut()
            .unwrap()
            .stability = 30.0;

        let stats = compute_bank_stats(&bank, &progress);
        assert_eq!(stats.by_type.len(), 3);
        assert_eq!(stats.fsrs_mastered_count, 1);
        assert_eq!(stats.forecast_7_days.len(), 7);
    }
}
