import type { OrganizePlan } from "../types";

interface OrganizePanelProps {
  plan: OrganizePlan | null;
  aiEnabled: boolean;
  activeName: string | null;
  busy: string | null;
  onPreview: () => void;
  onApply: () => void;
}

export default function OrganizePanel({
  plan,
  aiEnabled,
  activeName,
  busy,
  onPreview,
  onApply,
}: OrganizePanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <button onClick={onPreview} disabled={!activeName || !!busy}>
          {busy ? "处理中…" : "预览默认规则整理"}
        </button>
        <button onClick={onApply} disabled={!plan?.items.length || !!busy}>
          确认执行
        </button>
      </div>
      {aiEnabled && (
        <p className="hint">
          AI 已开启：分类建议由 AI 增强；文件归类更精准。
        </p>
      )}
      {!plan && <p className="empty">点击预览，查看将要移动的文件。</p>}
      {plan && (
        <ul className="list">
          {plan.items.map((it) => (
            <li key={it.from} className="item col">
              <code>{it.from}</code>
              <span>→ {it.to}</span>
              <em>{it.reason}</em>
            </li>
          ))}
          {plan.items.length === 0 && (
            <li className="empty">工作区根目录没有匹配规则的文件。</li>
          )}
        </ul>
      )}
    </section>
  );
}