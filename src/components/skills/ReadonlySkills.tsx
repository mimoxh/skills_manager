import { Lock } from "lucide-react";
import { readonlyGroups, type ReadonlyGroup } from "../../lib/places";
import { useShell } from "../../shell";
import { Icon, Tag } from "../ui/kit";
import { toolIcon } from "../ui/toolIcon";

const KINDS: Record<ReadonlyGroup["kind"], string> = { system: "系统自带", builtin: "应用内置", isolated: "Bot 私有，互相隔离" };

/** 工具自带、应用内置和 Bot 私有的 Skill：默认折叠，只供查看，不进任何主计数。 */
export function ReadonlySkills({ each }: { each?: boolean }) {
  const { wb } = useShell();
  const groups = readonlyGroups(wb.data.installs);
  if (!groups.length) return null;
  const rows = (group: ReadonlyGroup) => (
    <ul className="sm-ro-rows">
      {group.copies.map((copy) => <li className="sm-cut" key={copy.path} title={copy.path}>{copy.skill}</li>)}
    </ul>
  );
  const head = (group: ReadonlyGroup) => (
    <span className="sm-row">
      <Icon icon={toolIcon(group.target)} size={15} />
      <strong className="sm-cut">{group.name}</strong>
      <Tag icon={Lock}>{KINDS[group.kind]}</Tag>
      <span className="sm-t3 sm-num">{group.copies.length} 个</span>
    </span>
  );
  if (each) {
    return (
      <ul className="sm-list sm-ro">
        {groups.map((group) => (
          <li key={group.key}>
            <details className="sm-grow">
              <summary>{head(group)}</summary>
              <p className="sm-t3 sm-mono sm-brk">{group.copies[0].path.replace(/[\\/][^\\/]+$/, "")}</p>
              {rows(group)}
            </details>
          </li>
        ))}
      </ul>
    );
  }
  return (
    <details className="sm-group" data-group="readonly">
      <summary>系统与应用内置<span className="sm-t3 sm-num"> {groups.reduce((sum, group) => sum + group.copies.length, 0)} 个，只读，不计入总数</span></summary>
      {groups.map((group) => <div className="sm-gap" key={group.key}>{head(group)}{rows(group)}</div>)}
    </details>
  );
}
