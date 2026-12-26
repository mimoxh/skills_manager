import { useEffect, useState } from "react";
import { GitCommitHorizontal } from "lucide-react";
import { api } from "../../api";
import { errorText, names, originLabel } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import type { LibraryHistory, LibrarySkillEntry } from "../../types";
import { Note, Tag, Tile } from "../ui/kit";
import { StateHistory } from "./StateHistory";
import { Verdict } from "./Verification";

/** 入库记录和改动记录；改动保留 30 天，可以恢复到之前的状态。 */
export function HistoryTab({ skill }: { skill: LibrarySkillEntry }) {
  const { name } = skill;
  // 详情每次刷新都会换；版本、推荐和验证都没变时（例如只改了分类）不必重读。
  const versions = JSON.stringify(skill.variants);
  const [history, setHistory] = useState<LibraryHistory | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    api.getLibrarySkillHistory(name)
      .then((next) => current && setHistory(next))
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, [name, versions]);

  const entries = (history?.variants ?? [])
    .flatMap((variant) => variant.history.map((entry) => ({ ...entry, variant: variant.name })))
    .sort((a, b) => b.importedAt.localeCompare(a.importedAt));

  return (
    <>
      {error && <div className="sm-gap-top"><Note tone="red">{error}</Note></div>}
      <ul className="sm-targets">
        {entries.map((entry) => (
          <li key={`${entry.variant}/${entry.revision}`}>
            <Tile icon={GitCommitHorizontal} />
            <span className="sm-grow sm-li-body">
              <span className="sm-row">
                <strong>v{entry.version}</strong> 入库 <span className="sm-t3">· {entry.variant}</span>
                {entry.recommended && <Tag tone="main">推荐</Tag>}
                {entry.integrity !== "ok" && <Tag tone="red">{entry.integrity === "mismatch" ? "指纹不符" : "修订缺失"}</Tag>}
              </span>
              <span className="sm-t3 sm-block sm-brk">{names(entry.origins.map(originLabel)) || "来源未知"}</span>
              {!!entry.verification.targets?.length && (
                <span className="sm-t3 sm-block sm-brk">
                  {names(entry.verification.targets.map((target) => `${target.targetName}${target.status === "passed" ? "已通过" : target.status === "failed" ? "没有通过" : "待验收"}`))}
                </span>
              )}
            </span>
            <Verdict status={entry.verification.status} />
            <span className="sm-t3 sm-num" title={entry.importedAt}>{formatTime(entry.importedAt)}</span>
          </li>
        ))}
      </ul>
      <div className="sm-sect sm-sect-tight"><h2>改动记录</h2><span className="sm-t3">保留 30 天，可以恢复到改动之前</span></div>
      <StateHistory kind="skill" name={name} />
    </>
  );
}
