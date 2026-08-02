# FileJanitor

本地优先的文件整理与混合版本管理桌面应用（余庆杯 · AI 辅助编程主题）。

## v0.2 功能

- **工作区**：登记本机信任目录（禁止系统/家目录），移除需二次确认
- **文件浏览**：搜索、多选、按路径排序、Git 通道自动识别（单次遍历优化）
- **规则整理**：递归整理（深度 3）、预览 → 确认 → 可撤销、自动快照、危险操作二次确认
- **快照版本**：非 Git 路径文件快照与回滚、快照删除；索引原子写入 + 损坏自动恢复
- **Git 增强**：status / diff / 建议 commit message / 本地 commit
- **AI**：可选开关，支持启发式（本地）或 LLM（远程 OpenAI 兼容 API，可配置）
  - AI 增强 commit message
  - AI 文件分类建议（文件页勾选文件后点「AI 分类」）
- **查重**：SHA-256 哈希查重 + 移到复核区（路径保护，仅限工作区内）
- **大文件分析**：TOP-20 大文件列表及归档建议
- **设置页**：AI 配置、自动快照开关
- **性能**：扫描/查重/整理等重 IO 全部异步执行，不阻塞界面
- **云同步**：延后

## 环境与运行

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
