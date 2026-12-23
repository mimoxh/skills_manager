import { useState } from "react";
import { api } from "../../api";
import { errorText, type McpSlot } from "../../lib/text";
import { pickPath } from "../../lib/utils";
import { useShell } from "../../shell";
import type { LibraryMcpServer } from "../../types";
import { Button, Field } from "../ui/kit";
import { Slot } from "./McpCard";

/**
 * 填写本机的密钥和路径。密钥只写进系统钥匙串，之后不再显示；
 * `optional` 用于重填：留空的项保持原样。
 */
export function FillForm({ server, slots, optional, onDone }: { server: LibraryMcpServer; slots: McpSlot[]; optional?: boolean; onDone: () => void }) {
  const { refreshAll } = useShell();
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(slots.filter((slot) => !slot.secret && slot.value && !slot.value.includes("<hidden:")).map((slot) => [slot.field, slot.value!])));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const changed = slots.filter((slot) => values[slot.field]?.trim() && (slot.secret || values[slot.field] !== slot.value));
  const ready = optional ? changed.length > 0 : slots.every((slot) => values[slot.field]?.trim());

  async function save() {
    setBusy(true);
    setError(null);
    const pick = (secret: boolean) => Object.fromEntries(changed.filter((slot) => slot.secret === secret).map((slot) => [slot.field, values[slot.field].trim()]));
    try {
      await api.fillLibraryMcpServer(server.name, pick(true), pick(false));
      setValues({});
      await refreshAll();
      onDone();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      className="sm-opts"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready) void save();
      }}
    >
      {slots.map((slot, index) => (
        <Field
          action={
            <>
              {!slot.secret && (
                <Button disabled={busy} onClick={() => void pickPath({}).then((path) => path && setValues((now) => ({ ...now, [slot.field]: path })))}>浏览…</Button>
              )}
              {index === slots.length - 1 && <Button disabled={busy || !ready} kind="main" type="submit">{busy ? "保存中…" : "保存"}</Button>}
            </>
          }
          aria-label={`${slot.secret ? "密钥" : "本机路径"} ${slot.field}`}
          disabled={busy}
          error={index === slots.length - 1 ? error : null}
          key={slot.field}
          label={<Slot slot={slot} />}
          onChange={(event) => setValues((now) => ({ ...now, [slot.field]: event.target.value }))}
          placeholder={slot.secret ? (optional ? "留空保持不变" : "粘贴密钥，只存在本机钥匙串") : "这台电脑上的路径"}
          type={slot.secret ? "password" : "text"}
          value={values[slot.field] ?? ""}
        />
      ))}
    </form>
  );
}
