# FileJanitor

本地优先的文件整理与混合版本管理桌面应用（余庆杯 · AI 辅助编程主题）。

- **工作区**：登记本机信任目录
- **规则整理**：预览 → 确认 → 可撤销
- **快照版本**：非 Git 路径
- **Git 增强**：status / 建议 commit message / 本地 commit
- **AI**：可选开关（v0.1 为桩，规则引擎保底）
- **云同步**：延后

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
