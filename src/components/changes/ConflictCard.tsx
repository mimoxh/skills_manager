import { useState } from "react";
import { api } from "../../api";
import { conflictTitle, conflictWhy, deviceLabel, sideValue, sideWhen } from "../../lib/conflicts";
import { errorText } from "../../lib/text";
import { useShell } from "../../shell";
import type { LibrarySyncConflict } from "../../types";
import { Button, Choice, Field } from "../ui/kit";

interface Option {
  id: string;
  title: string;
  detail: string;
  resolution: string;
  device?: string;
  decide?: "history" | "variant" | "separate";
  danger?: boolean;
}

/** 选项只来自后端允许的处理方式；同名内容是三选一，并可另取名称。 */
function optionsOf(conflict: LibrarySyncConflict): Option[] {
  const options: Option[] = [];
  const { resolutions, local, remote } = conflict;
  const join = (...parts: string[]) => parts.filter(Boolean).join(" · ");
  if (resolutions.includes("local")) {
    options.push({ id: "local", resolution: "local", title: "用本机的", detail: local ? join(sideValue(conflict, local), sideWhen(local)) : "本机当前内容" });
  }
  if (resolutions.includes("remote")) {
    for (const side of remote) {
      options.push({
        id: `remote:${side.device}`, resolution: "remote", device: side.device,
        title: `用${deviceLabel(side.device)}的`, detail: join(sideValue(conflict, side), sideWhen(side)),
      });
    }
  }
  if (resolutions.includes("keep")) options.push({ id: "keep", resolution: "keep", title: "保留", detail: "留在资源库里，其他设备会恢复它" });
  if (resolutions.includes("delete")) options.push({ id: "delete", resolution: "delete", title: "删除", detail: "移入回收站，30 天内可恢复", danger: true });
  if (conflict.kind === "sameName") {
    options.push(
      { id: "history", resolution: "decide", decide: "history", title: "并为历史版本", detail: "放进已有变体，推荐版本不变" },
      { id: "variant", resolution: "decide", decide: "variant", title: "作为新变体", detail: "同一个 Skill 下多一个变体" },
      { id: "separate", resolution: "decide", decide: "separate", title: "作为独立 Skill", detail: "换一个新名字单独入库" },
    );
  }
  return options;
}

export function ConflictCard({ conflict }: { conflict: LibrarySyncConflict }) {
  const { toast, refreshAll } = useShell();
  const [choice, setChoice] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const options = optionsOf(conflict);
  const chosen = options.find((option) => option.id === choice);

  async function settle() {
    if (!chosen) return;
    setBusy(true);
    setError(null);
    try {
      const decide = chosen.decide && (name.trim() ? `${chosen.decide}:${name.trim()}` : chosen.decide);
      await api.resolveLibrarySyncConflict(conflict.id, chosen.resolution, chosen.device, decide);
      toast(chosen.decide ? "已记下处理方式，下次同步生效" : "已处理，下次同步会带到其他设备");
      await refreshAll();
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <article className="sm-req" data-conflict={conflict.id}>
      <div><h3 className="sm-brk">{conflictTitle(conflict)}</h3><p className="sm-t2">{conflictWhy(conflict)}</p></div>
      <div aria-label={conflictTitle(conflict)} className="sm-opts" role="radiogroup">
        {options.map((option) => (
          <Choice checked={choice === option.id} detail={option.detail} disabled={busy} key={option.id} onSelect={() => setChoice(option.id)} red={option.danger} title={option.title} />
        ))}
      </div>
      {chosen?.decide && chosen.decide !== "history" && (
        <Field
          error={error}
          label={chosen.decide === "variant" ? "变体名称（可以不填）" : "新名字（可以不填）"}
          note="不填时自动取一个不重名的名称。"
          onChange={(event) => setName(event.target.value)}
          value={name}
        />
      )}
      {error && !(chosen?.decide && chosen.decide !== "history") && <p className="sm-t-red sm-brk" role="alert">{error}</p>}
      <div className="sm-row">
        <Button disabled={!chosen || busy} kind={chosen?.danger ? "red" : "main"} onClick={() => void settle()}>
          {busy ? "处理中…" : chosen?.danger ? "移入回收站" : "用这个"}
        </Button>
        <span className="sm-grow" />
        <details className="sm-inline-raw"><summary>查看原始内容</summary><pre className="sm-line sm-raw">{JSON.stringify({ local: conflict.local, remote: conflict.remote }, null, 2)}</pre></details>
      </div>
    </article>
  );
}
