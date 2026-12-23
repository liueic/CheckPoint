use checkpoint_core::SourceKind;
use gpui_kit::assets::{AllAssets, IconNamed};
use gpui_kit::{AssetSource, Result, SharedString, Styled as _, Svg, px, svg};
use std::borrow::Cow;

pub const APP_ICON_PATH: &str = "checkpoint/app-icon.svg";

const APP_ICON_SVG: &[u8] = include_bytes!("../assets/app-icon.svg");

const ICON_BRAND_MARK: &[u8] = include_bytes!("../assets/icons/brand-mark.svg");
const ICON_PRACTICE_BOOK: &[u8] = include_bytes!("../assets/icons/practice-book.svg");
const ICON_MOCK_EXAM_TIMER: &[u8] = include_bytes!("../assets/icons/mock-exam-timer.svg");
const ICON_REVIEW_ORBIT: &[u8] = include_bytes!("../assets/icons/review-orbit.svg");
const ICON_NOTEBOOK_STUDIO: &[u8] = include_bytes!("../assets/icons/notebook-studio.svg");
const ICON_CITATION_PIN: &[u8] = include_bytes!("../assets/icons/citation-pin.svg");
const ICON_SOURCE_HIGHLIGHT: &[u8] = include_bytes!("../assets/icons/source-highlight.svg");
const ICON_QUIZ_SPARK: &[u8] = include_bytes!("../assets/icons/quiz-spark.svg");
const ICON_PDF_DOC: &[u8] = include_bytes!("../assets/icons/pdf-doc.svg");
const ICON_SLIDE_DOC: &[u8] = include_bytes!("../assets/icons/slide-doc.svg");
const ICON_MARKDOWN_DOC: &[u8] = include_bytes!("../assets/icons/markdown-doc.svg");

const ILLUS_EMPTY_BANK: &[u8] = include_bytes!("../assets/illustrations/empty-bank.svg");
const ILLUS_EMPTY_WRONG: &[u8] = include_bytes!("../assets/illustrations/empty-wrong.svg");
const ILLUS_EMPTY_SOURCES: &[u8] = include_bytes!("../assets/illustrations/empty-sources.svg");

const EMBEDDED_ASSETS: &[(&str, &[u8])] = &[
    (APP_ICON_PATH, APP_ICON_SVG),
    ("checkpoint/icons/brand-mark.svg", ICON_BRAND_MARK),
    ("checkpoint/icons/practice-book.svg", ICON_PRACTICE_BOOK),
    ("checkpoint/icons/mock-exam-timer.svg", ICON_MOCK_EXAM_TIMER),
    ("checkpoint/icons/review-orbit.svg", ICON_REVIEW_ORBIT),
    ("checkpoint/icons/notebook-studio.svg", ICON_NOTEBOOK_STUDIO),
    ("checkpoint/icons/citation-pin.svg", ICON_CITATION_PIN),
    (
        "checkpoint/icons/source-highlight.svg",
        ICON_SOURCE_HIGHLIGHT,
    ),
    ("checkpoint/icons/quiz-spark.svg", ICON_QUIZ_SPARK),
    ("checkpoint/icons/pdf-doc.svg", ICON_PDF_DOC),
    ("checkpoint/icons/slide-doc.svg", ICON_SLIDE_DOC),
    ("checkpoint/icons/markdown-doc.svg", ICON_MARKDOWN_DOC),
    ("checkpoint/illustrations/empty-bank.svg", ILLUS_EMPTY_BANK),
    (
        "checkpoint/illustrations/empty-wrong.svg",
        ILLUS_EMPTY_WRONG,
    ),
    (
        "checkpoint/illustrations/empty-sources.svg",
        ILLUS_EMPTY_SOURCES,
    ),
];

/// Embedded bespoke Checkpoint SVGs with transparent fallback to `gpui_kit::assets::AllAssets`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckpointAssets;

impl CheckpointAssets {
    /// Returns all embedded Checkpoint asset paths.
    pub fn embedded_paths() -> impl Iterator<Item = &'static str> {
        EMBEDDED_ASSETS.iter().map(|(path, _)| *path)
    }
}

impl AssetSource for CheckpointAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        if let Some((_, bytes)) = EMBEDDED_ASSETS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut results: Vec<SharedString> = EMBEDDED_ASSETS
            .iter()
            .filter(|&(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect();
        let fallback = AllAssets.list(path)?;
        results.extend(fallback);
        Ok(results)
    }
}

/// Custom optical-stroke duotone icons crafted for Checkpoint.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CheckpointIcon {
    BrandMark,
    PracticeBook,
    MockExamTimer,
    ReviewOrbit,
    NotebookStudio,
    CitationPin,
    SourceHighlight,
    QuizSpark,
    PdfDoc,
    SlideDoc,
    MarkdownDoc,
}

impl CheckpointIcon {
    pub const ALL: &'static [Self] = &[
        Self::BrandMark,
        Self::PracticeBook,
        Self::MockExamTimer,
        Self::ReviewOrbit,
        Self::NotebookStudio,
        Self::CitationPin,
        Self::SourceHighlight,
        Self::QuizSpark,
        Self::PdfDoc,
        Self::SlideDoc,
        Self::MarkdownDoc,
    ];

    pub fn asset_path(self) -> &'static str {
        match self {
            Self::BrandMark => "checkpoint/icons/brand-mark.svg",
            Self::PracticeBook => "checkpoint/icons/practice-book.svg",
            Self::MockExamTimer => "checkpoint/icons/mock-exam-timer.svg",
            Self::ReviewOrbit => "checkpoint/icons/review-orbit.svg",
            Self::NotebookStudio => "checkpoint/icons/notebook-studio.svg",
            Self::CitationPin => "checkpoint/icons/citation-pin.svg",
            Self::SourceHighlight => "checkpoint/icons/source-highlight.svg",
            Self::QuizSpark => "checkpoint/icons/quiz-spark.svg",
            Self::PdfDoc => "checkpoint/icons/pdf-doc.svg",
            Self::SlideDoc => "checkpoint/icons/slide-doc.svg",
            Self::MarkdownDoc => "checkpoint/icons/markdown-doc.svg",
        }
    }

    /// Maps a study material file kind to its bespoke document icon.
    pub fn for_source_kind(kind: SourceKind) -> Self {
        match kind {
            SourceKind::Pdf => Self::PdfDoc,
            SourceKind::Pptx | SourceKind::Ppt => Self::SlideDoc,
            SourceKind::Markdown
            | SourceKind::Text
            | SourceKind::Docx
            | SourceKind::Doc
            | SourceKind::Xlsx
            | SourceKind::Xls => Self::MarkdownDoc,
        }
    }
}

impl IconNamed for CheckpointIcon {
    fn path(self) -> SharedString {
        self.asset_path().into()
    }
}

/// Minimalist line-art empty state illustrations.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CheckpointIllustration {
    EmptyBank,
    EmptyWrong,
    EmptySources,
}

impl CheckpointIllustration {
    pub const ALL: &'static [Self] = &[Self::EmptyBank, Self::EmptyWrong, Self::EmptySources];

    pub fn asset_path(self) -> &'static str {
        match self {
            Self::EmptyBank => "checkpoint/illustrations/empty-bank.svg",
            Self::EmptyWrong => "checkpoint/illustrations/empty-wrong.svg",
            Self::EmptySources => "checkpoint/illustrations/empty-sources.svg",
        }
    }

    pub fn path(self) -> SharedString {
        self.asset_path().into()
    }
}

/// Returns a themed SVG element for the given empty-state illustration.
pub fn illustration(kind: CheckpointIllustration) -> Svg {
    svg()
        .path(kind.path())
        .w(px(120.))
        .h(px(96.))
        .flex_shrink_0()
}
