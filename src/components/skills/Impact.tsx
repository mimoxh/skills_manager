import { Info } from "lucide-react";
import { shortRevision } from "../../lib/text";
import { useShell } from "../../shell";
import type { HarnessImpactEntry } from "../../types";
import { Button, Note } from "../ui/kit";

/** 恢复之后会受影响的安装：只列出来，不会直接改动工具。 */
export function Impact({ entries }: { entries: HarnessImpactEntry[] }) {
  const { openDrawer } = useShell();
  if (!entries.length) return null;
  return (
    <Note icon={Info} tone="amber">
      这些工具里的内容和恢复后的资源库不同，要在变更中心确认后才会改动：
      <ul className="sm-plain">
        {entries.map((entry, index) => (
          <li className="sm-brk" key={index} title={entry.reason}>
            {entry.targetName ?? entry.target} 里的 {entry.server ?? entry.skill}
            {!entry.server && entry.fromRevision && `：${shortRevision(entry.fromRevision)} → ${shortRevision(entry.toRevision)}`}
            {entry.localEdit && `（${entry.localEdit.label}，不会被直接改动）`}
          </li>
        ))}
      </ul>
      <Button onClick={() => openDrawer("change")} small>查看变更</Button>
    </Note>
  );
}
