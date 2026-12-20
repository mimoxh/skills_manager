import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import { handleCardActivation } from "../../lib/utils";
import type {
  LibraryHistory,
  LibraryListing,
  LibraryOrigin,
  LibraryRevisionEntry,
  LibrarySkillEntry,
  RevisionFileText,
} from "../../types";

const DETAIL_COLLAPSED_KEY = "skills-manager.skills.detailCollapsed";

type FilePreviewState =
  | { status: "loading" }
  | { status: "loaded"; content: RevisionFileText }
  | { status: "error"; error: string };

function readDetailCollapsed(): boolean {
  if (typeof window === "undefined") return false;
  return window.localStorage.getItem(DETAIL_COLLAPSED_KEY) === "1";
}

function allRevisions(skill: LibrarySkillEntry): LibraryRevisionEntry[] {
  return skill.variants.flatMap((variant) =>
    variant.versions.flatMap((version) => version.revisions),
  );
}

function revisionWarning(revisions: LibraryRevisionEntry[]): string | null {
  if (revisions.some((revision) => revision.integrity === "mismatch")) return "指纹不符";
  if (revisions.some((revision) => revision.integrity === "missing")) return "修订缺失";
  return null;
}

function originLabel(origin: LibraryOrigin): string {
  const legacy = origin.legacyDir ? `旧版目录 ${origin.legacyDir}` : null;
  const git = origin.source
    ? `Git ${origin.source.sourceUrl}${origin.source.relativePath ? ` · ${origin.source.relativePath}` : ""}`
    : null;
  if (legacy && git) return `${legacy} · ${git}`;
  if (legacy) return legacy;
  if (origin.folder) return `文件夹 ${origin.folder}`;
  if (git) return git;
  return "来源未知";
}

function integrityBadge(revision: LibraryRevisionEntry) {
  if (revision.integrity === "ok") return <span className="badge badge-success">完整</span>;
  if (revision.integrity === "mismatch") {
    return <span className="badge badge-warning">指纹不符 · 不可分发</span>;
  }
  return <span className="badge badge-warning">修订缺失 · 不可分发</span>;
}

export function LibrarySkillsPanel({ listing }: { listing: LibraryListing }) {
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [detail, setDetail] = useState<LibrarySkillEntry | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailCollapsed, setDetailCollapsedState] = useState(readDetailCollapsed);
  const [filePreviews, setFilePreviews] = useState<Record<string, FilePreviewState>>({});
  const [history, setHistory] = useState<LibraryHistory | null>(null);
  const [recommendError, setRecommendError] = useState<string | null>(null);
  const [recommending, setRecommending] = useState<string | null>(null);
  const [detailReloadToken, setDetailReloadToken] = useState(0);

  const filteredSkills = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query) return listing.skills;
    return listing.skills.filter((skill) => skill.name.toLowerCase().includes(query));
  }, [listing.skills, searchQuery]);

  useEffect(() => {
    if (!selectedName) return;
    let cancelled = false;
    setDetailLoading(true);
    setDetailError(null);
    setDetail(null);
    setHistory(null);
    setRecommendError(null);
    setFilePreviews({});
    api.getLibrarySkill(selectedName)
      .then((skill) => {
        if (!cancelled) setDetail(skill);
      })
      .catch((error) => {
        if (!cancelled) setDetailError(String(error));
      })
      .finally(() => {
        if (!cancelled) setDetailLoading(false);
      });
    api.getLibrarySkillHistory(selectedName)
      .then((result) => {
        if (!cancelled) setHistory(result);
      })
      .catch(() => {
        if (!cancelled) setHistory(null);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedName, detailReloadToken]);

  function setRecommended(variantName: string, version: string, revision: string) {
    if (!selectedName) return;
    setRecommendError(null);
    setRecommending(revision);
    api.setLibraryRecommended(selectedName, variantName, version, revision)
      .then(() => {
        setDetailReloadToken((token) => token + 1);
      })
      .catch((error) => {
        setRecommendError(String(error));
      })
      .finally(() => {
        setRecommending(null);
      });
  }

  function selectSkill(name: string) {
    setSelectedName(name);
  }

  function setDetailCollapsed(collapsed: boolean) {
    setDetailCollapsedState(collapsed);
    window.localStorage.setItem(DETAIL_COLLAPSED_KEY, collapsed ? "1" : "0");
  }

  function loadFilePreview(revision: string, path: string) {
    const key = `${revision}\n${path}`;
    if (filePreviews[key]?.status === "loading" || filePreviews[key]?.status === "loaded") return;
    setFilePreviews((current) => ({ ...current, [key]: { status: "loading" } }));
    api.readLibraryRevisionFile(revision, path)
      .then((content) => {
        setFilePreviews((current) => ({ ...current, [key]: { status: "loaded", content } }));
      })
      .catch((error) => {
        setFilePreviews((current) => ({ ...current, [key]: { status: "error", error: String(error) } }));
      });
  }

  return (
    <div className="library-panel">
      <div className="library-toolbar">
        <div>
          <div className="card-title">资源库</div>
          <div className="card-desc">集中保存的 Skill、版本与修订</div>
        </div>
        <input
          aria-label="搜索资源库 Skill"
          className="library-search"
          onChange={(event) => setSearchQuery(event.target.value)}
          placeholder="按名称搜索"
          type="text"
          value={searchQuery}
        />
      </div>
      <div className="library-body">
        <div className="library-list" aria-label="资源库 Skill 列表">
          {filteredSkills.map((skill) => {
            const revisions = allRevisions(skill);
            const variantCount = skill.variants.length;
            const versionCount = skill.variants.reduce((count, variant) => count + variant.versions.length, 0);
            const warning = revisionWarning(revisions);
            return (
              <div
                className={`library-row${selectedName === skill.name ? " selected" : ""}`}
                key={skill.name}
                onClick={() => selectSkill(skill.name)}
                onKeyDown={(event) => handleCardActivation(event, () => selectSkill(skill.name))}
                role="button"
                tabIndex={0}
              >
                <div className="library-row-main">
                  <span className="library-row-name">{skill.name}</span>
                  {skill.categories.map((category) => (
                    <span className="badge badge-user-tag" key={category.name}>
                      {category.name}{category.locked ? " · 锁定" : ""}
                    </span>
                  ))}
                  {warning && <span className="badge badge-warning">{warning}</span>}
                </div>
                <div className="library-row-counts">
                  {variantCount} 变体 · {versionCount} 版本 · {revisions.length} 修订
                </div>
              </div>
            );
          })}
          {!listing.skills.length && <div className="library-empty">资源库中还没有 Skill</div>}
          {!!listing.skills.length && !filteredSkills.length && (
            <div className="library-empty">没有匹配的资源库 Skill</div>
          )}
        </div>
        {detailCollapsed ? (
          <div className="library-detail-collapsed">
            <button className="btn btn-secondary btn-sm" onClick={() => setDetailCollapsed(false)} type="button">
              展开详情
            </button>
          </div>
        ) : (
          <aside className="library-detail" aria-label="资源库 Skill 详情">
            <div className="library-detail-header">
              <div>
                <div className="card-title">{detail?.name ?? selectedName ?? "Skill 详情"}</div>
                {detail && (
                  <div className="library-detail-categories">
                    {detail.categories.length ? detail.categories.map((category) => (
                      <span className="badge badge-user-tag" key={category.name}>
                        {category.name}{category.locked ? " · 锁定" : ""}
                      </span>
                    )) : <span className="library-muted">无分类</span>}
                  </div>
                )}
              </div>
              <button className="btn btn-secondary btn-sm" onClick={() => setDetailCollapsed(true)} type="button">
                收起详情
              </button>
            </div>
            {!selectedName && <div className="library-empty">选择一个 Skill 查看详情</div>}
            {detailLoading && <div className="library-empty">加载详情中…</div>}
            {detailError && <div className="library-error">{detailError}</div>}
            {detail && !detailLoading && (
              <div className="library-detail-content">
                {detail.variants.map((variant) => (
                  <section className="library-variant" key={variant.name}>
                    <div className="library-variant-title">
                      变体 {variant.name} · {variant.targets.length ? variant.targets.join("、") : "通用"}
                    </div>
                    {variant.recommended && (
                      <div className="library-recommend-line">
                        推荐 {variant.recommended.version} · {variant.recommended.revision.replace(/^sha256:/, "").slice(0, 12)} ·{" "}
                        {variant.recommended.mode === "auto"
                          ? "首个版本自动推荐"
                          : `手动改选于 ${new Date(variant.recommended.setAt).toLocaleString()}`}
                      </div>
                    )}
                    {recommendError && <div className="library-error">{recommendError}</div>}
                    {variant.versions.map((version) => (
                      <div className="library-version" key={version.version}>
                        <div className="library-version-title">
                          版本 {version.version}
                          {version.versionInferred && <span className="badge badge-muted">推断</span>}
                        </div>
                        {version.revisions.map((revision) => (
                          <article className="library-revision" key={revision.revision}>
                            <div className="library-revision-top">
                              {integrityBadge(revision)}
                              <span className="library-muted" title={revision.importedAt}>
                                入库 {new Date(revision.importedAt).toLocaleString()}
                              </span>
                              {variant.recommended?.revision === revision.revision ? (
                                <span className="badge badge-success">推荐</span>
                              ) : (
                                <button
                                  className="btn btn-secondary btn-sm"
                                  disabled={recommending !== null}
                                  onClick={() => setRecommended(variant.name, version.version, revision.revision)}
                                  type="button"
                                >
                                  设为推荐
                                </button>
                              )}
                            </div>
                            <div className="library-fingerprint">{revision.revision}</div>
                            <div className="library-origins">
                              {revision.origins.map((origin, index) => (
                                <div key={`${originLabel(origin)}-${index}`}>{originLabel(origin)}</div>
                              ))}
                            </div>
                            {revision.files && revision.files.length > 0 && (
                              <div className="library-files">
                                {revision.files.map((file) => {
                                  const key = `${revision.revision}\n${file.path}`;
                                  const preview = filePreviews[key];
                                  return (
                                    <div className="library-file" key={file.path}>
                                      <button
                                        className="library-file-button"
                                        onClick={() => loadFilePreview(revision.revision, file.path)}
                                        type="button"
                                      >
                                        {file.path}
                                      </button>
                                      <span className="library-muted">{file.size} 字节</span>
                                      {preview?.status === "loading" && <span className="library-muted">读取中…</span>}
                                      {preview?.status === "error" && <div className="library-error">{preview.error}</div>}
                                      {preview?.status === "loaded" && (
                                        <>
                                          {preview.content.truncated && (
                                            <div className="library-muted">只显示前 256 KiB</div>
                                          )}
                                          <pre className="library-file-preview">{preview.content.text}</pre>
                                        </>
                                      )}
                                    </div>
                                  );
                                })}
                              </div>
                            )}
                          </article>
                        ))}
                      </div>
                    ))}
                    {(() => {
                      const variantHistory = history?.variants.find((entry) => entry.name === variant.name);
                      if (!variantHistory || !variantHistory.history.length) return null;
                      return (
                        <div className="library-history">
                          <div className="library-version-title">历史版本</div>
                          {variantHistory.history.map((entry) => (
                            <div className="library-history-row" key={entry.revision}>
                              <span className="library-muted" title={entry.importedAt}>
                                {new Date(entry.importedAt).toLocaleString()}
                              </span>
                              <span>
                                版本 {entry.version}
                                {entry.versionInferred && <span className="badge badge-muted">推断</span>}
                              </span>
                              <span className="library-fingerprint-inline" title={entry.revision}>
                                {entry.revision.replace(/^sha256:/, "").slice(0, 12)}
                              </span>
                              <span className="library-muted">
                                {entry.origins.map(originLabel).join("、") || "来源未知"}
                              </span>
                              <span className="badge badge-muted">
                                {entry.verification.status === "unverified" ? "未验证" : entry.verification.status}
                              </span>
                              {entry.recommended && <span className="badge badge-success">推荐</span>}
                            </div>
                          ))}
                        </div>
                      );
                    })()}
                  </section>
                ))}
              </div>
            )}
          </aside>
        )}
      </div>
    </div>
  );
}
