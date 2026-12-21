import { useEffect, useState } from "react";
import { api } from "../../api";
import type { AiClassifyConfigView } from "../../types";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

/** AI 自动分类设置卡片（#21）：接口配置与本机密钥，不回显密钥。 */
export function AiClassifySettingsPanel() {
  const [status, setStatus] = useState<AiClassifyConfigView | null>(null);
  const [endpoint, setEndpoint] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [busy, setBusy] = useState<"load" | "save" | "clearKey" | "clear" | null>("load");
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  function applyStatus(next: AiClassifyConfigView) {
    setStatus(next);
    setEndpoint(next.endpoint ?? "");
    setModel(next.model ?? "");
  }

  async function reload() {
    const next = await api.getAiClassifyConfig();
    applyStatus(next);
  }

  useEffect(() => {
    let cancelled = false;
    api.getAiClassifyConfig()
      .then((next) => {
        if (!cancelled) {
          applyStatus(next);
          setError(null);
        }
      })
      .catch((cause) => {
        if (!cancelled) setError(errorText(cause));
      })
      .finally(() => {
        if (!cancelled) setBusy(null);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function run(kind: "save" | "clearKey" | "clear", action: () => Promise<void>) {
    setBusy(kind);
    setError(null);
    setMessage(null);
    try {
      await action();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  async function handleSave() {
    await run("save", async () => {
      const next = await api.saveAiClassifyConfig({
        endpoint: endpoint.trim() || null,
        model: model.trim() || null,
        apiKey: apiKey || null,
      });
      applyStatus(next);
      setApiKey("");
      setMessage("配置已保存");
    });
  }

  async function handleClearKey() {
    await run("clearKey", async () => {
      const next = await api.saveAiClassifyConfig({ clearApiKey: true });
      applyStatus(next);
      setApiKey("");
      setMessage("密钥已清除");
    });
  }

  async function handleClearConfig() {
    await run("clear", async () => {
      const next = await api.saveAiClassifyConfig({ clear: true });
      applyStatus(next);
      setApiKey("");
      setMessage("配置已清空");
    });
  }

  return (
    <div className="card settings-card ai-classify-settings">
      <div className="card-body settings-stack-lg">
        <div>
          <div className="card-title">AI 自动分类</div>
          <div className="card-desc">
            只发送名称和简介，把握不足时才发送脱敏正文；从不发送附件和脚本。密钥只存在本机机密存储，不同步。
          </div>
        </div>
        <div className="settings-grid-two">
          <div className="input-group">
            <label className="input-label" htmlFor="ai-classify-endpoint">接口地址</label>
            <input
              id="ai-classify-endpoint"
              className="input"
              onChange={(event) => setEndpoint(event.target.value)}
              placeholder="https://api.example.com/v1"
              type="text"
              value={endpoint}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="ai-classify-model">模型</label>
            <input
              id="ai-classify-model"
              className="input"
              onChange={(event) => setModel(event.target.value)}
              placeholder="model-name"
              type="text"
              value={model}
            />
          </div>
        </div>
        <div className="input-group">
          <label className="input-label" htmlFor="ai-classify-key">API 密钥</label>
          <input
            id="ai-classify-key"
            className="input"
            onChange={(event) => setApiKey(event.target.value)}
            placeholder="留空表示不修改"
            type="password"
            value={apiKey}
          />
          <div className="settings-help">{status?.hasApiKey ? "密钥已保存" : "密钥未保存"}；保存后不会回显。</div>
        </div>
        <div className="settings-action-row">
          <button className="btn btn-primary" disabled={busy !== null} onClick={handleSave} type="button">
            {busy === "save" ? "保存中…" : "保存配置"}
          </button>
          <button className="btn btn-secondary" disabled={busy !== null} onClick={handleClearKey} type="button">
            {busy === "clearKey" ? "清除中…" : "清除密钥"}
          </button>
          <button className="btn btn-secondary" disabled={busy !== null} onClick={handleClearConfig} type="button">
            {busy === "clear" ? "清空中…" : "清空配置"}
          </button>
        </div>
        <div className="settings-help">
          当前状态：{status?.configured ? "已配置" : "未配置"}；待审 {status?.reviewCount ?? 0} 项。
        </div>
        {message && <div className="ai-classify-message">{message}</div>}
        {error && <div className="ai-classify-error">{error}</div>}
      </div>
    </div>
  );
}
