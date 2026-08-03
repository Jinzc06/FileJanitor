import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { OrganizePlan, OrganizeRule, RulesInfo } from "../types";

interface OrganizePanelProps {
  plan: OrganizePlan | null;
  aiEnabled: boolean;
  activeName: string | null;
  busy: string | null;
  onPreview: () => void;
  onPreviewAi: () => void;
  onApply: () => void;
}

export default function OrganizePanel({
  plan,
  aiEnabled,
  activeName,
  busy,
  onPreview,
  onPreviewAi,
  onApply,
}: OrganizePanelProps) {
  const [rules, setRules] = useState<OrganizeRule[]>([]);
  const [isCustom, setIsCustom] = useState(false);
  const [showEditor, setShowEditor] = useState(false);
  const [savedMsg, setSavedMsg] = useState("");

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
      setSavedMsg("已恢复内置默认规则");
      setTimeout(() => setSavedMsg(""), 2500);
    } catch (e) {
      setSavedMsg(String(e));
    }
  }

  return (
    <section className="panel">
      <div className="row">
        <button onClick={onPreview} disabled={!activeName || !!busy}>
          {busy ? "处理中…" : "预览规则整理"}
        </button>
        <button onClick={onPreviewAi} disabled={!activeName || !!busy}>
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

      <div className="rule-editor">
        <div className="row inline">
          <button
            className="small"
            onClick={() => setShowEditor((v) => !v)}
            title="自定义整理规则"
          >
            {showEditor ? "收起规则编辑" : "编辑整理规则"}
          </button>
          <span className="meta">
            {isCustom ? `自定义规则（${rules.length} 条）` : "使用内置默认规则"}
          </span>
          {savedMsg && <em className="muted">{savedMsg}</em>}
        </div>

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
          <ul className="list">
          {plan.items.map((it) => (
            <li key={it.from} className="item col">
              <code>{it.from}</code>
              <span>→ {it.to}</span>
              <em>{it.reason}</em>
            </li>
          ))}
          {plan.items.length === 0 && (
            <li className="empty">没有需要移动的文件。</li>
          )}
          </ul>
        </>
      )}
    </section>
  );
}
