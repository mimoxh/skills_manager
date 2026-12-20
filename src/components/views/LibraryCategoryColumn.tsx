import { useState } from "react";
import { api } from "../../api";
import type { CategoryDeleteImpact, CategoryListing } from "../../types";

export type CategoryFilter =
  | { kind: "all" }
  | { kind: "uncategorized" }
  | { kind: "category"; name: string };

interface LibraryCategoryColumnProps {
  listing: CategoryListing | null;
  filter: CategoryFilter;
  onSelectFilter: (filter: CategoryFilter) => void;
  onChanged: () => Promise<void> | void;
  onRenamed: (from: string, to: string) => void;
}

export function LibraryCategoryColumn({
  listing,
  filter,
  onSelectFilter,
  onChanged,
  onRenamed,
}: LibraryCategoryColumnProps) {
  const [newName, setNewName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [deleteConfirm, setDeleteConfirm] = useState<{ name: string; impact: CategoryDeleteImpact } | null>(null);

  function isSelected(kind: CategoryFilter): boolean {
    if (kind.kind !== filter.kind) return false;
    if (kind.kind === "category" && filter.kind === "category") return kind.name === filter.name;
    return true;
  }

  async function run(action: () => Promise<void>) {
    setError(null);
    setBusy(true);
    try {
      await action();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  function addCategory() {
    const name = newName.trim();
    if (!name) return;
    void run(async () => {
      await api.addLibraryCategory(name);
      setNewName("");
      await onChanged();
    });
  }

  function saveRename(from: string) {
    const to = renameDraft.trim();
    if (!to) return;
    void run(async () => {
      await api.renameLibraryCategory(from, to);
      setRenaming(null);
      onRenamed(from, to);
      await onChanged();
    });
  }

  function requestDelete(name: string) {
    void run(async () => {
      const outcome = await api.deleteLibraryCategory(name, false);
      if (outcome.status === "confirmationRequired") {
        setDeleteConfirm({ name, impact: outcome.impact });
      } else {
        setDeleteConfirm(null);
        await onChanged();
      }
    });
  }

  function confirmDelete() {
    if (!deleteConfirm) return;
    const name = deleteConfirm.name;
    void run(async () => {
      await api.deleteLibraryCategory(name, true);
      setDeleteConfirm(null);
      await onChanged();
    });
  }

  return (
    <div className="library-category-column" aria-label="分类筛选">
      <button
        className={`library-category-item${isSelected({ kind: "all" }) ? " selected" : ""}`}
        onClick={() => onSelectFilter({ kind: "all" })}
        type="button"
      >
        全部（{listing?.skillCount ?? 0}）
      </button>
      <button
        className={`library-category-item${isSelected({ kind: "uncategorized" }) ? " selected" : ""}`}
        onClick={() => onSelectFilter({ kind: "uncategorized" })}
        type="button"
      >
        待分类（{listing?.uncategorizedCount ?? 0}）
      </button>
      {(listing?.categories ?? []).map((category) => (
        <div className="library-category-entry" key={category.name}>
          {renaming === category.name ? (
            <div className="library-category-rename">
              <input
                aria-label={`重命名分类 ${category.name}`}
                className="library-category-input"
                onChange={(event) => setRenameDraft(event.target.value)}
                value={renameDraft}
              />
              <button className="btn btn-secondary btn-sm" disabled={busy} onClick={() => saveRename(category.name)} type="button">
                保存
              </button>
              <button className="btn btn-secondary btn-sm" disabled={busy} onClick={() => setRenaming(null)} type="button">
                取消
              </button>
            </div>
          ) : (
            <>
              <button
                className={`library-category-item${isSelected({ kind: "category", name: category.name }) ? " selected" : ""}`}
                onClick={() => onSelectFilter({ kind: "category", name: category.name })}
                type="button"
              >
                {category.name}（{category.skillCount}）
              </button>
              <div className="library-category-actions">
                <button
                  className="library-category-action"
                  disabled={busy}
                  onClick={() => {
                    setRenaming(category.name);
                    setRenameDraft(category.name);
                    setDeleteConfirm(null);
                  }}
                  type="button"
                >
                  重命名
                </button>
                <button
                  className="library-category-action"
                  disabled={busy}
                  onClick={() => requestDelete(category.name)}
                  type="button"
                >
                  删除
                </button>
              </div>
            </>
          )}
        </div>
      ))}
      <div className="library-category-add">
        <input
          aria-label="新增分类名称"
          className="library-category-input"
          onChange={(event) => setNewName(event.target.value)}
          placeholder="新分类名称"
          value={newName}
        />
        <button className="btn btn-secondary btn-sm" disabled={busy || !newName.trim()} onClick={addCategory} type="button">
          新增分类
        </button>
      </div>
      {error && <div className="library-error">{error}</div>}
      {deleteConfirm && (
        <div className="library-category-confirm">
          <div className="library-category-confirm-title">删除分类「{deleteConfirm.name}」？</div>
          {deleteConfirm.impact.skills.length > 0 && (
            <div className="library-category-confirm-section">
              使用该分类的 Skill：
              {deleteConfirm.impact.skills.map((skill) => (
                <div key={skill.name}>
                  {skill.name}
                  {skill.locked ? "（锁定）" : ""}
                </div>
              ))}
            </div>
          )}
          {deleteConfirm.impact.becomesUncategorized.length > 0 && (
            <div className="library-category-confirm-section">
              删除后变为待分类：{deleteConfirm.impact.becomesUncategorized.join("、")}
            </div>
          )}
          {deleteConfirm.impact.linkedHarnesses.length > 0 && (
            <div className="library-category-confirm-section">
              关联 Harness：{deleteConfirm.impact.linkedHarnesses.join("、")}
            </div>
          )}
          <div className="library-category-confirm-section">Skill 本身不会被删除。</div>
          <div className="library-category-confirm-actions">
            <button className="btn btn-primary btn-sm" disabled={busy} onClick={confirmDelete} type="button">
              确认删除
            </button>
            <button className="btn btn-secondary btn-sm" disabled={busy} onClick={() => setDeleteConfirm(null)} type="button">
              取消
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
