import { useEffect, useState } from "react";
import { api } from "../../api";
import { errorText } from "../../lib/text";
import { useShell } from "../../shell";
import type { AiClassifyConfigView } from "../../types";
import { Button, Field, Note } from "../ui/kit";
import { DangerDialog } from "../ui/Layer";

/** 接口地址、模型和密钥。密钥只写进本机钥匙串，之后不再显示。 */
export function AiCard() {
  const { toast, openTask } = useShell();
  const [saved, setSaved] = useState<AiClassifyConfigView | null>(null);
  const [form, setForm] = useState({ endpoint: "", model: "", apiKey: "" });
  const [busy, setBusy] = useState(true);
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function accept(next: AiClassifyConfigView) {
    setSaved(next);
    setForm({ endpoint: next.endpoint ?? "", model: next.model ?? "", apiKey: "" });
  }

  useEffect(() => {
    api.getAiClassifyConfig().then(accept).catch((cause) => setError(errorText(cause))).finally(() => setBusy(false));
  }, []);

  async function save(options: Parameters<typeof api.saveAiClassifyConfig>[0], done: string) {
    setBusy(true);
    setError(null);
    try {
      accept(await api.saveAiClassifyConfig(options));
      toast(done);
      setClearing(false);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  const dirty = form.apiKey !== "" || form.endpoint !== (saved?.endpoint ?? "") || form.model !== (saved?.model ?? "");
  const set = (key: keyof typeof form) => (event: React.ChangeEvent<HTMLInputElement>) => setForm((now) => ({ ...now, [key]: event.target.value }));
  return (
    <>
      <p className="sm-t2">导入后按内容建议分类；把握不足的会先等你审核。只发送名称和简介，把握不足时才发送脱敏后的正文，从不发送附件和脚本。</p>
      <form
        className="sm-opts"
        onSubmit={(event) => {
          event.preventDefault();
          void save({ endpoint: form.endpoint.trim() || null, model: form.model.trim() || null, apiKey: form.apiKey || null }, "AI 分类设置已保存");
        }}
      >
        <div className="sm-form">
          <Field disabled={busy} label="接口地址" onChange={set("endpoint")} placeholder="https://api.example.com/v1" value={form.endpoint} />
          <Field disabled={busy} label="模型" onChange={set("model")} placeholder="model-name" value={form.model} />
          <Field
            disabled={busy}
            label="API 密钥"
            note={saved?.hasApiKey ? "已存在本机钥匙串，不会显示" : "只存在本机钥匙串，不同步"}
            onChange={set("apiKey")}
            placeholder={saved?.hasApiKey ? "已保存，留空保持不变" : "还没有保存"}
            type="password"
            value={form.apiKey}
          />
        </div>
        {error && !clearing && <Note tone="red">{error}</Note>}
        <div className="sm-wrap">
          <Button disabled={busy || !dirty} kind="main" type="submit">保存</Button>
          {saved?.hasApiKey && <Button disabled={busy} onClick={() => void save({ clearApiKey: true }, "密钥已从本机钥匙串清除")}>清除密钥</Button>}
          {(saved?.endpoint || saved?.model || saved?.hasApiKey) && <Button disabled={busy} kind="bare" onClick={() => setClearing(true)}>清空设置…</Button>}
          <span className="sm-grow" />
          {saved && saved.reviewCount > 0
            ? <Button kind="bare" onClick={() => openTask("review")}>{`${saved.reviewCount} 条待审`}</Button>
            : <span className="sm-t3">{saved?.configured ? "已启用" : "未启用"}</span>}
        </div>
      </form>
      {clearing && (
        <DangerDialog busy={busy} confirmLabel="清空" onClose={() => setClearing(false)} onConfirm={() => void save({ clear: true }, "AI 分类设置已清空")} title="清空 AI 分类设置？">
          {error && <Note tone="red">{error}</Note>}
          <p>接口地址、模型和密钥都会删除，之后导入的 Skill 不再自动分类。已有的分类不变。</p>
        </DangerDialog>
      )}
    </>
  );
}
