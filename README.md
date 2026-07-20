# FileJanitor

本地优先的文件整理与混合版本管理桌面应用（余庆杯 · AI 辅助编程主题）。

## v0.2 功能

- **工作区**：登记本机信任目录
- **文件浏览**：搜索、多选、按路径排序
- **规则整理**：递归整理（深度 3）、预览 → 确认 → 可撤销、自动快照
- **快照版本**：非 Git 路径文件快照与回滚
- **Git 增强**：status / diff / 建议 commit message / 本地 commit
- **AI**：可选开关，支持启发式（本地）或 LLM（远程 OpenAI 兼容 API，可配置）
  - AI 增强 commit message
  - AI 文件分类建议
- **查重**：SHA-256 哈希查重 + 移到复核区
- **大文件分析**：TOP-20 大文件列表及归档建议
- **设置页**：AI 配置、自动快照开关
- **云同步**：延后

## v0.1 基础

- 工作区管理
- 规则整理（预览/执行/撤销）
- 快照版本
- Git status + commit
- AI 开关（桩）

## 环境

已创建 conda 环境：

```bash
conda activate FileJanitor
```

另需本机：

- Node.js / npm
- Rust（`~/.cargo/bin` 在 PATH 中）
- Git（Git 功能）

```bash
# 从 environment.yml 复现
conda env create -f environment.yml
conda activate FileJanitor

export PATH="$HOME/.cargo/bin:$PATH"
npm install
npm run tauri dev
```

数据目录：`~/.filejanitor/`

## 文档

- 设计规格：`docs/superpowers/specs/2026-07-19-filejanitor-design.md`
- 实现计划：`docs/superpowers/plans/2026-07-19-filejanitor-mvp.md`
