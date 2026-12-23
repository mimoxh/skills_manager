/** 变更内容的展示：命令对照、文件差异、申请明细。工作台、变更中心和确认框共用。 */
import { FileCode, KeyRound, Terminal, TriangleAlert } from "lucide-react";
import { contentFiles, requestComparisons, requestItems, type Comparison } from "../../lib/requests";
import { compareWords, launchWords, readable, type Word } from "../../lib/text";
import { cx } from "../../lib/utils";
import type { ChangeRequest, ChangeRequestContent, McpDistributionItem, RevisionDiff } from "../../types";
import { Icon } from "../ui/kit";

function Words({ words, tone }: { words: Word[]; tone: "red" | "gold" }) {
  if (!words.length) return <>（无）</>;
  return (
    <>
      {words.map((word, index) => (
        <span key={index}>{index > 0 && " "}{word.changed ? <mark className={`sm-is-${tone}`}>{word.text}</mark> : word.text}</span>
      ))}
    </>
  );
}

export function CommandBlock({ label, words, tone }: { label: string; words: Word[]; tone: "red" | "gold" }) {
  return (
    <div className="sm-cmd">
      <span>{label}</span>
      <div className="sm-line"><Words tone={tone} words={words} /></div>
    </div>
  );
}

export function ComparisonBlock({ value, showLabel }: { value: Comparison; showLabel: boolean }) {
  return (
    <div className="sm-compare">
      {showLabel && <strong className="sm-brk">{readable(value.label)}</strong>}
      <CommandBlock label="现在" tone="red" words={value.before} />
      <CommandBlock label="批准后" tone="gold" words={value.after} />
      {value.where && <p className="sm-t3 sm-brk">写到 <span className="sm-mono">{value.where}</span></p>}
    </div>
  );
}

/** 队列里的 MCP 变更：写入前后的启动命令。 */
export function LaunchBlock({ launch }: { launch: NonNullable<McpDistributionItem["launch"]> }) {
  const { before, after } = compareWords(launchWords(launch.before), launchWords(launch.after));
  return (
    <>
      {launch.before && <CommandBlock label="现在" tone="red" words={before} />}
      {launch.after && <CommandBlock label="写入后" tone="gold" words={after} />}
    </>
  );
}

const DIFF_GROUPS = [["added", "+"], ["modified", "~"], ["removed", "-"]] as const;

export function DiffFiles({ diff }: { diff?: RevisionDiff | null }) {
  const files = DIFF_GROUPS.flatMap(([key, mark]) => (diff?.[key] ?? []).map((path) => ({ mark, path })));
  if (!files.length) return null;
  return <div className="sm-diff">{files.map(({ mark, path }) => <span key={mark + path}>{mark} {path}</span>)}</div>;
}

export function diffCounts(diff?: RevisionDiff | null): string {
  if (!diff) return "";
  return [["新增", diff.added], ["修改", diff.modified], ["删除", diff.removed]]
    .filter(([, files]) => files.length > 0)
    .map(([label, files]) => `${label} ${files.length}`)
    .join("、");
}

export function ReasonList({ reasons }: { reasons: string[] }) {
  return (
    <ul className="sm-why">
      {reasons.map((reason) => (
        <li key={reason}>
          <Icon icon={reason.includes("可执行文件") ? FileCode : reason.includes("权限") ? KeyRound : reason.includes("MCP") ? Terminal : TriangleAlert} />
          <span className="sm-brk">{readable(reason)}</span>
        </li>
      ))}
    </ul>
  );
}

function ContentFiles({ content, all }: { content: ChangeRequestContent; all: boolean }) {
  const files = contentFiles(content).filter((file) => all || file.change !== "unchanged");
  const hidden = content.fileCount - files.length;
  return (
    <div>
      <span className="sm-t3">{content.skill} {content.version}{content.newSkill ? "，新 Skill" : ""}，共 {content.fileCount} 个文件</span>
      <div className="sm-diff">
        {files.map((file) => (
          <span className={cx(file.executable && file.change !== "unchanged" && "sm-t-amber")} key={file.path} title={file.executable ? "可执行文件" : undefined}>
            {file.mark} {file.path}
          </span>
        ))}
        {hidden > 0 && <span>另有 {hidden} 个{all ? "未列出" : "没有变化"}</span>}
      </div>
    </div>
  );
}

/** 申请要做的全部内容；`all` 时连没变化的文件也列出。 */
export function RequestDetails({ request, all }: { request: ChangeRequest; all: boolean }) {
  const comparisons = requestComparisons(request);
  const others = requestItems(request).filter((item) => !item.launch);
  return (
    <>
      <ReasonList reasons={request.reasons} />
      {comparisons.map((value, index) => <ComparisonBlock key={index} showLabel={comparisons.length > 1 || value.label.includes("权限声明")} value={value} />)}
      {others.length > 0 && (
        <ul className="sm-plain">
          {others.map((item) => (
            <li className="sm-brk" key={item.id}>
              {readable(item.cause ?? item.id)}
              <DiffFiles diff={item.diff} />
              {item.path && <span className="sm-t3 sm-mono sm-brk">{item.path}</span>}
            </li>
          ))}
        </ul>
      )}
      {(request.preview.contentChanges ?? []).map((content) => (
        <ContentFiles all={all} content={content} key={`${content.skill}/${content.variant}/${content.version}`} />
      ))}
    </>
  );
}
