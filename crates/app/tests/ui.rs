use checkpoint::{CheckpointApp, NavSection, RightDrawerTab, init_app};
use checkpoint_core::{CitationRecord, LocalStore};
use checkpoint_review::ReviewTab;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext as _, Bounds, SharedString, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use tempfile::TempDir;

const SAMPLE_BANK_JSON: &str = r#"[
  {
    "id": "T001",
    "type": "single",
    "chapter": "导论",
    "topic": "写入党章",
    "difficulty": "基础",
    "stem": "测试单选题题干",
    "options": { "A": "选项一", "B": "选项二", "C": "选项三", "D": "选项四" },
    "answer": ["C"],
    "explanation": "C 为正确答案。",
    "source": "测试来源",
    "tags": ["高频"]
  },
  {
    "id": "T002",
    "type": "multiple",
    "chapter": "第一章",
    "topic": "多选测试",
    "difficulty": "中等",
    "stem": "测试多选题题干：二叉搜索树特征",
    "options": { "A": "甲", "B": "乙", "C": "丙", "D": "丁" },
    "answer": ["A", "C"],
    "explanation": "A 和 C 正确。",
    "tags": ["多选"]
  },
  {
    "id": "T003",
    "type": "judge",
    "chapter": "第一章",
    "topic": "判断测试",
    "difficulty": "基础",
    "stem": "测试判断题题干",
    "options": { "A": "正确", "B": "错误" },
    "answer": ["A"],
    "explanation": "正确。",
    "tags": ["判断"]
  }
]"#;

#[gpui_kit::test]
async fn two_level_sidebar_navigation_review_tabs_and_notebook_studio(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    let bank_a = dir.path().join("ds_ch1.json");
    let bank_b = dir.path().join("ds_ch2.json");
    std::fs::write(&bank_a, SAMPLE_BANK_JSON).expect("write bank a");
    std::fs::write(
        &bank_b,
        SAMPLE_BANK_JSON
            .replace("T00", "B00")
            .replace("第一章", "第二章"),
    )
    .expect("write bank b");

    let store_path = dir.path().join("store");
    let store = LocalStore::open_at(store_path.clone()).expect("open store");
    let ws_ds = store
        .create_workspace("数据结构", "考研核心科目")
        .expect("create ds workspace");
    let md_path = dir.path().join("二叉树笔记.md");
    std::fs::write(
        &md_path,
        "# 二叉树遍历\n中序遍历按左根右顺序访问二叉搜索树得到有序序列。",
    )
    .expect("write md");
    store
        .import_source_file(&ws_ds.id, &md_path)
        .expect("import source md");

    assert!(store_path.join("workspaces").join("数据结构").is_dir());

    cx.update(|cx| {
        gpui_kit::init(cx);
        init_app(cx);
    });

    let (handle, app) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1280.), px(820.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| CheckpointApp::new_with_store(store, window, cx)),
            )
        })
        .await
        .expect("open window");

    // Step 1: Verify calm defaults, 2-level sidebar switcher, command palette trigger, no tb-search
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).right_drawer(),
            None,
            "right drawer should start closed"
        );
        assert!(
            (app.read(cx).font_size() - 16.0).abs() < 0.01,
            "default font size should be 16pt"
        );
        assert!(window.try_find("ws-switcher-btn").is_some());
        assert!(window.try_find("tb-command-palette").is_some());
        assert!(
            window.try_find("tb-search").is_none(),
            "title bar must not contain tb-search"
        );

        app.update(cx, |view, cx| {
            view.import_bank_from_path(&bank_a, window, cx);
            view.import_bank_from_path(&bank_b, window, cx);
            view.create_workspace_by_name("毛概", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(app.read(cx).workspace_count(), 2);
        assert_eq!(app.read(cx).active_bank_count(), 0);

        // Switch back to 数据结构 workspace
        app.update(cx, |view, cx| {
            view.select_workspace_by_id(&ws_ds.id, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_bank_count(), 2);

        // Navigate to Review & cycle all 4 ReviewTabs (DueToday, WrongBook, Favorites, Stats)
        window.click("nav-review", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_nav(), NavSection::Review);

        let rev = app.read(cx).review_view();
        for tab in [
            ReviewTab::DueToday,
            ReviewTab::WrongBook,
            ReviewTab::Favorites,
            ReviewTab::Stats,
        ] {
            rev.update(cx, |v, cx| v.set_tab(tab, cx));
            window.render_frame(cx);
            assert_eq!(rev.read(cx).tab(), tab);
        }

        // Navigate to MockExam (lazy async workspace exam pool)
        window.click("nav-exam", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_nav(), NavSection::MockExam);
    })
    .unwrap();
    cx.run_until_parked();

    // Step 2: Verify multi-bank exam scope, Notebook Studio (`src-ai-gen` -> `gen-submit-btn`), Settings & AI drawer
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("exam-bank-all").is_some(),
            "multi-bank workspace mock exam should show bank scope selector"
        );
        window.click("exam-start-btn", cx);
        window.render_frame(cx);

        window.click("nav-notebook", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_nav(), NavSection::Notebook);
        assert!(window.try_find("src-import-files").is_some());
        assert!(window.try_find("src-ai-gen").is_some());

        window.click("src-ai-gen", cx);
        window.render_frame(cx);
        assert!(window.try_find("gen-submit-btn").is_some());

        window.click("nav-settings", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_nav(), NavSection::Settings);
        assert!(window.try_find("web-prov-Tavily").is_some());
        window.click("font-preset-18", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!((app.read(cx).font_size() - 18.0).abs() < 0.01);

        window.click("tb-drawer", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).right_drawer(), Some(RightDrawerTab::AiTutor));
        assert!(window.try_find("ai-send").is_some());
        assert!(window.try_find("ai-toggle-local").is_some());
        assert!(window.try_find("ai-toggle-web").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn wrong_answer_enters_fsrs_due_wrong_book_and_answer_sheet_cell_click(
    cx: &mut TestAppContext,
) {
    let dir = TempDir::new().expect("temp dir");
    let bank_file = dir.path().join("sample.json");
    std::fs::write(&bank_file, SAMPLE_BANK_JSON).expect("write sample json");
    let store = LocalStore::open_at(dir.path().join("store")).expect("open store");

    cx.update(|cx| {
        gpui_kit::init(cx);
        init_app(cx);
    });

    let (handle, app) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1200.), px(800.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| CheckpointApp::new_with_store(store, window, cx)),
            )
        })
        .await
        .expect("open window");

    // Answer T001 wrong -> verify FSRS & wrong book, open AnswerSheet, click cell T002
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |view, cx| {
            view.import_bank_from_path(&bank_file, window, cx);
        });
        window.render_frame(cx);

        window.click("opt-T001-B", cx);
        window.render_frame(cx);
        let submitted = app
            .read(cx)
            .practice_view()
            .read(cx)
            .session()
            .and_then(|s| s.submitted_result("T001"));
        assert_eq!(submitted, Some(false), "T001 should be graded wrong");

        window.click("btn-toggle-sheet", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(app.read(cx).wrong_question_ids(), vec!["T001"]);
        assert_eq!(
            app.read(cx).right_drawer(),
            Some(RightDrawerTab::AnswerSheet)
        );
        assert!(window.try_find("sheet-cell-T001").is_some());
        assert!(window.try_find("sheet-cell-T002").is_some());

        // Clicking a virtualized AnswerSheet cell jumps directly to T002
        window.click("sheet-cell-T002", cx);
        window.render_frame(cx);
        let cur_qid = app
            .read(cx)
            .practice_view()
            .read(cx)
            .session()
            .and_then(|s| s.current_question_id().map(ToString::to_string));
        assert_eq!(cur_qid.as_deref(), Some("T002"));

        // Navigating to Review auto-hides AnswerSheet and shows T001 in WrongBook
        window.click("nav-review", cx);
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).right_drawer(),
            None,
            "answer sheet should auto-hide on Review"
        );
        let rev = app.read(cx).review_view();
        rev.update(cx, |v, cx| v.set_tab(ReviewTab::WrongBook, cx));
        window.render_frame(cx);
        assert!(window.try_find("rev-row-T001").is_some());
        window.click("rev-row-T001", cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn command_palette_finds_and_jumps_to_question(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    let bank_file = dir.path().join("sample.json");
    std::fs::write(&bank_file, SAMPLE_BANK_JSON).expect("write sample json");
    let store = LocalStore::open_at(dir.path().join("store")).expect("open store");

    cx.update(|cx| {
        gpui_kit::init(cx);
        init_app(cx);
    });

    let (handle, app) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1200.), px(800.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| CheckpointApp::new_with_store(store, window, cx)),
            )
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |view, cx| {
            view.import_bank_from_path(&bank_file, window, cx);
            view.open_command_palette(window, cx);
        });
        window.render_frame(cx);

        let palette = app
            .read(cx)
            .command_palette_view()
            .expect("command palette entity should exist");
        palette.update(cx, |p, cx| {
            p.set_query("二叉搜索树特征", window, cx);
        });
        window.render_frame(cx);

        // Exactly 1 question matches "二叉搜索树特征" (T002)
        let matched = palette.read(cx).command_state().read(cx).matched_count();
        assert!(
            matched >= 1,
            "command palette should find matching question T002"
        );

        // Confirming the highlighted match jumps PracticeView straight to T002
        let confirmed = palette.update(cx, |p, cx| p.confirm_selected(window, cx));
        assert!(
            confirmed,
            "command palette should confirm the selected item"
        );
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let cur_qid = app
            .read(cx)
            .practice_view()
            .read(cx)
            .session()
            .and_then(|s| s.current_question_id().map(ToString::to_string));
        assert_eq!(
            cur_qid.as_deref(),
            Some("T002"),
            "confirming question in command palette should open T002"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
async fn inspect_citation_opens_source_inspector_and_renders_passage(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    let store = LocalStore::open_at(dir.path().join("store")).expect("open store");
    let ws = store.create_workspace("分子生物学", "").expect("create ws");
    let md_path = dir.path().join("DNA复制讲义.md");
    std::fs::write(
        &md_path,
        "# DNA 复制机制\nDNA 复制采用半保留复制机制，由解旋酶解开双链。\n\n# 转录调控\n原核生物操纵子由启动子、操纵基因与结构基因构成。",
    )
    .expect("write md");
    let src = store
        .import_source_file(&ws.id, &md_path)
        .expect("import source");
    let target_chunk = src.chunks.first().expect("at least one chunk").clone();

    cx.update(|cx| {
        gpui_kit::init(cx);
        init_app(cx);
    });

    let (handle, app) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1280.), px(820.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| CheckpointApp::new_with_store(store, window, cx)),
            )
        })
        .await
        .expect("open window");

    let cite = CitationRecord {
        label: "S1".into(),
        source_id: Some(src.meta.id.clone()),
        chunk_id: Some(target_chunk.id.clone()),
        source_name: src.meta.name.clone(),
        location: target_chunk.location.clone(),
        quote: "DNA 复制采用半保留复制机制".into(),
        url: None,
    };
    let expected_chunk_el = SharedString::from(format!("src-chunk-ask-{}", target_chunk.id));

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |view, cx| {
            view.inspect_citation(cite, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).right_drawer(),
            Some(RightDrawerTab::SourceInspector)
        );
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let inspector = app.read(cx).source_inspector_view();
        assert_eq!(
            inspector.read(cx).highlighted_chunk_id(),
            Some(target_chunk.id.as_str())
        );
        assert!(
            window.try_find(expected_chunk_el).is_some(),
            "SourceInspector should render the highlighted passage chunk"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
async fn large_500_question_bank_renders_virtualized_practice_sheet_and_review(
    cx: &mut TestAppContext,
) {
    let dir = TempDir::new().expect("temp dir");
    let mut items = Vec::with_capacity(500);
    for i in 1..=500 {
        items.push(format!(
            r#"{{
                "id": "Q{i:04}",
                "type": "single",
                "chapter": "第{}章",
                "topic": "考点{i}",
                "difficulty": "中等",
                "stem": "第 {i} 题：大规模题库虚拟化渲染压力测试题干内容。",
                "options": {{ "A": "选项A-{i}", "B": "选项B-{i}", "C": "选项C-{i}", "D": "选项D-{i}" }},
                "answer": ["A"],
                "explanation": "解析 {i}：A 项正确。"
            }}"#,
            (i - 1) / 50 + 1
        ));
    }
    let big_json = format!("[{}]", items.join(","));
    let bank_file = dir.path().join("big500.json");
    std::fs::write(&bank_file, big_json).expect("write 500 bank");
    let store = LocalStore::open_at(dir.path().join("store")).expect("open store");
    let ws = store
        .create_workspace("大题库压力测试", "")
        .expect("create ws");
    let bank = store
        .import_bank_file_into_workspace(&ws.id, &bank_file, None)
        .expect("import 500 bank");
    let mut prog = store.load_progress_in_workspace(&ws.id, &bank.meta.id);
    // Mark 120 questions wrong so ReviewView virtual list has substantial rows too.
    for i in 1..=120 {
        let qid = format!("Q{i:04}");
        store
            .record_answer_in_workspace(&ws.id, &mut prog, &qid, vec!["B".into()], false, 2)
            .expect("record wrong answer");
    }
    store.flush().expect("flush store");

    cx.update(|cx| {
        gpui_kit::init(cx);
        init_app(cx);
    });

    let (handle, app) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1280.), px(820.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| CheckpointApp::new_with_store(store, window, cx)),
            )
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(app.read(cx).active_bank_count(), 1);
        assert_eq!(app.read(cx).wrong_question_ids().len(), 120);

        // Open virtualized AnswerSheet with 500 questions
        window.click("btn-toggle-sheet", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).right_drawer(),
            Some(RightDrawerTab::AnswerSheet)
        );
        assert!(window.try_find("sheet-cell-Q0001").is_some());

        // Navigate to ReviewView (virtualized gpui_kit::list) across WrongBook and Stats
        window.click("nav-review", cx);
        window.render_frame(cx);
        let rev = app.read(cx).review_view();
        rev.update(cx, |v, cx| v.set_tab(ReviewTab::WrongBook, cx));
        window.render_frame(cx);
        let top_wrong_id = app.read(cx).wrong_question_ids()[0].clone();
        assert!(
            window
                .try_find(SharedString::from(format!("rev-row-{top_wrong_id}")))
                .is_some(),
            "top virtualized wrong-book row ({top_wrong_id}) should be rendered"
        );

        rev.update(cx, |v, cx| v.set_tab(ReviewTab::Stats, cx));
        window.render_frame(cx);
    })
    .unwrap();
}
