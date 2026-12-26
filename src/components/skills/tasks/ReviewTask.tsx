import { useState } from "react";
import { CircleCheck } from "lucide-react";
import { api } from "../../../api";
import { useAhead } from "../../../hooks/useAhead";
import { names } from "../../../lib/text";
import { useShell } from "../../../shell";
import type { AiClassifyReviewEntry } from "../../../types";
import { Button, Empty, Meter, Monogram, Tag } from "../../ui/kit";
import { TaggingDialog } from "../TaggingDialog";

const KINDS: Record<string, string> = { newCategory: "建议新建分类", lowConfidence: "把握不足", failed: "分类失败" };

export function ReviewTask() {
  const { wb, attempt, refreshCategories } = useShell();
  const [busy, setBusy] = useState<string | null>(null);
  const [tagging, setTagging] = useState<AiClassifyReviewEntry | null>(null);
  const [reviews, show] = useAhead(wb.data.reviews);
  const { library } = wb.data;

  async function run(skill: string, task: () => Promise<unknown>, done: string) {
    setBusy(skill);
    await attempt(async () => {
      await task();
      show((current) => current.filter((item) => item.skill !== skill));
      void refreshCategories();
    }, done);
    setBusy(null);
  }

  if (!reviews.length) return <Empty icon={CircleCheck} title="都审完了">新的分类建议会出现在这里和工作台。</Empty>;
  return (
    <div className="sm-opts sm-roomy">
      {reviews.map((item) => {
        const failed = item.kind === "failed";
        const suggested = [...item.suggestedCategories, ...item.proposedCategories];
        const sure = item.confidence === null ? null : Math.round(item.confidence * 100);
        return (
          <article className="sm-req" data-review={item.skill} key={item.skill}>
            <div className="sm-row"><Monogram name={item.skill} size={32} /><strong className="sm-grow sm-cut">{item.skill}</strong><Tag tone={failed ? "red" : "main"}>{KINDS[item.kind] ?? item.kind}</Tag></div>
            <p className="sm-t2 sm-brk">{item.reason}</p>
            {suggested.length > 0 && (
              <div className="sm-row sm-wrap">
                <span>建议放进</span>
                {suggested.map((name) => <Tag key={name} tone="main">{name}{item.proposedCategories.includes(name) ? "（新分类）" : ""}</Tag>)}
                <span className="sm-grow" />
                {sure !== null && <><span className="sm-t3 sm-num">把握 {sure}%</span><Meter value={sure} width={84} /></>}
              </div>
            )}
            <div className="sm-row">
              {failed
                ? <Button disabled={busy !== null} kind="main" onClick={() => void run(item.skill, () => api.runAiClassify([item.skill]), `${item.skill} 已重新分类`)} small>{busy === item.skill ? "正在分类…" : "重新分类"}</Button>
                : <Button disabled={busy !== null} kind="main" onClick={() => void run(item.skill, () => api.approveAiClassifyReview(item.skill), `${item.skill} 已放进${names(suggested.map((name) => `「${name}」`))}并锁定`)} small>批准</Button>}
              <Button disabled={busy !== null} onClick={() => setTagging(item)} small>自己选分类</Button>
              {!failed && <Button disabled={busy !== null} onClick={() => void run(item.skill, () => api.runAiClassify([item.skill]), `${item.skill} 已重新分类`)} small>重新分类</Button>}
              <span className="sm-grow" />
              <Button disabled={busy !== null} kind="bare" onClick={() => void run(item.skill, () => api.dismissAiClassifyReview(item.skill), "已忽略，分类保持不变")} small>忽略</Button>
            </div>
          </article>
        );
      })}
      {tagging && (
        <TaggingDialog
          onClose={() => setTagging(null)}
          skill={library?.skills.find((skill) => skill.name === tagging.skill) ?? { name: tagging.skill, categories: [] }}
        />
      )}
    </div>
  );
}
