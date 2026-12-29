import { useEffect, useMemo, useState } from "react";
import {
  ChevronRight, FileText, ListChecks, PackageOpen, Plus, Search, TriangleAlert, WandSparkles, X,
} from "lucide-react";
import { api } from "../../api";
import { installsStatus, placeText, placesOf, unmanagedSkills, whereText, type InstallsStatus, type Place } from "../../lib/places";
import { names } from "../../lib/text";
import { editedCount } from "../../lib/todos";
import { cx } from "../../lib/utils";
import { useShell, type SkillTask } from "../../shell";
import type { LibrarySkillEntry } from "../../types";
import { RunDialog } from "../changes/RunDialog";
import { Button, CheckBox, Empty, Icon, IconButton, Monogram, Note } from "../ui/kit";
import { Layer } from "../ui/Layer";
import { Categories } from "./Categories";
import { Menu } from "../ui/Menu";
import { toolIcon } from "../ui/toolIcon";
import { brokenTargets, filterLabel, filterSkills, integrityFlag, recommendedVersion } from "./model";
import { ReadonlySkills } from "./ReadonlySkills";
import { SkillDetail } from "./SkillDetail";
import { TASK_LINKS } from "./taskLinks";
import { TaskPane } from "./tasks/TaskPane";

/** 列表只负责筛选和选择，显式打开详情或任务才加载抽屉。 */
export function SkillsView() {
  const { wb, state, skills: place, setSkills, openTask, toast, attempt, refreshCategories } = useShell();
  const [query, setQuery] = useState("");
  const [many, setMany] = useState<Set<string> | null>(null);
  const [updating, setUpdating] = useState<Set<string> | null>(null);
  const [classifying, setClassifying] = useState(false);
  const { library, reviews, drafts, categories } = wb.data;
  const all = library?.skills ?? [];
  const shown = useMemo(() => filterSkills(all, place.filter, query), [all, place.filter, query]);
  const broken = useMemo(() => brokenTargets(state.presets, state.agents), [state.presets, state.agents]);
  const edits = editedCount(wb.data);
  const status = installsStatus(wb);
  // 不在资源库里的没有分类，只在「全部」里列出。
  const words = query.trim().toLowerCase();
  const unmanaged = place.filter.kind === "all" ? unmanagedSkills(wb.data.installs).filter((item) => item.skill.toLowerCase().includes(words)) : [];
  const picked = place.skill;
  const close = () => setSkills({ task: null, skill: null });

  // 分类被改名或删掉后，不停在一个不存在的分类上。
  useEffect(() => {
    if (place.filter.kind !== "category" || !categories) return;
    const { name } = place.filter;
    if (!categories.categories.some((category) => category.name === name)) setSkills({ filter: { kind: "all" } });
  }, [categories, place.filter, setSkills]);

  const updates = wb.changes.filter((change) => change.action === "update" && change.selectable && change.source !== "mcp" && change.source !== "maintenance");
  const chosen = updating ? updates.filter((change) => updating.has(change.name)) : [];

  async function classify(list: string[]) {
    setClassifying(true);
    await attempt(async () => {
      const report = await api.runAiClassify(list);
      const failed = report.results.filter((result) => result.outcome === "failed" || result.outcome === "error").length;
      toast(`${list.length} 个 Skill 已重新分类${failed ? `，${failed} 个没有成功` : ""}；把握不足的在「AI 分类待审」`, { bad: failed > 0 });
      setMany(null);
      void refreshCategories();
    });
    setClassifying(false);
  }

  const due = [reviews.length && `${reviews.length} 条分类建议`, edits && `${edits} 处本机修改`].filter(Boolean) as string[];
  const counts: Partial<Record<SkillTask, number>> = { drafts: drafts?.drafts.length, review: reviews.length, edits };
  const notices = [...(drafts?.notices.map((notice) => notice.message) ?? []), ...wb.cleanedDrafts.map((draft) => `草稿 ${draft.name} 已过期并清理`)];

  return (
    <div className="sm-split">
      <div className="sm-lane">
        <div className="sm-listbar">
          <h1 className="sm-title">Skills</h1>
          <span className="sm-t2 sm-grow">{all.length} 个已入库</span>
          <span className="sm-search">
            <Icon icon={Search} size={14} />
            <input
              aria-label="查找 Skill"
              className="sm-input"
              onChange={(event) => setQuery(event.target.value)}
              placeholder={place.filter.kind === "all" ? "按名称或简介查找" : `在「${filterLabel(place.filter)}」里查找`}
              spellCheck={false}
              type="search"
              value={query}
            />
          </span>
          <Button icon={Plus} kind="main" onClick={() => openTask("import")} title="导入 Skill">导入</Button>
          <Menu
            items={[
              ...TASK_LINKS.map(({ task, icon, label }) => ({
                icon, label, onSelect: () => openTask(task),
                count: counts[task],
              })),
              { icon: ListChecks, label: "多选", disabled: !all.length, onSelect: () => { setSkills({ task: null }); setMany(new Set()); } },
            ]}
            label="更多"
          />
        </div>
        <Categories />
        {due.length > 0 && !place.task && !many && (
          <div className="sm-hint">
            <Icon icon={WandSparkles} size={15} />
            <span className="sm-grow">{names(due)}</span>
            <Button kind="bare" onClick={() => openTask(reviews.length ? "review" : "edits")} small>处理</Button>
          </div>
        )}
        {notices.length > 0 && place.task !== "drafts" && (
          <div className="sm-hint">
            <Icon icon={FileText} size={15} />
            <span className="sm-grow" title={notices.join("\n")}>{notices.length === 1 ? notices[0] : `${notices.length} 条草稿提醒`}</span>
            <Button kind="bare" onClick={() => openTask("drafts")} small>查看</Button>
          </div>
        )}
        <div aria-label={`${filterLabel(place.filter)} Skill`} className="sm-rows" role="group">
          {shown.length > 0 && (
            <div aria-hidden="true" className="sm-columns">
              <span>Skill 名称</span><span>分类</span><span>分发状态</span><span>推荐版本</span>
            </div>
          )}
          {shown.map((skill) => (
            <Row
              checked={many?.has(skill.name)}
              key={skill.name}
              onOpen={() => {
                if (!many) return setSkills({ skill: skill.name, task: null });
                const next = new Set(many);
                if (!next.delete(skill.name)) next.add(skill.name);
                setMany(next);
              }}
              places={placesOf(skill.name, wb, broken)}
              pressed={!many && !place.task && picked === skill.name}
              skill={skill}
              status={status}
            />
          ))}
          {!library && !wb.loading && <div className="sm-pad"><Note icon={TriangleAlert} tone="red">资源库读取失败：{wb.readErrors.find((error) => error.startsWith("资源库"))}</Note></div>}
          {library && !shown.length && (all.length
            ? <Empty icon={Search} title="没有找到">{query ? "换个词，或者选「全部」分类再找。" : "这个分类里还没有 Skill。"}</Empty>
            : <Empty icon={PackageOpen} title="资源库还是空的">点「导入」从文件夹、ZIP 或 Git 添加，或在「更多」里接管工具里已有的 Skill。</Empty>)}
          {!many && unmanaged.length > 0 && (
            <section aria-label="未接管" className="sm-group" data-group="unmanaged">
              <div className="sm-row">
                <h2>未接管</h2>
                <span className="sm-t3 sm-num sm-grow">{unmanaged.length} 个，资源库里没有</span>
                <Button kind="tint" onClick={() => openTask("adopt")} small>去接管</Button>
              </div>
              {unmanaged.map((item) => (
                <div className="sm-r" data-unmanaged={item.skill} key={item.skill} title={item.copies.map((copy) => `${copy.targetName}：${copy.path}\n${copy.reason}`).join("\n")}>
                  <Monogram name={item.skill} size={32} />
                  <span className="sm-grow">
                    <span className="sm-row"><strong className="sm-cut">{item.skill}</strong><span className="sm-grow" /><span className="sm-flag sm-t-amber">未接管</span></span>
                    <span className="sm-row"><span className="sm-t3 sm-cut">{names(item.where)}</span></span>
                  </span>
                </div>
              ))}
            </section>
          )}
          {!many && place.filter.kind === "all" && !words && <ReadonlySkills />}
        </div>
        {many && (
          <div className="sm-batch">
            <span className="sm-grow">已选 {many.size} 个</span>
            <Button disabled={!updates.some((change) => many.has(change.name))} kind="tint" onClick={() => setUpdating(new Set(many))} small>更新</Button>
            <Button disabled={!many.size || classifying} onClick={() => void classify([...many])} small>{classifying ? "正在分类…" : "AI 重新分类"}</Button>
            <IconButton icon={X} label="退出多选" onClick={() => setMany(null)} />
          </div>
        )}
      </div>
      {(place.task || picked) && (
        <Layer onClose={close} soft>
          <section aria-label={place.task ? "资源库任务" : picked ?? undefined} aria-modal="true" className="sm-inspector sm-detail" role="dialog">
            {place.task ? (
              <TaskPane key={place.task} task={place.task} />
            ) : picked && (
              <>
                <IconButton className="sm-detail-close" data-autofocus="" icon={X} label="关闭详情" onClick={close} />
                <SkillDetail key={picked} name={picked} onUpdate={() => setUpdating(new Set([picked]))} />
              </>
            )}
          </section>
        </Layer>
      )}
      {updating && (
        <RunDialog
          changes={chosen}
          onClose={() => {
            setUpdating(null);
            setMany(null);
          }}
          title={updating.size === 1 ? `更新 ${[...updating][0]}` : `更新 ${new Set(chosen.map((change) => change.name)).size} 个 Skill`}
        />
      )}
    </div>
  );
}

function Row({ skill, places, status, pressed, checked, onOpen }: { skill: LibrarySkillEntry; places: Place[]; status: InstallsStatus; pressed: boolean; checked?: boolean; onOpen: () => void }) {
  const category = names(skill.categories.map((item) => item.name)) || "待分类";
  const version = recommendedVersion(skill);
  const selecting = checked !== undefined;
  const updates = places.filter((place) => place.change?.action === "update" && place.change.selectable).length;
  const flag = integrityFlag(skill);
  const installed = places.filter((place) => place.record || place.copy || place.from === "foreign");
  const where = whereText(places, status);
  const versionText = [version ? `v${version}` : "未推荐", skill.variants.length > 1 && `${skill.variants.length} 个变体`].filter(Boolean).join(" · ");
  const missed = status.state === "failed" ? [status.reason ?? "安装记录读取失败"] : places.filter((place) => place.broken).map((place) => `${place.harness.targetName}：${place.broken}`);
  const title = [...installed.filter((place) => !place.broken).map((place) => `${place.harness.targetName}：${placeText(place)}`), ...missed].join("\n") || where;
  return (
    <button
      aria-checked={selecting ? checked : undefined}
      aria-pressed={selecting ? undefined : pressed}
      className="sm-r"
      data-skill={skill.name}
      data-tone={skill.name.charCodeAt(0) % 3}
      onClick={onOpen}
      role={selecting ? "checkbox" : undefined}
      type="button"
    >
      <span className="sm-row">
        {selecting ? <CheckBox /> : <Monogram name={skill.name} size={38} />}
        <span className="sm-grow">
          <strong className="sm-cut" title={skill.name}>{skill.name}</strong>
          {skill.description && <span className="sm-cut sm-t3" title={skill.description}>{skill.description}</span>}
        </span>
      </span>
      <span className="sm-cut sm-t2" title={category}>{category}</span>
      <span className="sm-distribution">
        {flag
          ? <span className="sm-flag sm-t-red">{flag.label}</span>
          : updates > 0 && <span className="sm-flag sm-t-amber">{updates} 处可更新</span>}
        <span className="sm-where" title={title}>
          {where
            ? <span className={cx("sm-t3", missed.length > 0 && !installed.length && "sm-t-red")}>{where}</span>
            : <span className="sm-installed">已装至 {installed.length} 个工具</span>}
          {installed.map((place) => (
            <Icon
              className={cx(place.broken ? "sm-t-red" : place.change?.action === "update" && "sm-t-amber")}
              icon={toolIcon(place.harness.target)}
              key={place.harness.agentId}
              size={13}
            />
          ))}
        </span>
      </span>
      <span className="sm-ver sm-cut" title={versionText}>{versionText}</span>
      <Icon icon={ChevronRight} size={16} />
    </button>
  );
}
