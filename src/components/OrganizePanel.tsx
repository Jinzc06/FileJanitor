import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type { LearnedRules, OrganizePlan, OrganizePlanItem, OrganizeRule, RulesInfo } from "../types";

interface OrganizePanelProps {
  plan: OrganizePlan | null;
  aiEnabled: boolean;
  activeName: string | null;
  activePath: string | null;
  busy: string | null;
  onPreview: () => void;
  onPreviewAi: () => void;
  onApply: () => void;
}

// ── Plan result tree ──────────────────────────────────────────────
// The plan's flat from→to list is hard to read; the tree shows the RESULT:
// the destination folders as a hierarchy with each incoming file (and where
// it comes from) nested inside.

interface TreeFile {
  name: string;
  /** Origin note relative to the workspace root; null when it adds nothing. */
  fromDisplay: string | null;
  in_git: boolean;
  reason: string;
}
interface TreeNode {
  dirs: Map<string, TreeNode>;
  files: TreeFile[];
}

function relativeMaybe(root: string | null, abs: string): string {
  if (root && abs.startsWith(root)) {
    const rel = abs.slice(root.length).replace(/^\/+/, "");
    if (rel) return rel;
  }
  return abs;
}

function buildTree(plan: OrganizePlan, root: string | null): TreeNode {
  const tree: TreeNode = { dirs: new Map(), files: [] };
  for (const it of plan.items as OrganizePlanItem[]) {
    const toRel = relativeMaybe(root, it.to);
    const segs = toRel.split("/");
    const fileName = segs.pop() ?? it.to;
    let node = tree;
    for (const seg of segs) {
      let child = node.dirs.get(seg);
      if (!child) {
        child = { dirs: new Map(), files: [] };
        node.dirs.set(seg, child);
      }
      node = child;
    }
    const fromRel = relativeMaybe(root, it.from);
    const toDir = toRel.split("/").slice(0, -1).join("/");
    const fromDir = fromRel.split("/").slice(0, -1).join("/");
    const oldName = fromRel.split("/").pop() ?? fromRel;
    const fromDisplay =
      fromDir === toDir
        ? oldName === fileName
          ? null // same folder, same name: cannot happen in a plan
          : `重命名自 ${oldName}`
        : fromDir === ""
          ? `← 根目录 · ${fromRel}`
          : `← ${fromRel}`;
    node.files.push({
      name: fileName,
      fromDisplay,
      in_git: !!it.in_git,
      reason: it.reason,
    });
  }
  return tree;
}

function countRecursive(node: TreeNode): number {
  let n = node.files.length;
  for (const child of node.dirs.values()) n += countRecursive(child);
  return n;
}

function TreeDir({
  name,
  node,
  depth,
  collapsed,
  toggle,
}: {
  name: string;
  node: TreeNode;
  depth: number;
  collapsed: Set<string>;
  toggle: (path: string) => void;
}) {
  const dirNames = [...node.dirs.keys()].sort((a, b) => a.localeCompare(b));
  return (
    <>
      {dirNames.map((dn) => {
        const child = node.dirs.get(dn)!;
        const path = `${name}/${dn}`;
        const isCollapsed = collapsed.has(path);
        const cnt = countRecursive(child);
        return (
          <li key={dn} className="plan-tree-node">
            <button
              className="plan-tree-dir"
              style={{ paddingLeft: depth * 16 + 8 }}
              onClick={() => toggle(path)}
              title={isCollapsed ? "展开" : "折叠"}
            >
              <span className="plan-tree-caret">{isCollapsed ? "▸" : "▾"}</span>
              <strong>{dn}</strong>
              <em>{cnt} 个文件</em>
            </button>
            {!isCollapsed && (
              <ul className="plan-tree-children">
                <TreeDir
                  name={path}
                  node={child}
                  depth={depth + 1}
                  collapsed={collapsed}
                  toggle={toggle}
                />
                {child.files
                  .slice()
                  .sort((a, b) => a.name.localeCompare(b.name))
                  .map((f) => (
                    <li key={f.name} className="plan-tree-file" style={{ paddingLeft: (depth + 1) * 16 + 8 }}>
                      <span className="plan-tree-name">
                        {f.name}
                        {f.in_git && (
                          <em className="git-flag" title="源文件位于 Git 仓库内">Git</em>
                        )}
                      </span>
                      {f.fromDisplay && (
                        <span className="plan-tree-from" title={f.reason}>
                          {f.fromDisplay}
                        </span>
                      )}
                    </li>
                  ))}
              </ul>
            )}
          </li>
        );
      })}
    </>
  );
}

function PlanTree({ plan, root }: { plan: OrganizePlan; root: string | null }) {
  const tree = useMemo(() => buildTree(plan, root), [plan, root]);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const toggle = (path: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };
  // Root-level files (moved into the workspace root itself) render flat.
  const rootFiles = tree.files.slice().sort((a, b) => a.name.localeCompare(b.name));
  return (
    <ul className="plan-tree">
      <TreeDir name="" node={tree} depth={0} collapsed={collapsed} toggle={toggle} />
      {rootFiles.map((f) => (
        <li key={f.name} className="plan-tree-file" style={{ paddingLeft: 8 }}>
          <span className="plan-tree-name">{f.name}</span>
          {f.fromDisplay && (
            <span className="plan-tree-from" title={f.reason}>
              {f.fromDisplay}
            </span>
          )}
        </li>
      ))}
    </ul>
  );
}

export default function OrganizePanel({
  plan,
  aiEnabled,
  activeName,
  activePath,
  busy,
  onPreview,
  onPreviewAi,
  onApply,
}: OrganizePanelProps) {
  const [rules, setRules] = useState<OrganizeRule[]>([]);
  const [isCustom, setIsCustom] = useState(false);
  const [showEditor, setShowEditor] = useState(false);
  const [savedMsg, setSavedMsg] = useState("");
  // Learning result notice — stays visible until the user saves or resets,
  // because learned rules are NOT active until explicitly saved.
  const [learnMsg, setLearnMsg] = useState<string | null>(null);
  const [privacyCount, setPrivacyCount] = useState(0);

  useEffect(() => {
    invoke<string[]>("get_privacy_excludes")
      .then((list) => setPrivacyCount(list.length))
      .catch(() => {});
  }, []);

  async function loadRules() {
    try {
      const info = await invoke<RulesInfo>("get_organize_rules");
      setRules(info.rules);
      setIsCustom(info.custom);
    } catch (e) {
      console.error(e);
    }
  }

  useEffect(() => {
    loadRules();
  }, []);

  /** Pick an example folder and learn its organizing style. Read-only: the
   * learned rules land in the editor for review; saving activates them. */
  async function learnFromExample() {
    const picked = await open({
      directory: true,
      multiple: false,
      title: "选择一个整理好的示例文件夹（只读取，不修改）",
    });
    if (!picked || Array.isArray(picked)) return;
    try {
      const learned = await invoke<LearnedRules>("learn_rules_from_example", {
        path: picked,
      });
      setRules(learned.rules);
      setShowEditor(true);
      setSavedMsg("");
      setLearnMsg(
        learned.rules.length === 0
          ? `没有从该文件夹学到规则（${learned.report}）。示例文件夹里需要有已归类的子目录结构。`
          : `${learned.report}。尚未保存——可在下表审查/修改后点「保存规则」。`,
      );
    } catch (e) {
      setLearnMsg(`学习失败：${String(e)}`);
    }
  }

  function updateRule(i: number, patch: Partial<OrganizeRule>) {
    setRules((prev) => prev.map((r, idx) => (idx === i ? { ...r, ...patch } : r)));
  }

  function addRule() {
    setRules((prev) => [
      ...prev,
      { extension: null, name_contains: null, target_dir: "" },
    ]);
  }

  function removeRule(i: number) {
    setRules((prev) => prev.filter((_, idx) => idx !== i));
  }

  async function saveRules() {
    const valid = rules.filter((r) => r.target_dir.trim() !== "");
    try {
      const info = await invoke<RulesInfo>("set_organize_rules", {
        rules: valid,
      });
      setRules(info.rules);
      setIsCustom(info.custom);
      setLearnMsg(null);
      setSavedMsg(`已保存 ${info.rules.length} 条规则`);
      setTimeout(() => setSavedMsg(""), 2500);
    } catch (e) {
      setSavedMsg(String(e));
    }
  }

  async function resetRules() {
    try {
      const info = await invoke<RulesInfo>("set_organize_rules", {
        rules: null,
      });
      setRules(info.rules);
      setIsCustom(false);
      setLearnMsg(null);
      setSavedMsg("已恢复内置默认规则");
      setTimeout(() => setSavedMsg(""), 2500);
    } catch (e) {
      setSavedMsg(String(e));
    }
  }

  return (
    <section className="panel">
      <div className="row">
        <button className="secondary" onClick={onPreview} disabled={!activeName || !!busy}>
          {busy ? "处理中…" : "预览规则整理"}
        </button>
        <button className="secondary" onClick={onPreviewAi} disabled={!activeName || !!busy}>
          {busy ? "处理中…" : "AI 智能整理"}
        </button>
        <button onClick={onApply} disabled={!plan?.items.length || !!busy}>
          确认执行（{plan?.items.length ?? 0}）
        </button>
      </div>
      {aiEnabled ? (
        <p className="hint">
          AI 已开启：规则未覆盖的文件会交给 AI 分类（带缓存，重复整理不重复计费）。
        </p>
      ) : (
        <p className="hint muted">
          AI 未开启：AI 整理只会应用规则匹配部分。可在设置页接入 OpenAI 兼容 API。
        </p>
      )}
      {privacyCount > 0 && (
        <p className="hint">
          🔒 隐私排除已生效（{privacyCount} 条）：被排除的文件/文件夹不参与整理，也不会被读取或外发；在设置页管理排除项。
        </p>
      )}

      <div className="rule-editor">
        <div className="row inline">
          <button
            className="small"
            onClick={() => setShowEditor((v) => !v)}
            title="自定义整理规则"
          >
            {showEditor ? "收起规则编辑" : "编辑整理规则"}
          </button>
          <button
            className="small"
            onClick={learnFromExample}
            title="选择一个整理好的文件夹，本地统计学习其归类风格（不需要 AI）"
          >
            从示例文件夹学习规则
          </button>
          <span className="meta">
            {isCustom ? `自定义规则（${rules.length} 条）` : "使用内置默认规则"}
          </span>
          {savedMsg && <em className="muted">{savedMsg}</em>}
        </div>
        {learnMsg && <p className="hint">{learnMsg}</p>}

        {showEditor && (
          <div className="rule-table-wrap">
            <table className="rule-table">
              <thead>
                <tr>
                  <th>扩展名（可选）</th>
                  <th>文件名包含（可选）</th>
                  <th>目标文件夹</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {rules.map((r, i) => (
                  <tr key={i}>
                    <td>
                      <input
                        value={r.extension ?? ""}
                        placeholder="pdf"
                        onChange={(e) =>
                          updateRule(i, {
                            extension: e.target.value.trim() || null,
                          })
                        }
                      />
                    </td>
                    <td>
                      <input
                        value={r.name_contains ?? ""}
                        placeholder="实验报告"
                        onChange={(e) =>
                          updateRule(i, {
                            name_contains: e.target.value.trim() || null,
                          })
                        }
                      />
                    </td>
                    <td>
                      <input
                        value={r.target_dir}
                        placeholder="课程/操作系统"
                        onChange={(e) => updateRule(i, { target_dir: e.target.value })}
                      />
                    </td>
                    <td>
                      <button className="danger small" onClick={() => removeRule(i)}>
                        删
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            <div className="row inline">
              <button className="small" onClick={addRule}>
                + 添加规则
              </button>
              <button className="small" onClick={saveRules}>
                保存规则
              </button>
              <button className="small" onClick={resetRules}>
                恢复默认
              </button>
            </div>
            <p className="meta">
              规则按顺序匹配，命中即停止；目标文件夹相对于工作区根目录。保存后「预览规则整理」立即生效。
            </p>
          </div>
        )}
      </div>

      {!plan && <p className="empty">点击「预览规则整理」或「AI 智能整理」查看将要移动的文件。</p>}
      {plan && (
        <>
          {plan.note && <p className="hint warn-text">{plan.note}</p>}
          {(() => {
            const gitCount = plan.items.filter((i) => i.in_git).length;
            return gitCount > 0 ? (
              <p className="hint warn-text">
                ⚠️ {gitCount} 项来自 Git 仓库内：移动会改变仓库工作树，建议这些文件改用
                Git 通道（状态/提交）管理。
              </p>
            ) : null;
          })()}
          {plan.items.length > 0 ? (
            <div className="plan-tree-wrap">
              <p className="meta">整理后的目录结构（悬停文件名可查看命中规则）：</p>
              <PlanTree plan={plan} root={activePath} />
            </div>
          ) : (
            <p className="empty">没有需要移动的文件。</p>
          )}
        </>
      )}
    </section>
  );
}
