import { useState } from "react";
import { PencilLine, Plus } from "lucide-react";
import { pickPath } from "../../lib/utils";
import { useShell } from "../../shell";
import type { AgentProfile, HarnessPreset } from "../../types";
import { Button, Field, Select } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { MCP_FORMATS, adapterText, mcpExtension } from "./adapter";

const splitTags = (text: string) => [...new Set(text.split(/[,，、]/).map((tag) => tag.trim()).filter(Boolean))];

/** 添加或编辑工具：名称、目录、MCP 配置位置和本机标签。 */
export function ToolForm({ initial, preset, onClose }: { initial: AgentProfile; preset?: HarnessPreset; onClose: () => void }) {
  const { state, wb } = useShell();
  const [agent, setAgent] = useState(initial);
  const [tags, setTags] = useState(initial.userTags.join("、"));
  const custom = agent.type === "custom";
  const format = adapterText(agent, "mcpFormat");
  const mcpPath = adapterText(agent, "mcpConfigPath");
  // 只有一份配置的内置工具才能改位置；有几份的（Qoder）各是各的，不提供这个字段。
  const only = preset?.mcp.entries.length === 1 ? preset.mcp.entries[0] : undefined;
  const showMcp = Boolean(!custom && only) || (custom && format !== "");
  const adapt = (patch: Record<string, unknown>) => setAgent((now) => ({ ...now, adapterConfig: { ...now.adapterConfig, ...patch } }));
  const incomplete = !agent.name.trim() || !agent.skillsPath.trim() || (custom && format !== "" && !mcpPath.trim());
  const extension = mcpExtension(format, custom ? undefined : (only?.defaultPath ?? undefined));

  async function save() {
    if (!(await state.saveAgent({ ...agent, userTags: splitTags(tags) }))) return;
    await wb.reload();
    onClose();
  }

  return (
    <Dialog
      footer={
        <>
          <Button disabled={state.busy} onClick={onClose}>取消</Button>
          <Button disabled={state.busy || incomplete} kind="main" onClick={() => void save()}>{agent.id ? "保存" : "添加"}</Button>
        </>
      }
      icon={agent.id ? PencilLine : Plus}
      onClose={onClose}
      sub="只改 Skills Manager 里的设置，不会搬动目录里的文件。"
      title={agent.id ? `编辑 ${initial.name}` : custom ? "添加自定义工具" : `添加 ${agent.name}`}
    >
      <Field label="名称" onChange={(event) => setAgent((now) => ({ ...now, name: event.target.value }))} placeholder="例如 内部终端" value={agent.name} />
      <Field
        action={<Button onClick={() => void pickPath({ directory: true }).then((path) => path && setAgent((now) => ({ ...now, skillsPath: path })))}>浏览…</Button>}
        label="技能目录"
        onChange={(event) => setAgent((now) => ({ ...now, skillsPath: event.target.value }))}
        value={agent.skillsPath}
      />
      {custom && (
        <Select label="MCP 配置格式" onChange={(value) => adapt({ mcpFormat: value || undefined, mcpConfigPath: value ? mcpPath : "" })} options={MCP_FORMATS} value={format} />
      )}
      {showMcp && (
        <Field
          action={<Button onClick={() => void pickPath({ filters: [{ name: extension.toUpperCase(), extensions: [extension] }] }).then((path) => path && adapt({ mcpConfigPath: path }))}>浏览…</Button>}
          label={custom ? "MCP 配置文件" : "MCP 配置文件（可以不填）"}
          note={custom ? "格式和文件要一起填" : `不填时用默认位置 ${only?.defaultPath ?? ""}`}
          onChange={(event) => adapt({ mcpConfigPath: event.target.value })}
          value={mcpPath}
        />
      )}
      <Field
        label="标签（可以不填）"
        note="用顿号或逗号分开。只留在这台电脑，不同步，也不影响按分类安装。"
        onChange={(event) => setTags(event.target.value)}
        placeholder="例如 工作、试用"
        value={tags}
      />
    </Dialog>
  );
}
