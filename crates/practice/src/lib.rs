mod answer_sheet;
mod exam_setup;

pub use answer_sheet::render_answer_sheet_panel;

use checkpoint_core::{
    BankProgressData, FsrsCardState, FsrsRating, MockExamConfig, MockExamResult, PracticeMode,
    PracticeSession, Question, QuestionBank, QuestionBankMeta, QuestionType, SourceLocationRef,
    preview_interval_label,
};
use checkpoint_ui::{
    ActionRow, CheckpointIcon, CheckpointIllustration, CheckpointThemeTokens, CitationChip,
    EmptyStateView, RoundedTier,
};
use chrono::Utc;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
    VirtualListScrollHandle, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    progress::Progress,
    scroll::ScrollableElement as _,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    actions, div, prelude::FluentBuilder as _, px, rems,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

pub const PRACTICE_KEY_CONTEXT: &str = "CheckpointPractice";

actions!(
    checkpoint_practice,
    [
        PrevQuestion,
        NextQuestion,
        SubmitOrNext,
        ToggleFlag,
        ToggleFavorite,
        SelectOptionA,
        SelectOptionB,
        SelectOptionC,
        SelectOptionD,
        SelectOptionE,
        SelectOptionF,
        AskAiCurrent,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", PrevQuestion, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("right", NextQuestion, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("enter", SubmitOrNext, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("s", ToggleFavorite, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("cmd-d", ToggleFavorite, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("m", ToggleFlag, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("1", SelectOptionA, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("a", SelectOptionA, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("2", SelectOptionB, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("b", SelectOptionB, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("3", SelectOptionC, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("c", SelectOptionC, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("4", SelectOptionD, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("d", SelectOptionD, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("5", SelectOptionE, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("e", SelectOptionE, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("6", SelectOptionF, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("f", SelectOptionF, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("cmd-i", AskAiCurrent, Some(PRACTICE_KEY_CONTEXT)),
        KeyBinding::new("ctrl-i", AskAiCurrent, Some(PRACTICE_KEY_CONTEXT)),
    ]);
}

#[derive(Debug, Clone)]
pub struct QuestionSnapshot {
    pub question: Question,
    pub user_selected: Vec<String>,
    pub has_submitted: bool,
}

#[derive(Debug, Clone)]
pub enum PracticeEvent {
    AnswerSubmitted {
        question_id: String,
        selected: Vec<String>,
        is_correct: bool,
    },
    SubmitSelfGrade {
        question_id: String,
        is_correct: bool,
    },
    FsrsRated {
        question_id: String,
        prior_state: Option<FsrsCardState>,
        rating: FsrsRating,
    },
    ExamFinished(MockExamResult),
    ToggleFavorite(String),
    AskAi(QuestionSnapshot),
    AskAiVariant(QuestionSnapshot),
    InspectSource(SourceLocationRef),
    QuestionChanged(Option<QuestionSnapshot>),
    ToggleAnswerSheet,
    RequestImportBank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PracticeSurface {
    Quiz,
    ExamSetup,
    ExamReport,
}

pub struct PracticeView {
    bank: Option<Arc<QuestionBank>>,
    progress: BankProgressData,
    workspace_name: Option<String>,
    workspace_banks: Vec<QuestionBankMeta>,
    workspace_exam_pool: Option<Arc<QuestionBank>>,
    workspace_exam_origins: HashMap<String, (String, String)>,
    workspace_exam_history: Vec<MockExamResult>,
    session: Option<PracticeSession>,
    surface: PracticeSurface,
    exam_draft: MockExamConfig,
    selected_exam_banks: HashSet<String>,
    selected_exam_chapters: HashSet<String>,
    auto_advance_on_correct: bool,
    show_explanation_immediately: bool,
    fill_blank_input: Entity<InputState>,
    fill_blank_synced_qid: Option<String>,
    fill_blank_draft: String,
    revealed_short_answers: HashSet<String>,
    fsrs_rated_map: HashMap<String, FsrsRating>,
    sheet_scroll_handle: VirtualListScrollHandle,
    focus_handle: FocusHandle,
    _exam_timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PracticeEvent> for PracticeView {}

impl Focusable for PracticeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PracticeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fill_blank_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入你的答案，按 Enter 提交…"));
        let sub = cx.subscribe_in(&fill_blank_input, window, |this, state, event, _, cx| {
            match event {
                InputEvent::Change => {
                    let val = state.read(cx).value().to_string();
                    this.fill_blank_draft = val.clone();
                    if let Some(q) = this.current_question()
                        && q.question_type == QuestionType::FillBlank
                        && let Some(session) = &mut this.session
                    {
                        session.set_text_answer(&q, val);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { shift, .. }
                    if !shift && this.surface == PracticeSurface::Quiz =>
                {
                    let should_submit = this.current_question().is_some_and(|q| {
                        q.question_type == QuestionType::FillBlank
                            && this
                                .session
                                .as_ref()
                                .is_some_and(|s| !s.mode.is_mock_exam() && !s.is_submitted(&q.id))
                    });
                    if should_submit {
                        this.submit_current_answer(cx);
                    }
                }
                _ => {}
            }
        });

        Self {
            bank: None,
            progress: BankProgressData::default(),
            workspace_name: None,
            workspace_banks: Vec::new(),
            workspace_exam_pool: None,
            workspace_exam_origins: HashMap::new(),
            workspace_exam_history: Vec::new(),
            session: None,
            surface: PracticeSurface::Quiz,
            exam_draft: MockExamConfig::default(),
            selected_exam_banks: HashSet::new(),
            selected_exam_chapters: HashSet::new(),
            auto_advance_on_correct: false,
            show_explanation_immediately: true,
            fill_blank_input,
            fill_blank_synced_qid: None,
            fill_blank_draft: String::new(),
            revealed_short_answers: HashSet::new(),
            fsrs_rated_map: HashMap::new(),
            sheet_scroll_handle: VirtualListScrollHandle::new(),
            focus_handle: cx.focus_handle().tab_stop(true),
            _exam_timer: None,
            _subscriptions: vec![sub],
        }
    }

    pub fn sheet_scroll_handle(&self) -> &VirtualListScrollHandle {
        &self.sheet_scroll_handle
    }

    pub fn set_preferences(
        &mut self,
        auto_advance_on_correct: bool,
        show_explanation_immediately: bool,
    ) {
        self.auto_advance_on_correct = auto_advance_on_correct;
        self.show_explanation_immediately = show_explanation_immediately;
    }

    pub fn set_bank(
        &mut self,
        bank: Option<Arc<QuestionBank>>,
        progress: BankProgressData,
        cx: &mut Context<Self>,
    ) {
        self._exam_timer = None;
        self.bank = bank;
        self.progress = progress;
        self.selected_exam_chapters.clear();
        self.revealed_short_answers.clear();
        self.fsrs_rated_map.clear();
        self.fill_blank_synced_qid = None;
        self.fill_blank_draft.clear();
        self.sync_exam_draft_limits();

        if let Some(bank) = &self.bank {
            let resume = self.progress.last_question_id.clone();
            self.session = Some(PracticeSession::build(
                bank,
                &self.progress,
                PracticeMode::Sequential,
                resume.as_deref(),
            ));
        } else {
            self.session = None;
        }
        self.surface = PracticeSurface::Quiz;
        self.emit_current_question(cx);
        cx.notify();
    }

    pub fn sync_progress(&mut self, progress: BankProgressData, cx: &mut Context<Self>) {
        self.progress = progress;
        cx.notify();
    }

    pub fn set_workspace_exam_data(
        &mut self,
        workspace_name: Option<String>,
        banks: Vec<QuestionBankMeta>,
        pool: Option<Arc<QuestionBank>>,
        origins: HashMap<String, (String, String)>,
        history: Vec<MockExamResult>,
        cx: &mut Context<Self>,
    ) {
        let ws_changed = self.workspace_name != workspace_name;
        self.workspace_name = workspace_name;
        self.workspace_banks = banks;
        self.workspace_exam_pool = pool;
        self.workspace_exam_origins = origins;
        self.workspace_exam_history = history;
        if ws_changed {
            self.selected_exam_banks.clear();
            self.selected_exam_chapters.clear();
        } else {
            let valid_ids: HashSet<&str> =
                self.workspace_banks.iter().map(|b| b.id.as_str()).collect();
            self.selected_exam_banks
                .retain(|id| valid_ids.contains(id.as_str()));
        }
        self.sync_exam_draft_limits();
        cx.notify();
    }

    pub fn start_mode(
        &mut self,
        mode: PracticeMode,
        resume_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self._exam_timer = None;
        let is_exam = mode.is_mock_exam();
        let target_bank = if is_exam {
            self.workspace_exam_pool.as_ref().or(self.bank.as_ref())
        } else {
            self.bank.as_ref()
        };
        let Some(bank) = target_bank else {
            return;
        };
        let session = PracticeSession::build(bank, &self.progress, mode, resume_id);
        self.session = Some(session);
        self.revealed_short_answers.clear();
        self.fsrs_rated_map.clear();
        self.fill_blank_synced_qid = None;
        self.fill_blank_draft.clear();
        self.surface = PracticeSurface::Quiz;
        if is_exam {
            self.start_exam_timer(cx);
        }
        self.emit_current_question(cx);
        cx.notify();
    }

    pub fn open_question_by_id(&mut self, question_id: &str, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session
            && let Some(ix) = session.question_ids.iter().position(|id| id == question_id)
        {
            session.jump_to(ix);
            self.fill_blank_synced_qid = None;
            self.surface = PracticeSurface::Quiz;
            self.emit_current_question(cx);
            cx.notify();
            return;
        }
        self.start_mode(PracticeMode::Sequential, Some(question_id), cx);
    }

    pub fn show_exam_setup(&mut self, cx: &mut Context<Self>) {
        self.sync_exam_draft_limits();
        self.surface = PracticeSurface::ExamSetup;
        cx.notify();
    }

    pub fn show_quiz(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none()
            && let Some(bank) = &self.bank
        {
            let resume = self.progress.last_question_id.clone();
            self.session = Some(PracticeSession::build(
                bank,
                &self.progress,
                PracticeMode::Sequential,
                resume.as_deref(),
            ));
        }
        self.surface = PracticeSurface::Quiz;
        self.emit_current_question(cx);
        cx.notify();
    }

    fn active_session_bank(&self) -> Option<&QuestionBank> {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.mode.is_mock_exam())
        {
            self.workspace_exam_pool
                .as_deref()
                .or(self.bank.as_deref())
        } else {
            self.bank.as_deref()
        }
    }

    fn active_session_bank_arc(&self) -> Option<Arc<QuestionBank>> {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.mode.is_mock_exam())
        {
            self.workspace_exam_pool
                .as_ref()
                .or(self.bank.as_ref())
                .map(Arc::clone)
        } else {
            self.bank.as_ref().map(Arc::clone)
        }
    }

    pub fn current_snapshot(&self) -> Option<QuestionSnapshot> {
        let bank = self.active_session_bank()?;
        let session = self.session.as_ref()?;
        let qid = session.current_question_id()?;
        let q = bank.question_by_id(qid)?.clone();
        let user_selected = session.current_selection().to_vec();
        let has_submitted = session.is_submitted(qid);
        Some(QuestionSnapshot {
            question: q,
            user_selected,
            has_submitted,
        })
    }

    pub fn session(&self) -> Option<&PracticeSession> {
        self.session.as_ref()
    }

    pub fn bank(&self) -> Option<&QuestionBank> {
        self.bank.as_deref()
    }

    pub fn bank_arc(&self) -> Option<Arc<QuestionBank>> {
        self.bank.as_ref().map(Arc::clone)
    }

    pub fn surface(&self) -> PracticeSurface {
        self.surface
    }

    pub fn jump_to_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session
            && session.jump_to(ix)
        {
            self.fill_blank_synced_qid = None;
            self.surface = PracticeSurface::Quiz;
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    pub(crate) fn sync_exam_draft_limits(&mut self) {
        let Some(bank) = self
            .workspace_exam_pool
            .as_deref()
            .or(self.bank.as_deref())
        else {
            return;
        };
        let (s, m, j) = self.available_exam_counts(bank);
        self.exam_draft.single_count = self.exam_draft.single_count.min(s);
        self.exam_draft.multiple_count = self.exam_draft.multiple_count.min(m);
        self.exam_draft.judge_count = self.exam_draft.judge_count.min(j);
        if self.exam_draft.total_requested() == 0 {
            self.exam_draft.single_count = s.min(30);
            self.exam_draft.multiple_count = m.min(20);
            self.exam_draft.judge_count = j.min(10);
        }
    }

    pub(crate) fn available_exam_counts(&self, bank: &QuestionBank) -> (usize, usize, usize) {
        let mut s = 0;
        let mut m = 0;
        let mut j = 0;
        for q in &bank.questions {
            if !self.selected_exam_banks.is_empty()
                && let Some((bid, _)) = q.id.split_once("::")
                && !self.selected_exam_banks.contains(bid)
            {
                continue;
            }
            if !self.selected_exam_chapters.is_empty()
                && !self.selected_exam_chapters.contains(&q.chapter)
            {
                continue;
            }
            match q.question_type {
                QuestionType::Single => s += 1,
                QuestionType::Multiple => m += 1,
                QuestionType::Judge => j += 1,
                QuestionType::FillBlank | QuestionType::ShortAnswer => {}
            }
        }
        (s, m, j)
    }

    fn start_exam_timer(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        let Some(session) = &mut view.session else {
                            return false;
                        };
                        if !session.mode.is_mock_exam() || session.exam_finished {
                            return false;
                        }
                        session.elapsed_seconds += 1;
                        let expired = session.remaining_seconds() == Some(0);
                        if expired {
                            view.commit_exam_finish(cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
        self._exam_timer = Some(task);
    }

    fn emit_current_question(&self, cx: &mut Context<Self>) {
        cx.emit(PracticeEvent::QuestionChanged(self.current_snapshot()));
    }

    fn current_question(&self) -> Option<Question> {
        let bank = self.active_session_bank()?;
        let session = self.session.as_ref()?;
        let qid = session.current_question_id()?;
        bank.question_by_id(qid).cloned()
    }

    fn handle_select_option(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(q) = self.current_question() else {
            return;
        };
        if !q.question_type.is_objective() {
            return;
        }
        let is_exam = self
            .session
            .as_ref()
            .is_some_and(|s| s.mode.is_mock_exam());
        let changed = self
            .session
            .as_mut()
            .is_some_and(|s| s.toggle_option(&q, key));
        if !changed {
            return;
        }
        // In instant practice mode, single-choice and judge questions grade immediately on click.
        if !is_exam && !q.question_type.is_multi() {
            self.submit_current_answer(cx);
        } else {
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    fn submit_current_answer(&mut self, cx: &mut Context<Self>) {
        let Some(q) = self.current_question() else {
            return;
        };
        let Some((selected, is_correct)) = self
            .session
            .as_mut()
            .and_then(|s| s.submit_current_with_progress(&q, &self.progress))
        else {
            return;
        };

        self.fsrs_rated_map.remove(&q.id);
        cx.emit(PracticeEvent::AnswerSubmitted {
            question_id: q.id.clone(),
            selected,
            is_correct,
        });

        if is_correct
            && self.auto_advance_on_correct
            && let Some(session) = &mut self.session
        {
            session.go_next();
            self.fill_blank_synced_qid = None;
        }
        self.emit_current_question(cx);
        cx.notify();
    }

    fn submit_self_grade(&mut self, is_correct: bool, cx: &mut Context<Self>) {
        let Some(q) = self.current_question() else {
            return;
        };
        let prior = self
            .progress
            .questions
            .get(&q.id)
            .and_then(|p| p.fsrs.clone());
        let submitted = self.session.as_mut().and_then(|s| {
            s.snapshot_prior_fsrs(&q.id, prior);
            s.submit_self_grade(&q, is_correct)
        });
        if submitted.is_none() {
            return;
        }

        self.fsrs_rated_map.remove(&q.id);
        cx.emit(PracticeEvent::SubmitSelfGrade {
            question_id: q.id.clone(),
            is_correct,
        });

        if is_correct
            && self.auto_advance_on_correct
            && let Some(session) = &mut self.session
        {
            session.go_next();
            self.fill_blank_synced_qid = None;
        }
        self.emit_current_question(cx);
        cx.notify();
    }

    fn commit_exam_finish(&mut self, cx: &mut Context<Self>) {
        self._exam_timer = None;
        let Some(bank) = self
            .workspace_exam_pool
            .as_ref()
            .or(self.bank.as_ref())
            .map(Arc::clone)
        else {
            return;
        };
        let result = self
            .session
            .as_mut()
            .and_then(|s| s.finish_exam(&bank));
        if let Some(mut res) = result {
            for rec in &mut res.records {
                if let Some((bid, orig_qid)) = self.workspace_exam_origins.get(&rec.question_id) {
                    rec.source_bank_id = Some(bid.clone());
                    rec.source_question_id = Some(orig_qid.clone());
                }
            }
            self.workspace_exam_history.insert(0, res.clone());
            self.surface = PracticeSurface::ExamReport;
            cx.emit(PracticeEvent::ExamFinished(res));
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    fn request_finish_exam(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        if session.exam_finished {
            self.surface = PracticeSurface::ExamReport;
            cx.notify();
            return;
        }
        let unanswered = session.len().saturating_sub(session.answered_count());
        let desc = if unanswered > 0 {
            format!("当前还有 {unanswered} 道题未作答，交卷后将按 0 分计并生成成绩报告。")
        } else {
            "所有题目均已作答，交卷后立即批改并记录成绩。".to_string()
        };
        let entity = cx.entity().clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            alert
                .title("确认交卷？")
                .description(desc.clone())
                .confirm()
                .ok_text("立即交卷")
                .ok_variant(ButtonVariant::Primary)
                .cancel_text("继续答题")
                .on_ok(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.commit_exam_finish(cx));
                    true
                })
        });
    }

    fn on_prev(&mut self, _: &PrevQuestion, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface != PracticeSurface::Quiz {
            return;
        }
        if self.session.as_mut().is_some_and(|s| s.go_prev()) {
            self.fill_blank_synced_qid = None;
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    fn on_next(&mut self, _: &NextQuestion, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface != PracticeSurface::Quiz {
            return;
        }
        if self.session.as_mut().is_some_and(|s| s.go_next()) {
            self.fill_blank_synced_qid = None;
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    fn on_submit_or_next(&mut self, _: &SubmitOrNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface != PracticeSurface::Quiz {
            return;
        }
        let Some(q) = self.current_question() else {
            return;
        };
        let is_exam = self
            .session
            .as_ref()
            .is_some_and(|s| s.mode.is_mock_exam());
        let is_submitted = self
            .session
            .as_ref()
            .is_some_and(|s| s.is_submitted(&q.id));

        if !is_exam && !is_submitted && q.question_type == QuestionType::ShortAnswer {
            if !self.revealed_short_answers.contains(&q.id) {
                self.revealed_short_answers.insert(q.id);
                cx.notify();
            }
            return;
        }

        let has_selection = self
            .session
            .as_ref()
            .is_some_and(|s| !s.current_selection().is_empty());

        if !is_exam && !is_submitted && has_selection {
            self.submit_current_answer(cx);
        } else if self.session.as_mut().is_some_and(|s| s.go_next()) {
            self.fill_blank_synced_qid = None;
            self.emit_current_question(cx);
            cx.notify();
        }
    }

    fn on_toggle_flag(&mut self, _: &ToggleFlag, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.toggle_flag();
            cx.notify();
        }
    }

    fn on_toggle_favorite(&mut self, _: &ToggleFavorite, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(qid) = self
            .session
            .as_ref()
            .and_then(|s| s.current_question_id())
            .map(ToString::to_string)
        {
            cx.emit(PracticeEvent::ToggleFavorite(qid));
        }
    }

    fn on_option_a(&mut self, _: &SelectOptionA, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("A", cx);
        }
    }

    fn on_option_b(&mut self, _: &SelectOptionB, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("B", cx);
        }
    }

    fn on_option_c(&mut self, _: &SelectOptionC, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("C", cx);
        }
    }

    fn on_option_d(&mut self, _: &SelectOptionD, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("D", cx);
        }
    }

    fn on_option_e(&mut self, _: &SelectOptionE, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("E", cx);
        }
    }

    fn on_option_f(&mut self, _: &SelectOptionF, _: &mut Window, cx: &mut Context<Self>) {
        if self.surface == PracticeSurface::Quiz {
            self.handle_select_option("F", cx);
        }
    }

    fn on_ask_ai(&mut self, _: &AskAiCurrent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(snap) = self.current_snapshot() {
            cx.emit(PracticeEvent::AskAi(snap));
        }
    }

    pub(crate) fn render_empty_bank(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyStateView::new(
                    CheckpointIllustration::EmptyBank,
                    "导入你的第一份 JSON 题库",
                    "支持单选、多选、判断、填空与简答闪卡。导入后即可专注刷题、FSRS 间隔复习、模拟考试和溯源追问 AI。",
                )
                .action(
                    Button::new("empty-import-bank")
                        .primary()
                        .icon(LucideIcon::Upload)
                        .label("导入 JSON 题库…")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(PracticeEvent::RequestImportBank);
                        })),
                ),
            )
    }

    fn render_empty_session(&self, mode_label: String, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyStateView::new(
                    CheckpointIllustration::EmptyWrong,
                    format!("「{mode_label}」暂无题目"),
                    "你可以切换回顺序刷题，或开启一场新的模拟考试。",
                )
                .action(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("back-to-seq")
                                .primary()
                                .label("回到顺序刷题")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let resume = this.progress.last_question_id.clone();
                                    this.start_mode(PracticeMode::Sequential, resume.as_deref(), cx);
                                })),
                        )
                        .child(
                            Button::new("go-exam-setup")
                                .outline()
                                .label("配置模拟考")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_exam_setup(cx);
                                })),
                        ),
                ),
            )
    }

    fn render_quiz(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(bank) = self.active_session_bank_arc() else {
            return self.render_empty_bank(cx).into_any_element();
        };

        let (
            mode_label,
            active_chapter,
            is_exam,
            exam_finished,
            is_empty,
            qid_opt,
            total,
            current_ix,
            answered_count,
            remaining_seconds,
            elapsed_seconds,
        ) = match self.session.as_ref() {
            Some(s) => (
                s.mode.label(),
                match &s.mode {
                    PracticeMode::Chapter(ch) => Some(ch.clone()),
                    _ => None,
                },
                s.mode.is_mock_exam(),
                s.exam_finished,
                s.is_empty(),
                s.current_question_id().map(ToString::to_string),
                s.len(),
                s.current_ix,
                s.answered_count(),
                s.remaining_seconds(),
                s.elapsed_seconds,
            ),
            None => return self.render_empty_bank(cx).into_any_element(),
        };

        if is_empty {
            return self.render_empty_session(mode_label, cx).into_any_element();
        }
        let Some(qid) = qid_opt else {
            return self.render_empty_session(mode_label, cx).into_any_element();
        };
        let Some(question) = bank.question_by_id(&qid).cloned() else {
            return self.render_empty_session(mode_label, cx).into_any_element();
        };

        let (is_submitted, selected, is_flagged, is_correct_opt, prior_fsrs) = {
            let s = self.session.as_ref().expect("checked above");
            (
                s.is_submitted(&qid),
                s.current_selection().to_vec(),
                s.is_flagged(&qid),
                s.submitted_result(&qid),
                s.prior_fsrs_state(&qid),
            )
        };

        // Sync fill-blank input cleanly when navigating between FillBlank questions.
        if question.question_type == QuestionType::FillBlank
            && self.fill_blank_synced_qid.as_deref() != Some(qid.as_str())
        {
            let initial_text = selected.first().cloned().unwrap_or_default();
            self.fill_blank_synced_qid = Some(qid.clone());
            self.fill_blank_draft = initial_text.clone();
            self.fill_blank_input.update(cx, |input, cx| {
                input.set_value(initial_text, window, cx);
            });
        }

        let is_favorite = self
            .progress
            .questions
            .get(&qid)
            .is_some_and(|p| p.favorite);
        let wrong_count = self
            .progress
            .questions
            .get(&qid)
            .map_or(0, |p| p.wrong_count);

        let current_num = current_ix + 1;
        let progress_pct = if total == 0 {
            0.0
        } else {
            (answered_count as f32 / total as f32) * 100.0
        };

        let correct_answer = question.normalized_answer();
        let practice_entity = cx.entity().clone();
        let resume_id = self.progress.last_question_id.clone();
        let tokens = CheckpointThemeTokens::global(cx);

        // Whisper-quiet Notion-style page header: Mode switcher + Chapter filter
        let mode_control = if is_exam {
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(mode_label)
                .into_any_element()
        } else {
            let practice_for_menu = practice_entity.clone();
            let resume_for_menu = resume_id.clone();
            Button::new("mode-switcher-btn")
                .ghost()
                .small()
                .label(mode_label)
                .icon(LucideIcon::ChevronDown)
                .accessibility_label("切换刷题模式")
                .dropdown_menu(move |menu, _, _| {
                    let p_seq = practice_for_menu.clone();
                    let p_fsrs = practice_for_menu.clone();
                    let p_r20 = practice_for_menu.clone();
                    let p_r50 = practice_for_menu.clone();
                    let p_wrong = practice_for_menu.clone();
                    let p_fav = practice_for_menu.clone();
                    let p_exam = practice_for_menu.clone();
                    let resume = resume_for_menu.clone();
                    menu.item(
                        PopupMenuItem::new("顺序刷题")
                            .icon(CheckpointIcon::PracticeBook)
                            .on_click(move |_, _, cx| {
                                p_seq.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::Sequential, resume.as_deref(), cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("今日间隔复习 (FSRS)")
                            .icon(CheckpointIcon::ReviewOrbit)
                            .on_click(move |_, _, cx| {
                                p_fsrs.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::SpacedReview, None, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("随机 20 题")
                            .icon(LucideIcon::Shuffle)
                            .on_click(move |_, _, cx| {
                                p_r20.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::Random(20), None, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("随机 50 题")
                            .icon(LucideIcon::Shuffle)
                            .on_click(move |_, _, cx| {
                                p_r50.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::Random(50), None, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("错题重练")
                            .icon(LucideIcon::CircleAlert)
                            .on_click(move |_, _, cx| {
                                p_wrong.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::WrongReview, None, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("收藏专项")
                            .icon(LucideIcon::Star)
                            .on_click(move |_, _, cx| {
                                p_fav.update(cx, |v, cx| {
                                    v.start_mode(PracticeMode::Favorites, None, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("配置模拟考试…")
                            .icon(CheckpointIcon::MockExamTimer)
                            .on_click(move |_, _, cx| {
                                p_exam.update(cx, |v, cx| v.show_exam_setup(cx));
                            }),
                    )
                })
                .into_any_element()
        };

        let chapter_filter_btn = if !is_exam {
            let chapters = bank.chapters();
            let bank_total = bank.questions.len();
            let chapter_label = active_chapter
                .clone()
                .unwrap_or_else(|| "全部章节".to_string());
            let active_ch_for_menu = active_chapter.clone();
            let practice_for_ch = practice_entity.clone();
            let resume_for_ch = resume_id.clone();

            Some(
                Button::new("btn-chapter-filter")
                    .ghost()
                    .small()
                    .label(chapter_label)
                    .icon(LucideIcon::ChevronDown)
                    .accessibility_label("按章节筛选题目")
                    .dropdown_menu(move |menu, _, _| {
                        let p_all = practice_for_ch.clone();
                        let resume = resume_for_ch.clone();
                        let mut m = menu.scrollable(true).max_h(px(360.)).item(
                            PopupMenuItem::new(format!("全部章节（{bank_total}）"))
                                .checked(active_ch_for_menu.is_none())
                                .on_click(move |_, _, cx| {
                                    p_all.update(cx, |v, cx| {
                                        v.start_mode(
                                            PracticeMode::Sequential,
                                            resume.as_deref(),
                                            cx,
                                        );
                                    });
                                }),
                        );
                        if !chapters.is_empty() {
                            m = m.separator();
                            for ch in &chapters {
                                let ch_name = ch.name.clone();
                                let is_cur = active_ch_for_menu.as_deref() == Some(ch_name.as_str());
                                let p_ch = practice_for_ch.clone();
                                m = m.item(
                                    PopupMenuItem::new(format!("{} ({})", ch.name, ch.count))
                                        .checked(is_cur)
                                        .on_click(move |_, _, cx| {
                                            p_ch.update(cx, |v, cx| {
                                                v.start_mode(
                                                    PracticeMode::Chapter(ch_name.clone()),
                                                    None,
                                                    cx,
                                                );
                                            });
                                        }),
                                );
                            }
                        }
                        m
                    }),
            )
        } else {
            None
        };

        let top_bar = h_flex()
            .w_full()
            .justify_between()
            .gap_3()
            .px_6()
            .py_2p5()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .items_center()
                    .child(mode_control)
                    .when_some(chapter_filter_btn, |this, btn| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("·"),
                        )
                        .child(btn)
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{current_num} / {total}")),
                    )
                    .when(is_exam && !exam_finished, |this| {
                        let timer_text = if let Some(rem) = remaining_seconds {
                            format!("剩余 {:02}:{:02}", rem / 60, rem % 60)
                        } else {
                            format!(
                                "已用 {:02}:{:02}",
                                elapsed_seconds / 60,
                                elapsed_seconds % 60
                            )
                        };
                        let urgent = remaining_seconds.is_some_and(|r| r <= 300);
                        this.child(
                            Tag::secondary()
                                .rounded_full()
                                .when(urgent, |_| Tag::danger().rounded_full())
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(Icon::new(LucideIcon::Clock).small())
                                        .child(div().text_sm().child(timer_text)),
                                ),
                        )
                    })
                    .when(is_exam && exam_finished, |this| {
                        this.child(
                            Button::new("view-exam-report")
                                .outline()
                                .small()
                                .icon(LucideIcon::ChartBar)
                                .label("查看成绩报告")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.surface = PracticeSurface::ExamReport;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .flex_shrink_0()
                    .child(
                        Button::new("btn-toggle-flag")
                            .ghost()
                            .small()
                            .selected(is_flagged)
                            .aria_selected(is_flagged)
                            .icon(LucideIcon::Flag)
                            .accessibility_label(if is_flagged {
                                "取消待复查标记"
                            } else {
                                "标记待复查"
                            })
                            .tooltip(if is_flagged {
                                "取消待复查标记 (M)"
                            } else {
                                "标记待复查 (M)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.session {
                                    s.toggle_flag();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-toggle-favorite")
                            .ghost()
                            .small()
                            .selected(is_favorite)
                            .aria_selected(is_favorite)
                            .icon(LucideIcon::Star)
                            .accessibility_label(if is_favorite {
                                "取消收藏当前题目"
                            } else {
                                "收藏当前题目"
                            })
                            .tooltip(if is_favorite {
                                "取消收藏 (S / ⌘D)"
                            } else {
                                "收藏题目 (S / ⌘D)"
                            })
                            .on_click(cx.listener({
                                let qid = qid.clone();
                                move |_, _, _, cx| {
                                    cx.emit(PracticeEvent::ToggleFavorite(qid.clone()));
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-toggle-sheet")
                            .ghost()
                            .small()
                            .icon(LucideIcon::LayoutGrid)
                            .label("答题卡")
                            .tooltip("展开或收起答题卡 (⌘J)")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(PracticeEvent::ToggleAnswerSheet);
                            })),
                    )
                    .child(
                        Button::new("btn-ask-ai")
                            .outline()
                            .small()
                            .icon(LucideIcon::Sparkles)
                            .label("问 AI")
                            .tooltip("向 AI 提问当前题目 (⌘I)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(snap) = this.current_snapshot() {
                                    cx.emit(PracticeEvent::AskAi(snap));
                                }
                            })),
                    )
                    .when(is_exam && !exam_finished, |this| {
                        this.child(
                            Button::new("btn-finish-exam")
                                .primary()
                                .small()
                                .label("交卷")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.request_finish_exam(window, cx);
                                })),
                        )
                    }),
            );

        // Flush hairline progress indicator right beneath the header bar
        let progress_strip = div().w_full().child(
            Progress::new("practice-progress")
                .value(progress_pct)
                .xsmall()
                .accessibility_label(format!("会话进度：已答 {answered_count} / {total} 题")),
        );

        // Calm metadata line
        let mut meta_row = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(
                Tag::secondary()
                    .rounded(cx.theme().radius_tokens().sm)
                    .child(question.question_type.label()),
            )
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(question.id.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("·"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(question.chapter.clone()),
            );

        if !question.topic.is_empty() {
            meta_row = meta_row
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("›"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(question.topic.clone()),
                );
        }

        if !question.difficulty.is_empty() {
            meta_row = meta_row
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("·"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(question.difficulty.clone()),
                );
        }

        if is_flagged {
            meta_row = meta_row.child(
                Tag::warning()
                    .outline()
                    .rounded_full()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Icon::new(LucideIcon::Flag).xsmall())
                            .child("待复查"),
                    ),
            );
        }

        if wrong_count > 0 {
            meta_row = meta_row.child(
                Tag::warning()
                    .outline()
                    .rounded_full()
                    .child(format!("曾错 {wrong_count} 次")),
            );
        }

        // Interaction body varies by QuestionType
        let interaction_block = match question.question_type {
            QuestionType::Single | QuestionType::Multiple | QuestionType::Judge => {
                let is_multi = question.question_type.is_multi();
                let opt_list = question.ordered_options();
                let mut options_col = v_flex()
                    .id("practice-options-group")
                    .role(if is_multi {
                        Role::Group
                    } else {
                        Role::RadioGroup
                    })
                    .aria_label(if is_multi {
                        "多选选项列表"
                    } else {
                        "单选选项列表"
                    })
                    .gap_3()
                    .w_full();

                for (opt_key, opt_text) in opt_list {
                    let key_owned = opt_key.to_string();
                    let is_selected = selected.iter().any(|k| k == opt_key);
                    let is_answer = correct_answer.iter().any(|k| k == opt_key);

                    let (border_color, row_bg, badge_bg, badge_fg, trail_status) = if is_submitted {
                        if is_selected && is_answer {
                            (
                                cx.theme().success,
                                cx.theme().success.opacity(0.08),
                                cx.theme().success,
                                cx.theme().success_foreground,
                                Some((LucideIcon::CircleCheck, cx.theme().success, "答对了")),
                            )
                        } else if is_selected && !is_answer {
                            (
                                cx.theme().danger,
                                cx.theme().danger.opacity(0.08),
                                cx.theme().danger,
                                cx.theme().danger_foreground,
                                Some((LucideIcon::CircleX, cx.theme().danger, "你的选择")),
                            )
                        } else if !is_selected && is_answer {
                            (
                                cx.theme().success.opacity(0.7),
                                cx.theme().success.opacity(0.04),
                                cx.theme().success.opacity(0.18),
                                cx.theme().success,
                                Some((LucideIcon::Check, cx.theme().success, "正确答案")),
                            )
                        } else {
                            (
                                cx.theme().border,
                                cx.theme().background,
                                cx.theme().muted,
                                cx.theme().muted_foreground,
                                None,
                            )
                        }
                    } else if is_selected {
                        (
                            cx.theme().primary,
                            tokens.selected_option_bg,
                            cx.theme().primary,
                            cx.theme().primary_foreground,
                            is_multi.then_some((LucideIcon::Check, cx.theme().primary, "已选")),
                        )
                    } else {
                        (
                            cx.theme().border,
                            cx.theme().background,
                            cx.theme().muted,
                            cx.theme().foreground,
                            None,
                        )
                    };

                    let elem_id = SharedString::from(format!("opt-{}-{opt_key}", question.id));
                    let state_desc = if is_submitted {
                        if is_selected && is_answer {
                            "，已选中，回答正确"
                        } else if is_selected && !is_answer {
                            "，已选中，回答错误"
                        } else if is_answer {
                            "，正确答案"
                        } else {
                            ""
                        }
                    } else if is_selected {
                        "，已选中"
                    } else {
                        ""
                    };
                    let opt_aria =
                        SharedString::from(format!("选项 {opt_key}：{opt_text}{state_desc}"));

                    let keycap = div()
                        .flex_shrink_0()
                        .size(rems(1.9))
                        .when(is_multi, |d| d.rounded(cx.theme().radius_tokens().sm))
                        .when(!is_multi, |d| d.rounded_full())
                        .bg(badge_bg)
                        .text_color(badge_fg)
                        .text_sm()
                        .font_semibold()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(opt_key.to_string());

                    let row = ActionRow::new(elem_id)
                        .role(if is_multi {
                            Role::CheckBox
                        } else {
                            Role::RadioButton
                        })
                        .aria_label(opt_aria)
                        .selected(is_selected)
                        .rounded_tier(RoundedTier::Large)
                        .flex()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .gap_3p5()
                        .px_5()
                        .py_3()
                        .border_1()
                        .border_color(if is_selected || (is_submitted && is_answer) {
                            border_color
                        } else {
                            cx.theme().border
                        })
                        .bg(row_bg)
                        .on_click(cx.listener({
                            let key_owned = key_owned.clone();
                            move |this, _, _, cx| {
                                this.handle_select_option(&key_owned, cx);
                            }
                        }))
                        .child(keycap)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_base()
                                .line_height(rems(1.6))
                                .text_color(cx.theme().foreground)
                                .when(is_selected || (is_submitted && is_answer), |d| {
                                    d.font_medium()
                                })
                                .child(opt_text.to_string()),
                        )
                        .when_some(trail_status, |this, (icon, color, text)| {
                            this.child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1p5()
                                    .text_color(color)
                                    .child(div().text_xs().font_medium().child(text))
                                    .child(Icon::new(icon).small().text_color(color)),
                            )
                        });

                    options_col = options_col.child(row);
                }

                let needs_explicit_submit = !is_exam && !is_submitted && is_multi;
                v_flex()
                    .w_full()
                    .gap_3()
                    .when(is_multi && !is_submitted, |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("多选题：勾选全部符合题意的选项后点击「提交答案」或按 Enter"),
                        )
                    })
                    .child(options_col)
                    .when(needs_explicit_submit, |this| {
                        this.child(
                            h_flex().pt_1().child(
                                Button::new("btn-submit-multi")
                                    .primary()
                                    .label("提交答案")
                                    .disabled(selected.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_current_answer(cx);
                                    })),
                            ),
                        )
                    })
                    .into_any_element()
            }
            QuestionType::FillBlank => {
                let can_submit = !is_submitted && !self.fill_blank_draft.trim().is_empty();
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("填空题：输入答案后按 Enter 或点击「提交答案」判题"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2p5()
                            .items_center()
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.fill_blank_input)
                                        .disabled(is_submitted)
                                        .aria_label("填空答案输入框"),
                                ),
                            )
                            .when(!is_exam && !is_submitted, |this| {
                                this.child(
                                    Button::new("btn-submit-fill-blank")
                                        .primary()
                                        .label("提交答案")
                                        .disabled(!can_submit)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_current_answer(cx);
                                        })),
                                )
                            }),
                    )
                    .into_any_element()
            }
            QuestionType::ShortAnswer => {
                let revealed = is_submitted || self.revealed_short_answers.contains(&qid);
                if is_submitted {
                    div().into_any_element()
                } else if !revealed {
                    v_flex()
                        .w_full()
                        .gap_3()
                        .p_5()
                        .rounded(cx.theme().radius_tokens().lg)
                        .bg(tokens.subtle_surface)
                        .border_1()
                        .border_color(cx.theme().border)
                        .items_start()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("简答 / 闪卡自评：先在脑中回想关键要点，再展开参考答案自评记忆掌握度。"),
                        )
                        .child(
                            Button::new("btn-reveal-answer")
                                .primary()
                                .icon(LucideIcon::Eye)
                                .label("显示参考答案")
                                .on_click(cx.listener({
                                    let qid = qid.clone();
                                    move |this, _, _, cx| {
                                        this.revealed_short_answers.insert(qid.clone());
                                        cx.notify();
                                    }
                                })),
                        )
                        .into_any_element()
                } else {
                    let ref_answer = question.answer_display();
                    let has_extra_explanation = !question.explanation.trim().is_empty()
                        && question.explanation.trim() != ref_answer.trim();
                    v_flex()
                        .w_full()
                        .gap_4()
                        .p_5()
                        .rounded(cx.theme().radius_tokens().lg)
                        .bg(tokens.subtle_surface)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            v_flex()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(tokens.cobalt_text)
                                        .child("参考答案"),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .line_height(rems(1.7))
                                        .text_color(cx.theme().foreground)
                                        .child(ref_answer),
                                ),
                        )
                        .when(has_extra_explanation, |this| {
                            this.child(
                                v_flex()
                                    .gap_1()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("补充解析"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .line_height(rems(1.7))
                                            .text_color(cx.theme().foreground)
                                            .child(question.explanation.clone()),
                                    ),
                            )
                        })
                        .when(!is_exam, |this| {
                            this.child(
                                h_flex()
                                    .pt_2()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        Button::new("btn-self-grade-pass")
                                            .primary()
                                            .label("记住了 ✓")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.submit_self_grade(true, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("btn-self-grade-fail")
                                            .outline()
                                            .label("没记住 ×")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.submit_self_grade(false, cx);
                                            })),
                                    ),
                            )
                        })
                        .into_any_element()
                }
            }
        };

        // Explanation callout (with clickable CitationChips and FSRS memory feedback strip)
        let show_explanation =
            is_submitted && (self.show_explanation_immediately || exam_finished);
        let explanation_block = if show_explanation {
            let verdict_correct = is_correct_opt.unwrap_or(false);
            let mut tags_row = h_flex().gap_2().flex_wrap();
            for tag in &question.tags {
                tags_row = tags_row.child(Tag::secondary().rounded_full().child(tag.clone()));
            }

            let citation_chips = if !question.source_refs.is_empty() {
                let mut row = h_flex().gap_1p5().flex_wrap().items_center().child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child("原文出处"),
                );
                for (idx, anchor) in question.source_refs.iter().enumerate() {
                    let loc_ref = SourceLocationRef::from(anchor);
                    let chip_id = SharedString::from(format!("prac-cite-{}-{idx}", question.id));
                    row = row.child(
                        CitationChip::new(
                            chip_id,
                            format!("S{}", idx + 1),
                            anchor.source_name.clone(),
                            anchor.location.clone(),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(PracticeEvent::InspectSource(loc_ref.clone()));
                        })),
                    );
                }
                Some(row)
            } else {
                None
            };

            let fsrs_strip = if !is_exam && is_submitted {
                let now = Utc::now();
                let active_rating = self.fsrs_rated_map.get(&qid).copied().or(Some(
                    if verdict_correct {
                        FsrsRating::Good
                    } else {
                        FsrsRating::Again
                    },
                ));
                let ratings = [
                    (FsrsRating::Again, "again"),
                    (FsrsRating::Hard, "hard"),
                    (FsrsRating::Good, "good"),
                    (FsrsRating::Easy, "easy"),
                ];
                let mut strip = h_flex()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                Icon::new(CheckpointIcon::ReviewOrbit)
                                    .xsmall()
                                    .text_color(tokens.cobalt_text),
                            )
                            .child("记忆反馈"),
                    );

                for (rating, slug) in ratings {
                    let interval = preview_interval_label(prior_fsrs.as_ref(), rating, now);
                    let selected_btn = active_rating == Some(rating);
                    let qid_for_rate = qid.clone();
                    let prior_for_rate = prior_fsrs.clone();
                    strip = strip.child(
                        Button::new(SharedString::from(format!("fsrs-rate-{qid}-{slug}")))
                            .xsmall()
                            .outline()
                            .selected(selected_btn)
                            .aria_selected(selected_btn)
                            .label(format!("{} · {interval}", rating.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.fsrs_rated_map.insert(qid_for_rate.clone(), rating);
                                cx.emit(PracticeEvent::FsrsRated {
                                    question_id: qid_for_rate.clone(),
                                    prior_state: prior_for_rate.clone(),
                                    rating,
                                });
                                cx.notify();
                            })),
                    );
                }
                Some(strip)
            } else {
                None
            };

            Some(
                v_flex()
                    .w_full()
                    .mt_2()
                    .p_4()
                    .gap_2p5()
                    .rounded(cx.theme().radius_tokens().lg)
                    .bg(cx.theme().muted.opacity(0.65))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .justify_between()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2p5()
                                    .flex_wrap()
                                    .items_center()
                                    .child(if verdict_correct {
                                        Tag::success().rounded_full().child(
                                            h_flex()
                                                .gap_1()
                                                .child(Icon::new(LucideIcon::CircleCheck).xsmall())
                                                .child(if question.question_type.is_self_graded() {
                                                    "已记住"
                                                } else {
                                                    "回答正确"
                                                }),
                                        )
                                    } else {
                                        Tag::danger().rounded_full().child(
                                            h_flex()
                                                .gap_1()
                                                .child(Icon::new(LucideIcon::CircleX).xsmall())
                                                .child(if question.question_type.is_self_graded() {
                                                    "需巩固"
                                                } else {
                                                    "回答错误"
                                                }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_base()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(format!(
                                                "参考答案：{}",
                                                question.answer_display()
                                            )),
                                    )
                                    .when(
                                        !selected.is_empty()
                                            && !question.question_type.is_self_graded(),
                                        |this| {
                                            this.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!(
                                                        "你的作答：{}",
                                                        selected.join("、")
                                                    )),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                Button::new("explain-ask-ai")
                                    .ghost()
                                    .small()
                                    .icon(LucideIcon::Sparkles)
                                    .label("向 AI 追问解析")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(snap) = this.current_snapshot() {
                                            cx.emit(PracticeEvent::AskAi(snap));
                                        }
                                    })),
                            ),
                    )
                    .when(!question.explanation.trim().is_empty(), |this| {
                        this.child(
                            v_flex()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("参考解析"),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .line_height(rems(1.75))
                                        .text_color(cx.theme().foreground)
                                        .child(question.explanation.clone()),
                                ),
                        )
                    })
                    .when_some(citation_chips, |this, chips| this.child(chips))
                    .when(
                        !question.source.trim().is_empty() || !question.tags.is_empty(),
                        |this| {
                            this.child(
                                h_flex()
                                    .pt_1()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_2()
                                    .when(!question.source.trim().is_empty(), |row| {
                                        row.child(
                                            div()
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!("出处：{}", question.source)),
                                        )
                                    })
                                    .when(!question.tags.is_empty(), |row| row.child(tags_row)),
                            )
                        },
                    )
                    .when_some(fsrs_strip, |this, strip| this.child(strip)),
            )
        } else {
            None
        };

        // Context menu data for question stem / canvas
        let stem_for_copy = question.stem.clone();
        let qid_for_ctx = qid.clone();
        let practice_for_ctx = practice_entity.clone();
        let fav_ctx_label = if is_favorite {
            "取消收藏"
        } else {
            "收藏题目"
        };

        // Main scrollable Notion-style question canvas
        let question_body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .px_8()
                    .py_7()
                    .child(
                        v_flex()
                            .id(SharedString::from(format!("question-canvas-{}", question.id)))
                            .w_full()
                            .max_w(rems(46.0))
                            .gap_4()
                            .context_menu(move |menu, _, _| {
                                let stem = stem_for_copy.clone();
                                let qid_fav = qid_for_ctx.clone();
                                let p_fav = practice_for_ctx.clone();
                                let p_ai = practice_for_ctx.clone();
                                let p_var = practice_for_ctx.clone();
                                menu.item(
                                    PopupMenuItem::new("复制题干")
                                        .icon(LucideIcon::Copy)
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                stem.clone(),
                                            ));
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(fav_ctx_label)
                                        .icon(LucideIcon::Star)
                                        .on_click(move |_, _, cx| {
                                            p_fav.update(cx, |_, cx| {
                                                cx.emit(PracticeEvent::ToggleFavorite(
                                                    qid_fav.clone(),
                                                ));
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("向 AI 追问")
                                        .icon(LucideIcon::Sparkles)
                                        .on_click(move |_, _, cx| {
                                            p_ai.update(cx, |this, cx| {
                                                if let Some(snap) = this.current_snapshot() {
                                                    cx.emit(PracticeEvent::AskAi(snap));
                                                }
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("基于此题出变式题")
                                        .icon(CheckpointIcon::QuizSpark)
                                        .on_click(move |_, _, cx| {
                                            p_var.update(cx, |this, cx| {
                                                if let Some(snap) = this.current_snapshot() {
                                                    cx.emit(PracticeEvent::AskAiVariant(snap));
                                                }
                                            });
                                        }),
                                )
                            })
                            .child(meta_row)
                            .child(
                                div()
                                    .id(SharedString::from(format!("stem-{}", question.id)))
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .text_2xl()
                                    .font_semibold()
                                    .line_height(rems(2.25))
                                    .text_color(cx.theme().foreground)
                                    .child(question.stem.clone()),
                            )
                            .child(interaction_block)
                            .when_some(explanation_block, |this, block| this.child(block)),
                    ),
            );

        // Minimal, accessible bottom navigation footer with Kbd keycaps
        let footer = h_flex()
            .w_full()
            .justify_between()
            .gap_4()
            .px_6()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("btn-prev-q")
                            .outline()
                            .icon(LucideIcon::ChevronLeft)
                            .label("上一题")
                            .tooltip("上一题 (←)")
                            .disabled(current_ix == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.session.as_mut().is_some_and(|s| s.go_prev()) {
                                    this.fill_blank_synced_qid = None;
                                    this.emit_current_question(cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .when(!is_exam && is_submitted, |this| {
                        this.child(
                            Button::new("btn-retry-q")
                                .ghost()
                                .icon(LucideIcon::RotateCcw)
                                .label("重做本题")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &mut this.session {
                                        if let Some(id) =
                                            s.current_question_id().map(ToString::to_string)
                                        {
                                            this.revealed_short_answers.remove(&id);
                                            this.fsrs_rated_map.remove(&id);
                                        }
                                        s.retry_current();
                                        this.fill_blank_synced_qid = None;
                                        this.fill_blank_draft.clear();
                                        this.emit_current_question(cx);
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Kbd::label("A–F").outline())
                            .child("选择"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Kbd::label("Enter").outline())
                            .child("确认 / 下一题"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Kbd::label("← →").outline())
                            .child("切题"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Kbd::label("S").outline())
                            .child("收藏"),
                    ),
            )
            .child(
                Button::new("btn-next-q")
                    .primary()
                    .label(if current_num >= total {
                        "已是最后一题"
                    } else {
                        "下一题"
                    })
                    .icon(LucideIcon::ChevronRight)
                    .tooltip("下一题 (→)")
                    .disabled(current_num >= total)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.session.as_mut().is_some_and(|s| s.go_next()) {
                            this.fill_blank_synced_qid = None;
                            this.emit_current_question(cx);
                            cx.notify();
                        }
                    })),
            );

        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(top_bar)
            .child(progress_strip)
            .child(question_body)
            .child(footer)
            .into_any_element()
    }
}

impl Render for PracticeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.surface {
            PracticeSurface::Quiz => self.render_quiz(window, cx).into_any_element(),
            PracticeSurface::ExamSetup => self.render_exam_setup(window, cx).into_any_element(),
            PracticeSurface::ExamReport => self.render_exam_report(window, cx).into_any_element(),
        };

        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .key_context(PRACTICE_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_submit_or_next))
            .on_action(cx.listener(Self::on_toggle_flag))
            .on_action(cx.listener(Self::on_toggle_favorite))
            .on_action(cx.listener(Self::on_option_a))
            .on_action(cx.listener(Self::on_option_b))
            .on_action(cx.listener(Self::on_option_c))
            .on_action(cx.listener(Self::on_option_d))
            .on_action(cx.listener(Self::on_option_e))
            .on_action(cx.listener(Self::on_option_f))
            .on_action(cx.listener(Self::on_ask_ai))
            .child(body)
    }
}
