# FileJanitor Project Map

> 面向未来 AI agent 的仓库地图。路径均相对仓库根目录；先检查 `git status`，再把当前工作树与 `README.md`/历史 commit 区分开。

## 1. 目标与边界

FileJanitor 是本地优先的 Tauri 2 桌面文件管家，面向课程资料、项目和论文目录。核心模型是“工作区 + 文件扫描 + 可确认的整理/维护操作 + 轻量版本管理”：Git 工作树走 Git status/diff/本地 commit 通道；非 Git 文件走 Snapshot 通道。AI 是可关闭的建议插件，不是执行权限；示例风格学习（`learn`）是纯本地统计，不依赖 AI、不上传数据；云同步、网盘和在线协作未实现。

所有破坏性动作应尽量遵循 `预览 → 用户确认 → 执行 → 可撤销/可恢复`。系统废纸篓操作可由 OS 恢复，但不进入 FileJanitor undo；`.filejanitor/trash` 的清空是永久删除。

## 2. 架构与关键入口

```text
src/main.tsx
  -> src/App.tsx（全局 UI state、选中工作区、invoke 编排）
     -> src/components/*（各 tab；Organize/Settings/Maintenance 也有局部 invoke）
        -> Tauri IPC invoke/listen
           -> src-tauri/src/lib.rs（全部 command 适配层与注册表）
              -> config / indexer / rules / learn / snapshot / maintain / git_bridge / ai
                 -> 本地文件系统、Git CLI、OS keychain、可选 OpenAI-compatible HTTP API
```

原生入口是 `src-tauri/src/main.rs` 的 `filejanitor_lib::run()`。`src-tauri/src/lib.rs::run()` 创建 Tauri Builder，初始化 `fs_watch`，注册 dialog/opener 插件，并在 `generate_handler![]` 中登记所有 IPC command。新增 command 必须同时完成：Rust `#[tauri::command]`、`generate_handler!` 注册、前端 `invoke` 调用和 `src/types.ts` 数据形状。

前端没有 service/store 层：`App.tsx` 是主要状态协调器，组件通过 props 回调操作它；`OrganizePanel.tsx`、`SettingsPanel.tsx`、`MaintenancePanel.tsx` 例外地直接调用 IPC。JS 参数通常使用 camelCase（例如 `workspaceId`），Rust 参数是 snake_case；返回结构多数保留 snake_case，`FilePreview` 明确用 camelCase 序列化。

## 3. 目录与模块职责

| 路径 | 职责 |
| --- | --- |
| `src/App.tsx` | 初始化、工作区/文件/快照/Git/AI state；搜索防抖、分页、快捷键、确认框、刷新和错误状态 |
| `src/components/` | `FilePanel` 浏览/预览/查重/重命名；`OrganizePanel` 规则与计划；`VersionsPanel` 快照；`GitPanel` status/diff/commit；`MaintenancePanel` 统计、清理、复核区；`SettingsPanel` AI/配置；另有 `WorkspacePanel`（工作区列表与操作历史）、`Header`/`TabNav`/`StatusBar` 壳组件 |
| `src/types.ts` | IPC DTO 的前端镜像与 `formatSize`；无自动生成的 schema |
| `src-tauri/src/lib.rs` | IPC 门面；工作区查找、路径边界检查、`spawn_blocking` 包装、undo 记录、命令注册 |
| `config.rs` | `AppConfig`/`Workspace`/`UndoLog`、数据目录、原子 JSON 写入、路径保护、跨盘文件移动、keychain、隐私排除（`privacy_excludes`：绝对路径子树 + 文件名通配，`privacy_excluded()` 是所有遍历共用的过滤器） |
| `indexer.rs` | `WalkDir` 扫描、Git root 识别、分页/搜索、内容全文搜索（`search_content`，跳过二进制/>4MB，每文件最多 5 条、全局封顶）、SHA-256 查重、大文件、`_DuplicatesReview` manifest 与恢复 |
| `categories.rs` | 28 类扩展名/文件名规则的唯一事实来源 |
| `rules.rs` | 整理规则/AI 整理计划、深度 3 扫描、冲突校验、链式移动拓扑排序、失败回滚、undo（幂等，可重试）；计划条目带 `in_git` 标记；默认规则来自 `categories::TABLE` |
| `learn.rs` | 从示例文件夹学习整理风格：本地统计（扩展名 ≥70% 多数派 + 文件名词元 ≥2 次出现且 ≥80% 纯度，含 camelCase/中文分词与停用词过滤），输出普通 `OrganizeRule` 列表，保存前不生效 |
| `snapshot.rs` | 快照元数据索引 + 内容寻址 blob 池（`snapshots/blobs/<sha256>`，相同内容只存一份，删除时回收无引用 blob；旧 `snapshots/<id>/` 布局恢复时兼容）；创建时跳过 Git 文件，恢复前全量校验并生成编号 `.bak-before-restore` |
| `maintain.rs` | 空目录暂存（执行前复查仍为空）、过期文件、工作区统计、批量重命名、手动移动（`preview_move_files` → OrganizePlan）、系统废纸篓 |
| `git_bridge.rs` | 发现 Git 根、解析 porcelain status、diff（最多 500 行）、按选中文件 commit |
| `ai.rs` | Off/Heuristic/LLM provider、分类/commit 建议、路径净化、最多 4000 项磁盘缓存（只缓存 LLM 真实答案，瞬时网络失败只做当次启发式兜底）、OpenAI-compatible 请求（60s 总超时 + 10s 连接超时）；LLM 批量分类按 60 个/请求分块且 token 预算随批大小，避免回复截断 |
| `fs_watch.rs` | `notify` 递归监听工作区；后端 600ms 静默后 emit `fs-changed`，`.filejanitor`/`_DuplicatesReview` 内的事件不计入（自家记账不触发刷新） |

## 4. 核心调用链与数据流

### 启动与刷新

React 首次加载调用 `get_app_info`、`get_auto_snapshot`、`list_workspaces`、`list_snapshots`。添加/移除/导入工作区后写 `config.json` 并调用 `fs_watch::sync()`。监听事件经 `fs-changed` 回到 `App.tsx`；前端再延迟 300ms 刷新文件列表（操作进行中挂起、空闲后补刷，最短间隔 2 秒），只有 `files`/`versions` tab 会响应该刷新。

### 文件浏览、查重与维护

`refreshFiles → list_files → config::load_config → indexer::list_files`。扫描按**目录名在任意深度**跳过 `.git`、`node_modules`、`target`、`.filejanitor`、`.venv`、`__pycache__`、`_DuplicatesReview`（把课程文件夹命名为其中之一会让它对扫描不可见），先按相对路径排序再分页。`in_git` 来自工作区内 Git roots，不代表后续所有操作都会排除 Git 文件。查重先按大小分组，再按 SHA-256 分组；组内路径排序确定，前端单选「保留哪份」后置为组首再移入复核区。大文件按大小取 TOP-N；统计、过期扫描和空目录清理各自重新遍历。文件页搜索框有「文件名 / 内容」两种模式：内容模式走 `search_files → indexer::search_content`，跳过二进制与 >4MB 文件。「移动到…」走 `preview_move_files → OrganizePlan`，与规则整理共用执行/撤销管线。**隐私排除**（`config.privacy_excludes`，v0.4.3）作用于所有遍历入口（列表/整理/查重/搜索/大文件/统计/过期/空目录/学习）：绝对路径条目隐藏整棵子树（写入时 canonicalize，command 入口用 `privacy_excluded_path` 兼容词法拼写），其余按文件名通配匹配（目录名命中即整棵隐藏）；被排除的文件不出现在任何结果里，`ai_classify_batch` 对它们返回 None（文件名不外发），`read_file_preview` 与 `create_snapshot` 直接拒绝，`apply_organize` 在执行阶段复查并拒绝包含排除路径的计划。

### 整理、重命名与撤销

`preview_organize` 使用保存的自定义规则，否则使用 `categories::TABLE` 生成的默认规则；规则按顺序 first-match-wins，最大递归深度为 3。自定义规则的来源之一是 `learn_rules_from_example`：只读扫描示例文件夹，统计学习出的规则进入规则编辑器，用户保存后才写入 `config.organize_rules`。`preview_ai_organize` 先规则匹配，再对未匹配文件批量分类，单次最多 300 个；LLM 请求按 60 个文件/批分块、回复 token 预算随批大小伸缩（防止 JSON 截断导致整批降级），结果经过 `sanitize_category_path` 和磁盘缓存。批量重命名在 `maintain::preview_batch_rename` 生成同样的 `OrganizePlan`。

确认后 `apply_organize` 重新读取配置并检查每个 source/target 在**命令所指定的工作区**内（不是任意已注册工作区），且不落在隐私排除范围内；可先创建 `before-organize` 快照，再由 `rules::apply_organize` 做全量存在性/重复目标校验和失败回滚。成功的 `MoveRecord` 通过 `push_undo_entry` 写入 `undo.json`（同时记录工作区名称与路径），最多保留 50 条。`undo_last_organize(workspaceId)` 取该工作区最近一条记录，反向移动并再次做路径校验；`list_undo_history` + `undo_entry(id)` 支撑工作区页的「操作历史」：工作区被移除后，撤销回退为「路径必须包含在记录的工作区根目录内」校验（`config::ensure_inside_root`），同路径重新注册的工作区也会匹配回正常校验。旧版本（无 `workspace_path`）的记录只能在工作区仍注册时撤销。空目录清理与复核区移动不走 plan 管线，但中途失败会回滚已移动项，且全部经 `push_undo_entry` 记账。

### 快照与 Git

`create_snapshot` 只接受工作区内路径，文件按 SHA-256 存入内容寻址池 `~/.filejanitor/snapshots/blobs/<hash>`（相同内容只存一份，blob 经唯一临时名写入后 rename），并将 hash/原路径写入 `snapshots_index.json`；Git root 内文件默认跳过。恢复优先从 blob 池取副本（旧版 `snapshots/<uuid>/` 布局回退兼容），覆盖当前文件前先编号备份。删除快照时回收不再被任何快照引用的 blob。Git 调用通过 `git_bridge` 执行外部 `git`：所有调用带 `-c core.quotePath=false` 且 porcelain 引号路径会被 C 风格解码（中文/空格文件名可正常提交与 diff）；status 用 porcelain v1 解析，AI 开启时替换建议 commit message；diff 使用 `--` 终止选项解析并截断 500 行；commit 用选中文件 `git add --` 后以 pathspec 限定 `git commit -- <files>`（不会带入用户在终端预 stage 的内容）。`git_status`/`git_commit`/`git_diff` command 层校验路径在已注册工作区内。

## 5. 持久化位置与模块依赖

`config::data_dir()` 使用 `FILEJANITOR_DATA_DIR`（测试覆盖）或 Unix 的 `HOME` / Windows 的 `USERPROFILE`（回退 `HOMEDRIVE` + `HOMEPATH`）下的 `.filejanitor`，并创建 `snapshots/`。主要文件是 `config.json`、`undo.json`、`snapshots_index.json`、`snapshots/blobs/`（内容寻址快照池，写入经唯一临时名 + rename，中断不会留下被后续信任的半成品 blob；旧快照的 `snapshots/<id>/` 布局仍被恢复逻辑识别）、`ai_cache.json`；这些 JSON 状态通过带随机后缀的 sibling temp 文件写入（Unix 权限 600），Unix 直接 rename 替换，Windows 先移除旧目标再 rename。快照索引、`config.json`（`CONFIG_LOCK`）与 `undo.json`（`UNDO_LOCK`）的读改写循环都有进程内锁串行化——同步与异步 command 真正并发运行；undo 记账统一走 `config::push_undo_entry`。工作区内部另有 `.filejanitor/trash/<timestamp>/` 与 `_DuplicatesReview/_manifest.json`（manifest 永不出现在复核区列表中，也不可被删除）。

依赖方向：`lib.rs` 依赖全部业务模块；`config` 是路径、持久化、移动基础；`categories` 被 `rules`、`ai`、`maintain` 共享；`indexer` 被 `rules`、`snapshot`、`maintain`、`git_bridge`、`learn` 复用；`rules` 提供通用 `OrganizePlan`/`undo_moves`；`learn` 只读扫描并产出 `rules::OrganizeRule`；`snapshot` 依赖 `config + indexer`；`fs_watch` 只依赖配置和 Tauri event。没有数据库或后台服务，扫描结果主要是按需计算并保存在 React state。

## 6. 测试、构建与运行

- Rust 测试全部内嵌于 `src-tauri/src/*.rs` 的 `#[cfg(test)]` 模块；当前工作树共 106 个测试，覆盖规则、学习、快照、路径保护、隐私排除、扫描/查重/内容搜索、维护（含 `..` 越界拒绝）、复核区 manifest 防护、AI（含 Git porcelain 引号解码、commit pathspec 隔离）、跨工作区/隐私伪造 plan 拒绝和完整 smoke flow。`FILEJANITOR_DATA_DIR` 是进程级环境变量，因此跨模块测试用 `config::TEST_DATA_LOCK` 串行化；快照和 AI 还有内部锁/全局缓存。
- `cargo test --manifest-path src-tauri/Cargo.toml`：完整后端测试；当前 106 passed、0 failed。不要把 `docs/superpowers/plans/` 里旧的“12 tests”当作现状。
- `npm run build`：`tsc` 严格类型检查 + Vite production bundle；当前通过。没有 JavaScript 测试 runner 或 coverage threshold。
- `npm run dev` 只启动 Vite；真实桌面运行用 `npm run tauri dev`。`src-tauri/tauri.conf.json` 会先运行前端，Vite 固定在 `1420`，HMR 使用 `1421`；发布构建是 `npm run tauri build`。
- Rust 格式检查应从根目录运行 `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`；当前工作树格式干净。设计文档和 MVP 计划在 `docs/superpowers/`，但它们可能落后于最新实现。

## 7. AI agent 易踩坑

1. **不要把前端 plan 当作可信执行凭据。** plan 在 UI 中停留期间文件可能被外部 watcher/用户改变；修改执行链时必须保留 apply 阶段的 source、target、workspace 边界和 collision re-check。
2. **路径校验有非存在目标的边界。** `ensure_inside_workspace` 对不存在路径会退回未 canonicalize 的原路径；自定义 `target_dir` 只在 LLM 路径上经过净化。任何新增移动/导入逻辑都要同时考虑 `..`、符号链接、尚不存在的目标和路径前缀。
3. **Git 通道不是全局隔离。** `FileEntry.in_git` 只是显示标记；整理、维护和扫描仍可能遍历 Git 工作树，只有快照明确跳过 Git root 内文件。v0.4.1 起整理/重命名/手动移动的计划条目带 `in_git` 标记并在 UI/确认框中警告，但不会阻止执行。
4. **undo、快照、系统废纸篓是三套机制。** undo 只记录 `MoveRecord` 且上限 50；快照是独立副本；移入 OS trash/永久清空不写 undo。复核区恢复会移除 manifest 后再写 undo，撤销恢复可能留下无原始位置的复核项。undo 记录在工作区移除后仍可撤销（边界退化为记录的工作区根目录），但「整理前自动快照」之外的场景没有内容级备份。
5. **批量重命名的预览与执行必须一起审查。** preview 的两遍校验允许“目标文件也会被移走”的链式情形；`rules::apply_organize` 会按依赖顺序执行链式移动（占位的源先走），逐项移动前复查目标仍未被占用，真正的交换环（a↔b）在执行前被拒绝。修改这条链时必须保持 preview/apply 语义一致。
6. **同步 command 可能阻塞。** 大多数 WalkDir/快照/AI/Git status 命令以及 undo、`git_commit`、`git_diff` 都包在 `spawn_blocking`；配置读写等轻量入口仍是同步函数。新增重 IO command 应沿用 blocking pool。
7. **新增任何遍历/读取入口必须接入隐私排除。** 每个走 `WalkDir` 的函数都以 `e.depth() > 0 && privacy_excluded(excludes, e.path())` 开头过滤（rules/indexer/maintain/learn 全部如此）；`ai_classify_batch`、`read_file_preview`、`create_snapshot` 有独立的排除防线。新增扫描、哈希、内容读取或把文件信息送出本机的路径时，同样要传入并检查 `cfg.privacy_excludes`，否则隐私承诺即被打破。
8. **集成 smoke test 是必要门槛。** `tests::test_full_workflow_smoke` 覆盖工作区注册、查重、重命名、undo、统计、空目录清理、快照恢复；修改路径/暂存区逻辑后必须重跑完整 suite，而不是只跑模块单测。
9. **Windows 环境变量与文件替换不能按 Unix 假设。** 桌面启动通常没有 `HOME`，且 `std::fs::rename` 不替换已有目标；新增持久化或用户目录逻辑应复用 `config::data_dir` / `config::atomic_write`。
10. **并发 command 是现实。** 同步与异步 command 在不同线程上真正并行；任何对 `config.json`/`undo.json` 的读改写必须持有 `CONFIG_LOCK`/`UNDO_LOCK`，undo 记账走 `push_undo_entry`。
11. **LLM 缓存只存真实答案。** `classify_batch` 的返回编码：`Some(category)` 真实答案可缓存，`Some("unknown")` 真实负答案可负缓存，`None`（网络失败等）绝不落盘、只做当次启发式兜底——新增 provider 必须遵守此协议。
