<div align="center">

<img src="docs/assets/app-icon-rounded.png" width="112" height="112" alt="Checkpoint App Icon" />

# Checkpoint

**本地优先、原生高性能的桌面刷题与 NotebookLM 风格研学工作台**

基于 **Rust + GPUI Kit (`gpui-kit`)** 构建 · 零 Electron 开销 · 全键盘操作 · 可点击原文溯源 · FSRS-5 间隔重复

[![CI](https://github.com/liueic/CheckPoint/actions/workflows/ci.yml/badge.svg)](https://github.com/liueic/CheckPoint/actions/workflows/ci.yml)
[![Release](https://github.com/liueic/CheckPoint/actions/workflows/release.yml/badge.svg)](https://github.com/liueic/CheckPoint/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/liueic/CheckPoint?color=3B5BDB)](https://github.com/liueic/CheckPoint/releases)

</div>

---

## 界面预览

| 专注刷题 + AI 助教与 FSRS 记忆反馈 | 模拟考试与两级学科工作台 |
| :---: | :---: |
| ![刷题与 AI 助教](docs/screenshots/practice-ai-light.png) | ![模拟考试](docs/screenshots/mock-exam-light.png) |

| NotebookLM 风格「研学笔记本」与 AI 出题审阅台 |
| :---: |
| ![研学笔记本与 AI 出题](docs/screenshots/notebook-studio-light.png) |

---

## 核心特性

### 1. 高性能本地刷题与全真模拟考试
- **多学科文件夹管理**：按学科自动在本地创建独立目录，统一沉淀该学科的题库、复习资料、模拟考记录与 AI 对话；支持直接**拖拽 JSON / PDF / DOCX / PPTX / MD / 文件夹进窗口**一键归类导入。
- **五类题型全支持**：完整兼容 `single`（单选）、`multiple`（多选）、`judge`（判断），并扩展支持 `fill_blank`（填空题）与 `short_answer`（简答 / 闪卡自评模式）。
- **多种刷题模式**：顺序刷题（自动断点续刷）、章节专项（顶部轻量筛选）、随机抽题、错题重练、收藏专项、**FSRS 今日间隔复习**。
- **跨题库全真模拟考**：支持跨同科多份题库与章节混合组卷，自定义题型配额、分值与倒计时，交卷后自动批改、归因回原题库并生成薄弱考点报告。
- **万题级丝滑渲染**：核心状态采用 `Arc<QuestionBank>` + `Arc<BankStats>` 零克隆架构与 $O(1)$ 题号索引；答题卡使用 `v_virtual_list` 虚拟化，错题/收藏/原文阅读列表使用原生变高虚拟列表 `list()`。

### 2. NotebookLM 风格「研学笔记本」：可点击溯源问答 + 混合检索
- **多格式资料解析与语义切块**：内置 `unpdf` + `undoc` 本地解析 PDF / DOCX / DOC / PPTX / PPT / XLSX / Markdown / TXT，按标题层级、段落、代码块与表格边界进行语义切块，保留精确 `ChunkAnchor`（页码/幻灯片/章节路径/字符区间）并按 SHA-256 自动去重。
- **混合检索（BM25 + 语义向量 RRF）**：
  - 本地内存常驻 **Tantivy + Jieba** 中文全文检索引擎，支持 `BooleanQuery` 前置来源过滤与增量批量索引，离线响应 `< 5ms`；
  - 可选开启 OpenAI 兼容 `/v1/embeddings`（支持远程 API 或本地 Ollama `bge-m3` / `nomic-embed-text`），单文件原子二进制向量缓存配合 **Reciprocal Rank Fusion (RRF)** 融合检索，切换模型自动检测维度并安全回退。
- **可点击溯源高亮与多会话持久化**：
  - 支持学科级多会话 Notebook 聊天与单题上下文专属答疑，对话独立落盘持久化；
  - 支持**严格仅依资料（防幻觉）**模式、可选联网搜索（Tavily / Brave / SearXNG）、DeepSeek 等推理模型的思考过程折叠与 `MessageScroller` 帧节流自动滚底；
  - 生成完成后自动核验正文实际引用的 `[S1]`/`[W1]`，点击回复下方任意本地引用芯片，立即联动打开**「原文溯源阅读器」并滚动高亮对应段落**。

### 3. 透明可控的三阶段 AI 出题工作台（Studio）
- 不再黑盒生成直接覆盖：采用 **均衡抽样/大纲规划 → 分批结构化生成 → 逐题容错质检、去重与 `ChunkAnchor` 溯源绑定** 三阶段流式可取消管线。
- **人工审阅再入库**：在审阅台逐题预览题干、答案、解析并点击验证教材原文出处，自由勾选保留/剔除后一键「保存为新题库」或「追加到现有题库」。

### 4. FSRS-5 科学记忆调度与多维统计
- 内置纯 Rust **FSRS-5** 遗忘曲线调度器，答对/答错自动推进卡片状态，支持在解析区以「重来 / 困难 / 良好 / 简单」四档反馈精确调整记忆间隔（不重复计数）。
- 「复习与错题」中心整合 **今日待复习（FSRS）**、**错题本**、**收藏题目** 与 **学习统计**（覆盖率、正确率、薄弱考点 Top 10、每日刷题量与未来 7 日 FSRS 复习量预报）。

### 5. 原生 macOS 交互与定制视觉体系
- 遵循 **Apple macOS HIG** 与 **GPUI Kit Design Guides**：严格两级侧栏、定制 1.6px 光学线宽矢量 SVG 图标集、Apple Cobalt 语义主题（支持「跟随系统 / 浅色 / 深色」与 `⌘+`/`⌘-`/`⌘0` 全局 `rem` 无级缩放）。
- 内置 **`⌘K` 全局命令面板**（实时搜题、搜资料片段、切学科、执行操作）与丰富的右键上下文菜单。
- 所有本地写入经后台 `StorageActor` 300ms 合并防抖 + 写透缓存 + 退出/备份前同步 `flush()` 原子落盘，备份导出默认脱敏 API Key。

---

## 键盘快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `A–F` / `1–6` | 选择对应选项（多选题为勾选/取消） |
| `Enter` | 多选/填空提交答案，或进入下一题 |
| `←` / `→` | 上一题 / 下一题 |
| `S` / `⌘D` | 收藏 / 取消收藏当前题目 |
| `M` | 标记 / 取消标记待复查 |
| `⌘K` | 打开全局命令面板（搜题 / 搜资料 / 命令） |
| `⌘I` / `⌘⇧I` | 向 AI 追问当前题目 / 切换 AI 助教面板 |
| `⌘J` | 展开 / 收起答题卡 |
| `⌘\` | 展开 / 收起左侧边栏 |
| `⌘O` / `⌘⇧O` | 导入 JSON 题库 / 导入学习资料 |
| `⌘⇧N` | 新建学科文件夹 |
| `⌘+` / `⌘-` / `⌘0` | 放大 / 缩小 / 重置界面字号 |
| `⌘⇧L` | 切换外观主题 |
| `⌘,` / `⌘/` | 打开设置 / 查看快捷键速查 |

---

## JSON 题库格式

兼容顶层数组 `[...]` 与包装对象 `{ "name": "...", "description": "...", "questions": [...] }` 两种结构：

```json
{
  "name": "数据结构核心题库",
  "description": "考研与期末核心考点精选",
  "questions": [
    {
      "id": "DS001",
      "type": "single",
      "chapter": "二叉树与树",
      "topic": "二叉搜索树遍历",
      "difficulty": "基础",
      "stem": "对一棵非空二叉搜索树进行哪种遍历可以得到有序序列？",
      "options": { "A": "前序遍历", "B": "中序遍历", "C": "后序遍历", "D": "层序遍历" },
      "answer": ["B"],
      "explanation": "按「左-根-右」顺序中序遍历 BST 必然输出按键值递增的序列。",
      "source": "数据结构讲义 · 第 3 章",
      "tags": ["BST", "高频"]
    },
    {
      "id": "DS003",
      "type": "fill_blank",
      "chapter": "排序",
      "stem": "快速排序平均时间复杂度为 ______。",
      "options": {},
      "answer": ["O(n log n)", "O(nlogn)"],
      "explanation": "平衡划分下递归树高为 log n，每层扫描 O(n)。"
    },
    {
      "id": "DS004",
      "type": "short_answer",
      "chapter": "平衡树",
      "stem": "简述红黑树相比 AVL 树在高频写入场景下的核心优势。",
      "options": {},
      "answer": ["放宽平衡条件以换取插入/删除最多常数次旋转，写入开销更低。"]
    }
  ]
}
```

> `type` 支持 `single`、`multiple`、`judge`、`fill_blank`、`short_answer`（别名 `flashcard`）；`source_refs` 为可选字段，由 AI 出题自动写入以支持一键回源高亮。

---

## 快速开始

### 环境要求
- Rust 工具链（见 [rust-toolchain.toml](rust-toolchain.toml)）
- macOS / Linux / Windows 桌面环境

### 运行与构建

```bash
# 启动桌面应用
cargo run -p checkpoint

# 启动时自动导入指定 JSON 题库（可选）
CHECKPOINT_IMPORT_JSON=/path/to/bank.json cargo run -p checkpoint

# 指定独立本地数据目录（可选）
CHECKPOINT_DATA_DIR=/path/to/data cargo run -p checkpoint

# Release 优化构建
cargo build --release -p checkpoint
```

### 测试与检查

```bash
# 运行全工作区单元测试与 GPUI UI 集成测试
cargo test --workspace

# 严格 Clippy 静态检查
cargo clippy --workspace --all-targets -- -D warnings

# 代码格式检查
cargo fmt --all -- --check
```

### CI / CD 自动发布

- **持续集成（`.github/workflows/ci.yml`）**：每次推送到 `main` 或发起 PR 时，自动运行 `rustfmt`、`clippy -D warnings` 及 macOS / Linux / Windows 跨平台编译与测试。
- **自动发版（`.github/workflows/release.yml`）**：推送任意 `v*` 标签即可自动通过验证并构建 **macOS Apple Silicon (`.dmg`/`.zip`)、macOS Intel (`.dmg`/`.zip`)、Windows (`.zip`)、Linux (`.tar.gz`)** 安装包与 `SHA256SUMS.txt`，自动创建 GitHub Release（含自动生成的 Release Notes）：

```bash
git tag v0.1.0
git push origin v0.1.0
```

---

## 工程结构

```text
crates/
├── core/        # 题库 schema、FSRS-5 调度器、语义切块、Tantivy+Jieba 缓存、向量 RRF 与异步 StorageActor
├── ui/          # 定制 Apple-HIG SVG 矢量图标集、语义主题 Token、ActionRow、CitationChip 与原文溯源阅读器
├── ai/          # 连接池 SSE 流式对话、推理模型解析、Embedding 客户端、后置引用核验与三阶段出题管线
├── practice/    # 刷题画布（5 题型 + FSRS 反馈 + 出处芯片）、模拟考配置/报告与 v_virtual_list 答题卡
├── review/      # FSRS 今日待复习、可变高虚拟化错题本/收藏与学习统计面板
├── sources/     # NotebookLM 风格研学笔记本（资料库、全文检索阅读与三阶段 AI 出题审阅台）
├── assistant/   # 多会话持久化 AI 助教面板（MessageScroller、可点击溯源、严格防幻觉与联网检索）
├── settings/    # 400ms 防抖设置页、AI / Embedding / 联网搜索配置、外观缩放与脱敏备份
└── app/         # 精简应用壳层（两级侧栏、⌘K 命令面板、拖拽导入、三态右侧抽屉与 UI 集成测试）
```
