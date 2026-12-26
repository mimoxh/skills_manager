import { useMemo, useState } from "react";
import { Bookmark, CircleSlash2, Inbox, LoaderCircle, Pin, Plus, Trash2, TriangleAlert, Undo2 } from "lucide-react";
import { api } from "../../api";
import { installsStatus, placeText, placesOf, type Place } from "../../lib/places";
import { ACTIONS, readable, shortRevision } from "../../lib/text";
import { methodText } from "../../lib/utils";
import { wantSkill, wantVersion } from "../../lib/changes";
import { useShell } from "../../shell";
import type { InstallRecordView, LibrarySkillEntry } from "../../types";
import { useWithdraw } from "../changes/ChangeRow";
import { RunDialog } from "../changes/RunDialog";
import { Button, Icon, Note, Select, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { Menu, type MenuItem } from "../ui/Menu";
import { toolIcon } from "../ui/toolIcon";
import { brokenTargets, integrityFlag } from "./model";

/** 简介，以及它在每个工具里的安装状态。开关只进变更中心，执行前要再确认。 */
export function OverviewTab({ skill }: { skill: LibrarySkillEntry }) {
  const { wb, state } = useShell();
  const broken = useMemo(() => brokenTargets(state.presets, state.agents), [state.presets, state.agents]);
  const places = placesOf(skill.name, wb, broken);
  const status = installsStatus(wb);
  return (
    <>
      <p className="sm-t2 sm-intro sm-brk">{skill.description ?? "SKILL.md 里没有写简介。"}</p>
      <ul className="sm-targets">
        {places.map((place) => <ToolRow key={place.harness.agentId} place={place} skill={skill} />)}
      </ul>
      {status.state === "failed" && (
        <div className="sm-gap-top">
          <Note icon={TriangleAlert} tone="red">{readable(status.reason ?? "安装记录读取失败")}。没读到之前，不能判断装在了哪里。</Note>
        </div>
      )}
      {status.state !== "failed" && !places.length && <p className="sm-t3 sm-gap-top">{status.state === "loading" ? "正在读取本机工具…" : "本机没有可安装的工具。到 Harness 页添加。"}</p>}
    </>
  );
}

function ToolRow({ skill, place }: { skill: LibrarySkillEntry; place: Place }) {
  const { wb, toast, attempt, refreshAll, openDrawer, openTask } = useShell();
  const withdraw = useWithdraw();
  const [picking, setPicking] = useState(false);
  const [running, setRunning] = useState<"update" | "register" | null>(null);
  const { harness, record, copy, change, register, broken } = place;
  const { target, targetName } = harness;
  const flag = integrityFlag(skill);
  const pinned = record?.mode === "pinned";
  const link = wb.data.links.find((entry) => entry.target === target);
  const kept = link?.keptInstalls.includes(skill.name) ?? false;
  const waiting = wb.planning && (skill.name in wb.intents.skills || `${skill.name}@${target}` in wb.intents.versions);

  /** 记下目标意图；预览在变更中心里核对，确认后才写入。 */
  function queue(text: string, update: Parameters<typeof wb.want>[0]) {
    wb.want(update);
    toast(`${text}，确认后才会写入`, { action: { label: "去确认", run: () => openDrawer("change") } });
  }

  const status = broken
    ? { tone: "sm-t-red", text: "读取失败" }
    : record
      ? {
        tone: change?.action === "update" ? "sm-t-amber" : "",
        text: [
          placeText(place), `v${record.version}`, record.variant !== "general" && record.variant, pinned && "已固定",
          change?.action === "update" && "可更新", kept && "已保留", change?.source === "link" && change.action === "remove" && "不在关联分类里",
        ].filter(Boolean).join(" · "),
      }
      : { tone: copy?.state === "unreadable" ? "sm-t-red" : "", text: placeText(place) };
  // 内容没接管过的才需要去接管；链接和异名的接管了也不能登记。
  const adoptable = copy && !copy.takenOver && (copy.state === "registrable" || copy.state === "modified");

  const items: (MenuItem | false)[] = record && !broken ? [
    pinned
      ? { icon: Pin, label: "取消固定", onSelect: () => queue(`${targetName} 将取消固定`, (intents) => wantVersion(intents, { operation: "unpin", skill: skill.name, target })) }
      : { icon: Pin, label: `固定在 v${record.version}`, onSelect: () => queue(`${targetName} 将固定在 v${record.version}`, (intents) => wantVersion(intents, { operation: "pin", skill: skill.name, target })) },
    { icon: Undo2, label: "换成其他版本…", onSelect: () => setPicking(true) },
    {
      icon: Bookmark,
      label: kept ? "取消保留" : "保留，不再提示移除",
      onSelect: () => void attempt(async () => {
        await (kept ? api.unkeepLibraryInstall(skill.name, target) : api.keepLibraryInstall(skill.name, target));
        await refreshAll();
      }, kept ? `${targetName} 不再特别保留 ${skill.name}` : `${targetName} 会保留 ${skill.name}，不再提示移除`),
    },
    {
      icon: Trash2,
      label: place.from === "shared" ? "从共享目录移除…" : `从 ${targetName} 移除…`,
      danger: true,
      onSelect: () => queue(`已加入变更中心：从${place.from === "shared" ? "共享目录" : ` ${targetName} `}移除 ${skill.name}`, (intents) => wantSkill(intents, skill.name, target, "remove")),
    },
  ] : [];

  return (
    <li data-tool={target}>
      <Icon icon={toolIcon(target)} size={17} />
      <span className="sm-grow">
        <span className="sm-cut sm-block" title={record?.path ?? copy?.path ?? harness.skillsPath}>{targetName}</span>
        {copy && !broken && <span className="sm-t3 sm-block sm-brk">{readable(copy.reason)}</span>}
        {!copy && change && !change.selectable && change.reason && <span className="sm-t3 sm-t-amber sm-block sm-brk">{readable(change.reason)}</span>}
        {record?.hints?.map((hint) => <span className="sm-t3 sm-block sm-brk" key={hint.message}>{hint.message}</span>)}
      </span>
      <span className={`sm-t3 ${status.tone}`} title={broken ?? (record ? `${methodText(record.method)}安装 · ${shortRevision(record.revision)}` : undefined)}>{status.text}</span>
      {waiting ? (
        <Icon className="sm-spin" icon={LoaderCircle} />
      ) : change?.intent ? (
        <>
          <Tag icon={Inbox} tone={change.action === "remove" ? "red" : "main"}>待确认{ACTIONS[change.action] ?? change.action}</Tag>
          <Button onClick={() => openDrawer("change")} small>去确认</Button>
          <Button kind="bare" onClick={() => withdraw(change)} small>撤回</Button>
        </>
      ) : broken ? null : !harness.supported ? (
        <Tag icon={CircleSlash2}>暂不支持</Tag>
      ) : record ? (
        change?.action === "update" && change.selectable && <Button kind="tint" onClick={() => setRunning("update")} small>更新</Button>
      ) : copy ? (
        register?.selectable
          ? <Button disabled={wb.planning} kind="tint" onClick={() => setRunning("register")} small>登记</Button>
          : adoptable && <Button onClick={() => openTask("adopt")} small>去接管</Button>
      ) : (
        <Button
          disabled={flag?.blocking}
          icon={Plus}
          onClick={() => queue(`${targetName} 将安装 ${skill.name}`, (intents) => wantSkill(intents, skill.name, target, "install"))}
          small
          title={flag?.blocking ? `${flag.label}，不能分发` : undefined}
        >
          安装
        </Button>
      )}
      {items.length > 0 && <Menu items={items} label={`${targetName} 的操作`} />}
      {picking && record && (
        <PickVersion
          onClose={() => setPicking(false)}
          onPick={(operation, option) => {
            setPicking(false);
            queue(
              `${targetName} 将${operation === "pin" ? "固定到" : "回退到"} ${option.label}`,
              (intents) => wantVersion(intents, { operation, skill: skill.name, target, version: option.version, revision: option.revision }),
            );
          }}
          record={record}
          skill={skill}
        />
      )}
      {running === "update" && change && <RunDialog changes={[change]} onClose={() => setRunning(null)} title={`更新 ${targetName} 里的 ${skill.name}`} />}
      {running === "register" && register && <RunDialog changes={[register]} onClose={() => setRunning(null)} title={`登记 ${targetName} 里的 ${skill.name}`} />}
    </li>
  );
}

interface VersionOption {
  key: string;
  label: string;
  version?: string;
  revision?: string;
}

/** 同一版本号下有多份内容时，按修订选。 */
function versionOptions(skill: LibrarySkillEntry, record: InstallRecordView): VersionOption[] {
  const variant = skill.variants.find((entry) => entry.name === record.variant);
  return (variant?.versions ?? []).flatMap((version): VersionOption[] =>
    version.revisions.length > 1
      ? version.revisions.map((revision) => ({ key: revision.revision, label: `v${version.version}（${shortRevision(revision.revision)}）`, revision: revision.revision }))
      : [{ key: version.version, label: `v${version.version}`, version: version.version }]);
}

function PickVersion({ skill, record, onPick, onClose }: {
  skill: LibrarySkillEntry;
  record: InstallRecordView;
  onPick: (operation: "pin" | "rollback", option: VersionOption) => void;
  onClose: () => void;
}) {
  const options = versionOptions(skill, record);
  const [key, setKey] = useState(options.find((option) => option.version !== record.version)?.key ?? options[0]?.key ?? "");
  const chosen = options.find((option) => option.key === key);
  return (
    <Dialog
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button disabled={!chosen} onClick={() => chosen && onPick("pin", chosen)}>固定到此版本</Button>
          <Button disabled={!chosen} kind="main" onClick={() => chosen && onPick("rollback", chosen)}>回退到此版本</Button>
        </>
      }
      icon={Undo2}
      onClose={onClose}
      sub={`现在是 v${record.version}${record.mode === "pinned" ? "，已固定" : "，跟随推荐版本"}`}
      title={`${record.targetName} 里的 ${skill.name} 换成哪个版本`}
    >
      <Select label="版本" onChange={setKey} options={options.map((option) => ({ value: option.key, label: option.label }))} value={key} />
      <p className="sm-t3">选好后加入变更中心，确认前不会写入。固定后不再提示更新。</p>
    </Dialog>
  );
}
