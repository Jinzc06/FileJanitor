import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { AiProviderConfig } from "../types";

interface SettingsPanelProps {
  aiEnabled: boolean;
  autoSnapshot: boolean;
  dataDir: string;
  onAiEnabledChange: (v: boolean) => void;
  onAutoSnapshotChange: (v: boolean) => void;
  onNotify: (msg: string) => void;
}

export default function SettingsPanel({
  aiEnabled,
  autoSnapshot,
  dataDir,
  onAiEnabledChange,
  onAutoSnapshotChange,
  onNotify,
}: SettingsPanelProps) {
  const [providerCfg, setProviderCfg] = useState<AiProviderConfig>({
    type: "heuristic",
  });
  const [providerName, setProviderName] = useState("");
  const [endpoint, setEndpoint] = useState(
    "https://api.openai.com/v1/chat/completions",
  );
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("gpt-4.1-nano");
  const [keyStored, setKeyStored] = useState(false);
  const [preset, setPreset] = useState("custom");
  const [testResult, setTestResult] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [excludes, setExcludes] = useState<string[]>([]);
  const [pattern, setPattern] = useState("");

  const PRESETS: Record<string, { endpoint: string; model: string }> = {
    custom: { endpoint: "", model: "" },
    openai: {
      endpoint: "https://api.openai.com/v1/chat/completions",
      model: "gpt-4.1-nano",
    },
    deepseek: {
      endpoint: "https://api.deepseek.com/v1/chat/completions",
      model: "deepseek-chat",
    },
    qwen: {
      endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
      model: "qwen-plus",
    },
    ollama: {
      endpoint: "http://localhost:11434/v1/chat/completions",
      model: "qwen2.5:7b",
    },
  };

  function applyPreset(p: string) {
    setPreset(p);
    const v = PRESETS[p];
    if (p !== "custom") {
      setEndpoint(v.endpoint);
      setModel(v.model);
    }
  }

  async function testConnection() {
    setTesting(true);
    setTestResult(null);
    try {
      // Test the CURRENT form values (no need to save first). An empty key
      // with keyStored falls back to the keychain inside the backend, so
      // "keep saved key" works while a freshly typed key is validated as-is.
      const cfg: AiProviderConfig = { type: "llm", endpoint, api_key: apiKey, model };
      const msg = await invoke<string>("ai_test_connection", { config: cfg });
      setTestResult(msg);
    } catch (e) {
      const raw = String(e);
      let hint = "";
      if (raw.includes("401")) {
        hint =
          "\n提示：401 = Key 未被服务端接受。检查 Key 是否完整（sk- 开头、无多余空格）、是否属于所选平台的账号；Ollama 本地服务无需 Key。";
      } else if (raw.includes("error sending request") || raw.includes("timed out")) {
        hint = "\n提示：无法连接端点。检查端点 URL 与网络（公司代理/防火墙也会拦截）。";
      }
      setTestResult(`连接失败：${raw}${hint}`);
    } finally {
      setTesting(false);
    }
  }

  const applyConfig = useCallback((cfg: AiProviderConfig) => {
    setProviderCfg(cfg);
    setKeyStored(cfg.type === "llm" && !!cfg.key_stored);
    if (cfg.type === "llm") {
      setEndpoint(cfg.endpoint);
      setApiKey(cfg.api_key);
      setModel(cfg.model);
    }
  }, []);

  const loadConfig = useCallback(async () => {
    try {
      const cfg = await invoke<AiProviderConfig>("get_ai_config");
      applyConfig(cfg);
      const name = await invoke<string>("ai_provider_name");
      setProviderName(name);
    } catch (e) {
      console.error(e);
      onNotify(`加载 AI 配置失败：${String(e)}`);
    }
  }, [applyConfig, onNotify]);

  useEffect(() => {
    loadConfig();
  }, [loadConfig]);

  const loadExcludes = useCallback(async () => {
    try {
      setExcludes(await invoke<string[]>("get_privacy_excludes"));
    } catch (e) {
      console.error(e);
      onNotify(`加载隐私排除列表失败：${String(e)}`);
    }
  }, [onNotify]);

  useEffect(() => {
    loadExcludes();
  }, [loadExcludes]);

  async function addExcludeEntries(entries: string[]) {
    try {
      setExcludes(await invoke<string[]>("add_privacy_exclude", { entries }));
      onNotify("已加入隐私排除");
    } catch (e) {
      onNotify(String(e));
    }
  }

  async function removeExclude(entry: string) {
    try {
      setExcludes(
        await invoke<string[]>("set_privacy_excludes", {
          excludes: excludes.filter((x) => x !== entry),
        }),
      );
    } catch (e) {
      onNotify(String(e));
    }
  }

  async function saveConfig(type: AiProviderConfig["type"]) {
    let cfg: AiProviderConfig;
    if (type === "llm") {
      cfg = { type: "llm", endpoint, api_key: apiKey, model };
    } else if (type === "heuristic") {
      cfg = { type: "heuristic" };
    } else {
      cfg = { type: "off" };
    }
    try {
      const saved = await invoke<AiProviderConfig>("set_ai_config", {
        config: cfg,
      });
      applyConfig(saved);
      const name = await invoke<string>("ai_provider_name");
      setProviderName(name);
    } catch (e) {
      console.error(e);
      onNotify(`保存 AI 配置失败：${String(e)}`);
    }
  }

  async function clearKey() {
    try {
      await invoke("clear_llm_key");
      setKeyStored(false);
      setApiKey("");
      onNotify("已清除 LLM API Key");
    } catch (e) {
      console.error(e);
      onNotify(`清除 API Key 失败：${String(e)}`);
    }
  }

  return (
    <section className="panel">
      <h2>设置</h2>

      <div className="setting-group">
        <h3>AI 配置</h3>
        <label className="setting-row">
          <span>启用 AI</span>
          <input
            type="checkbox"
            checked={aiEnabled}
            onChange={(e) => onAiEnabledChange(e.target.checked)}
          />
        </label>
        <p className="meta">当前提供者：{providerName || "…"}</p>

        <div className="setting-row">
          <span>提供者</span>
          <select
            value={providerCfg.type}
            onChange={(e) => saveConfig(e.target.value as AiProviderConfig["type"])}
          >
            <option value="heuristic">启发式（本地）</option>
            <option value="llm">LLM（远程 API）</option>
            <option value="off">关闭（不给出任何建议）</option>
          </select>
        </div>

        {providerCfg.type === "llm" && (
          <div className="llm-config">
            <label className="block">
              服务预设
              <select value={preset} onChange={(e) => applyPreset(e.target.value)}>
                <option value="custom">自定义（OpenAI 兼容）</option>
                <option value="openai">OpenAI</option>
                <option value="deepseek">DeepSeek</option>
                <option value="qwen">通义千问（阿里云）</option>
                <option value="ollama">Ollama（本地）</option>
              </select>
            </label>
            <label className="block">
              API 端点
              <input
                value={endpoint}
                onChange={(e) => setEndpoint(e.target.value)}
                placeholder="https://api.openai.com/v1/chat/completions"
              />
            </label>
            <label className="block">
              API Key
              <input
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder={
                  keyStored
                    ? "已保存到系统钥匙串，留空保持不变"
                    : "sk-…（Ollama 本地可留空）"
                }
              />
            </label>
            {keyStored && (
              <button className="small" onClick={clearKey}>
                清除已保存的 Key
              </button>
            )}
            <label className="block">
              Model
              <input
                value={model}
                onChange={(e) => setModel(e.target.value)}
                placeholder="gpt-4.1-nano"
              />
            </label>
            <div className="row inline">
              <button onClick={() => saveConfig("llm")}>保存 LLM 配置</button>
              <button className="small" onClick={testConnection} disabled={testing}>
                {testing ? "测试中…" : "测试连接"}
              </button>
            </div>
            {testResult && (
              <p className={testResult.startsWith("连接失败") ? "error-text" : "ok-text"}>
                {testResult}
              </p>
            )}
            <p className="meta">
              {keyStored
                ? "API Key 已存入系统钥匙串（keychain），不会写入配置文件。"
                : "Key 会随配置文件保存（当前环境无法使用钥匙串）。"}
              AI 分类结果会缓存在数据目录，重复整理不会重复计费。
            </p>
          </div>
        )}
      </div>

      <div className="setting-group">
        <h3>隐私保护</h3>
        <p className="meta">
          排除项对所有功能不可见：文件列表、整理、查重、统计、内容搜索、快照都会跳过它们；
          文件名也不会发送给 AI。整理前可先在文件页勾选文件点「🔒 设为隐私」，或在此添加。
          两种写法：以 / 开头 = 文件夹或文件的绝对路径（文件夹排除整棵子树）；
          否则 = 文件名模式（* 任意字符、? 单个字符，如 <code>*.pem</code>、<code>*密码*</code>，大小写不敏感）。
        </p>
        <div className="row inline">
          <button
            className="small"
            onClick={async () => {
              const picked = await open({
                directory: true,
                multiple: false,
                title: "选择要排除的文件夹（整棵子树不可见）",
              });
              if (!picked || Array.isArray(picked)) return;
              await addExcludeEntries([picked]);
            }}
          >
            添加文件夹…
          </button>
          <button
            className="small"
            onClick={async () => {
              const picked = await open({
                multiple: false,
                title: "选择要排除的文件",
              });
              if (!picked || Array.isArray(picked)) return;
              await addExcludeEntries([picked]);
            }}
          >
            添加文件…
          </button>
          <input
            value={pattern}
            placeholder="文件名模式，如 *.key 或 *隐私*"
            onChange={(e) => setPattern(e.target.value)}
            style={{ flex: 1 }}
          />
          <button
            className="small"
            onClick={() => {
              const p = pattern.trim();
              if (!p) return;
              addExcludeEntries([p]);
              setPattern("");
            }}
          >
            添加模式
          </button>
        </div>
        {excludes.length === 0 ? (
          <p className="empty">暂无排除项。</p>
        ) : (
          <ul className="list">
            {excludes.map((e) => (
              <li key={e} className="item">
                <div className="row inline">
                  <code>{e}</code>
                  <button className="danger small" onClick={() => removeExclude(e)}>
                    移除
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      <div className="setting-group">
        <h3>整理</h3>
        <label className="setting-row">
          <span>整理前自动创建快照</span>
          <input
            type="checkbox"
            checked={autoSnapshot}
            onChange={(e) => onAutoSnapshotChange(e.target.checked)}
          />
        </label>
      </div>

      <div className="setting-group">
        <h3>数据</h3>
        <p className="meta">数据目录：{dataDir || "…"}</p>
        <div className="row inline">
          <button
            className="small"
            onClick={async () => {
              try {
                await revealItemInDir(dataDir);
              } catch (e) {
                onNotify(String(e));
              }
            }}
            disabled={!dataDir}
          >
            打开数据目录
          </button>
          <button
            className="small"
            onClick={async () => {
              const target = await save({
                title: "导出配置",
                defaultPath: "filejanitor-config.json",
                filters: [{ name: "JSON", extensions: ["json"] }],
              });
              if (!target) return;
              try {
                const p = await invoke<string>("export_config_to", { path: target });
                onNotify(`配置已导出：${p}`);
              } catch (e) {
                onNotify(String(e));
              }
            }}
          >
            导出配置
          </button>
          <button
            className="small"
            onClick={async () => {
              const picked = await open({
                title: "导入配置",
                multiple: false,
                filters: [{ name: "JSON", extensions: ["json"] }],
              });
              if (!picked || Array.isArray(picked)) return;
              try {
                const msg = await invoke<string>("import_config_from", { path: picked });
                onNotify(msg);
                // 重新加载整个界面以反映新配置
                window.location.reload();
              } catch (e) {
                onNotify(String(e));
              }
            }}
          >
            导入配置
          </button>
        </div>
        <p className="meta">导入会先备份当前配置（config.json.bak-时间戳），随后自动刷新界面。</p>
      </div>
    </section>
  );
}
