import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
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
    }
  }, [applyConfig]);

  useEffect(() => {
    loadConfig();
  }, [loadConfig]);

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
    }
  }

  async function clearKey() {
    try {
      await invoke("clear_llm_key");
      setKeyStored(false);
      setApiKey("");
      onNotify("LLM API key cleared");
    } catch (e) {
      console.error(e);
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
                    : "sk-…"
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
            <button onClick={() => saveConfig("llm")}>保存 LLM 配置</button>
            <p className="meta">
              {keyStored
                ? "API Key 已存入系统钥匙串（keychain），不会写入配置文件。"
                : "Key 会随配置文件保存（当前环境无法使用钥匙串）。"}
            </p>
          </div>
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
      </div>
    </section>
  );
}
