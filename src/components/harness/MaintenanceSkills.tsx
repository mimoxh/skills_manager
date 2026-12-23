import { useState } from "react";
import { Cable, FileText, PackageOpen, RefreshCw, Split, Tags, Wrench, type LucideIcon } from "lucide-react";
import { wantMaintenance } from "../../lib/changes";
import { useShell } from "../../shell";
import type { MaintenanceSkillHarness, MaintenanceSkillList } from "../../types";
import { Button, Choice, Tile } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { Markdown, splitFrontmatter } from "../ui/Markdown";

type Skill = MaintenanceSkillList["skills"][number];

const ICONS: Record<string, LucideIcon> = {
  "skills-manager-variant": Split,
  "skills-manager-import": PackageOpen,
  "skills-manager-update": RefreshCw,
  "skills-manager-classify": Tags,
  "skills-manager-mcp": Cable,
};

const INSTALLED = new Set(["current", "upgradable", "newer", "modified"]);
const isInstalled = (harness: MaintenanceSkillHarness) => INSTALLED.has(harness.status);

const STATE: Record<string, { tone: string; label: string }> = {
  current: { tone: "", label: "最新" },
  upgradable: { tone: "sm-t-amber", label: "可升级" },
  newer: { tone: "", label: "比自带的新" },
  modified: { tone: "", label: "本机改过" },
};

/** 描述是写给 Agent 看的长句；标题只用第一句。 */
const headline = (skill: Skill) => skill.description.split("。")[0];

function detail(harness: MaintenanceSkillHarness, skill: Skill, want: boolean, reset: boolean): string {
  if (harness.status === "unsupported") return harness.reason ?? "暂不支持";
  if (harness.status === "occupied") return want ? "同名位置有别的内容，会先备份再安装" : harness.reason ?? "同名位置已被别的内容占用";
  if (!isInstalled(harness)) return want ? `会安装 ${skill.version}` : "未安装";
  if (!want) return "会从这个工具移除";
  if (harness.status === "upgradable") return `已装 ${harness.installedVersion}，会升级到 ${skill.version}`;
  if (harness.status === "modified") return reset ? `本机改过，会换成自带的 ${skill.version}` : "本机改过，保持不动";
  return `已装 ${harness.installedVersion ?? skill.version}`;
}

/** 随程序提供的维护 Skill。勾选后进变更中心，确认才安装、升级或移除。 */
export function MaintenanceSkills() {
  const { wb } = useShell();
  const [open, setOpen] = useState<string | null>(null);
  const skills = wb.data.maintenance;
  const shown = skills.find((skill) => skill.name === open);
  if (!skills.length) return null;
  return (
    <>
      <div className="sm-sect"><h2>维护 Skill</h2><span className="sm-t3 sm-cut">随程序提供，让 AI 工具帮你管理资源库；不进资源库，也不同步</span></div>
      <ul className="sm-list">
        {skills.map((skill) => {
          const on = skill.harnesses.filter(isInstalled);
          const upgradable = on.some((harness) => harness.status === "upgradable");
          const modified = on.some((harness) => harness.status === "modified");
          const waiting = wb.changes.some((change) => change.source === "maintenance" && change.name === skill.name && change.intent);
          return (
            <li className="sm-li-tall" data-maintenance={skill.name} key={skill.name}>
              <Tile icon={ICONS[skill.name] ?? Wrench} large />
              <span className="sm-grow">
                <strong className="sm-clamp" title={skill.description}>{headline(skill)}</strong>
                <span className="sm-t3 sm-mono sm-block">{skill.name} {skill.version}</span>
              </span>
              <span className="sm-right">
                {on.slice(0, 3).map((harness) => <span className="sm-t3" key={harness.target}>{harness.targetName} <b className={STATE[harness.status].tone}>{STATE[harness.status].label}</b></span>)}
                {on.length > 3 && <span className="sm-t3">等 {on.length} 个工具</span>}
                {!on.length && <span className="sm-t3">还没有安装</span>}
              </span>
              <Button kind={upgradable || modified ? "tint" : "line"} onClick={() => setOpen(skill.name)} small>
                {waiting ? "待确认…" : upgradable ? "升级…" : modified ? "换回自带内容…" : on.length ? "管理…" : "安装到…"}
              </Button>
            </li>
          );
        })}
      </ul>
      {shown && <MaintenanceDialog onClose={() => setOpen(null)} skill={shown} />}
    </>
  );
}

function MaintenanceDialog({ skill, onClose }: { skill: Skill; onClose: () => void }) {
  const { wb, openDrawer } = useShell();
  const pair = (harness: MaintenanceSkillHarness) => `${skill.name}=${harness.target}`;
  const [want, setWant] = useState<Record<string, boolean>>(() => Object.fromEntries(skill.harnesses.map((harness) => [harness.target, wb.intents.maintenance[pair(harness)] ?? isInstalled(harness)])));
  const [reset, setReset] = useState<Record<string, boolean>>(() => Object.fromEntries(skill.harnesses.map((harness) => [harness.target, harness.status === "modified" && wb.intents.maintenance[pair(harness)] === true])));
  const [body, setBody] = useState(false);
  const forced = (harness: MaintenanceSkillHarness) => harness.status === "upgradable" || (harness.status === "modified" && reset[harness.target]);
  const changed = skill.harnesses.filter((harness) => harness.status !== "unsupported" && (want[harness.target] !== isInstalled(harness) || (want[harness.target] && forced(harness))));
  const removing = changed.filter((harness) => !want[harness.target]).length;

  function submit() {
    wb.want((intents) => skill.harnesses.filter((harness) => harness.status !== "unsupported").reduce(
      (now, harness) => wantMaintenance(now, pair(harness), want[harness.target], isInstalled(harness), forced(harness)), intents));
    onClose();
    openDrawer("change");
  }

  return (
    <Dialog
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button disabled={!changed.length} kind="main" onClick={submit}>{changed.length ? `预览 ${changed.length} 处更改` : "没有更改"}</Button>
        </>
      }
      icon={ICONS[skill.name] ?? Wrench}
      onClose={onClose}
      sub={`${skill.name} ${skill.version} · 随程序提供，不进资源库，也不同步`}
      title={headline(skill)}
      wide
    >
      {headline(skill).length + 1 < skill.description.length && <p className="sm-t2 sm-brk">{skill.description}</p>}
      <div className="sm-opts sm-pair">
        {skill.harnesses.map((harness) => (
          <div className="sm-opts" key={harness.target}>
            <Choice
              checked={want[harness.target]}
              data-install={pair(harness)}
              detail={detail(harness, skill, want[harness.target], reset[harness.target])}
              disabled={harness.status === "unsupported"}
              kind="checkbox"
              onSelect={() => setWant((now) => ({ ...now, [harness.target]: !now[harness.target] }))}
              title={harness.targetName}
            />
            {harness.status === "modified" && want[harness.target] && (
              <div className="sm-indent"><Choice checked={reset[harness.target]} detail="本机改动先备份" kind="checkbox" onSelect={() => setReset((now) => ({ ...now, [harness.target]: !now[harness.target] }))} title="换成自带内容" /></div>
            )}
          </div>
        ))}
        {!skill.harnesses.length && <p className="sm-t3">本机没有可安装的工具。</p>}
      </div>
      {removing > 0 && <p className="sm-t3">移除项在变更中心默认不勾选，要再确认一次。</p>}
      <div><Button aria-expanded={body} icon={FileText} onClick={() => setBody((now) => !now)} small>{body ? "收起正文" : "查看正文"}</Button></div>
      {body && <div className="sm-doc"><Markdown text={splitFrontmatter(skill.content).body} /></div>}
    </Dialog>
  );
}
