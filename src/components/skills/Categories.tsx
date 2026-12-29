import { useShell, type CategoryFilter } from "../../shell";

function sameFilter(a: CategoryFilter, b: CategoryFilter) {
  return a.kind === b.kind && (a.kind !== "category" || (b.kind === "category" && a.name === b.name));
}

export function Categories() {
  const { wb, skills, setSkills, manageCategories } = useShell();
  const listing = wb.data.categories;
  const rows: { label: string; count: number; filter: CategoryFilter }[] = [
    { label: "全部", count: listing?.skillCount ?? 0, filter: { kind: "all" } },
    ...(listing?.categories ?? []).map((category) => ({
      label: category.name,
      count: category.skillCount,
      filter: { kind: "category" as const, name: category.name },
    })),
    { label: "待分类", count: listing?.uncategorizedCount ?? 0, filter: { kind: "uncategorized" } },
  ];
  return (
    <div aria-label="分类" className="sm-sub" role="group">
      {rows.map((row) => (
        <button
          aria-pressed={!skills.task && sameFilter(row.filter, skills.filter)}
          key={`${row.filter.kind}/${row.label}`}
          onClick={() => setSkills({ filter: row.filter, skill: null, task: null })}
          title={row.label}
          type="button"
        >
          <span className="sm-grow sm-cut">{row.label}</span>
          <span>{row.count}</span>
        </button>
      ))}
      <button onClick={manageCategories} type="button">管理分类</button>
    </div>
  );
}
