import { useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "../../api";
import type { MigrationPreview } from "../../types";
import { useTheme } from "../../hooks/useTheme";

interface MigrationPreviewViewProps {
  preview?: MigrationPreview;
  error?: string;
  notice?: string;
}

type ConflictChoice = "history" | "variant" | "separate";

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="card" style={{ marginBottom: 14 }}>
      <div className="card-header">
        <div className="card-title">{title}</div>
      </div>
      <div className="card-body">{children}</div>
    </div>
  );
}

const thStyle: React.CSSProperties = {
  textAlign: "left",
  fontSize: 12,
  color: "var(--text-secondary)",
  fontWeight: 500,
  padding: "4px 12px 4px 0",
  borderBottom: "1px solid var(--border)",
};

const tdStyle: React.CSSProperties = {
  fontSize: 13,
  padding: "6px 12px 6px 0",
  borderBottom: "1px solid var(--border)",
  verticalAlign: "top",
};

const choiceLabels: Array<{ value: ConflictChoice; label: string }> = [
  { value: "history", label: "作为同一变体的历史版本" },
  { value: "variant", label: "作为新变体" },
  { value: "separate", label: "作为独立 Skill" },
];

// 旧版数据迁移预览：确认前不上传任何内容、不改动任何 Harness；同名不同内容由用户逐份决定。
export function MigrationPreviewView({ preview, error, notice }: MigrationPreviewViewProps) {
  useTheme();
  const [decisions, setDecisions] = useState<Record<string, ConflictChoice>>({});
  const [confirming, setConfirming] = useState(false);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const [completed, setCompleted] = useState(false);

  async function handleQuit() {
    await getCurrentWindow().close();
  }

  const undecidedCount = preview?.nameConflicts.reduce(
    (count, conflict) => count + conflict.members.slice(1).filter((member) => !decisions[member.legacyDirs[0]]).length,
    0,
  ) ?? 0;

  async function handleConfirm() {
    if (!preview || confirming || undecidedCount > 0) return;
    setConfirming(true);
    setConfirmError(null);
    try {
      await api.confirmMigration(preview.previewId, decisions);
      setCompleted(true);
      await api.restartApp();
    } catch (error) {
      setConfirmError(String(error));
      setConfirming(false);
    }
  }

  return (
    <div style={{ height: "100%", overflow: "auto", padding: "28px 32px" }}>
      <div style={{ maxWidth: 880, margin: "0 auto" }}>
        {notice && (
          <div className="card" style={{ marginBottom: 14, borderColor: "var(--primary)" }}>
            <div className="card-body" style={{ fontSize: 13, lineHeight: 1.6 }}>{notice}</div>
          </div>
        )}
        {error !== undefined ? (
          <>
            <h1 style={{ fontSize: 20, fontWeight: 600, marginBottom: 8 }}>旧版数据备份失败，未生成迁移预览</h1>
            <div className="card" style={{ marginBottom: 14 }}>
              <div className="card-body">
                <div style={{ fontSize: 13, color: "var(--warning, var(--text))", whiteSpace: "pre-wrap" }}>{error}</div>
              </div>
            </div>
          </>
        ) : preview ? (
          <>
            <h1 style={{ fontSize: 20, fontWeight: 600, marginBottom: 8 }}>旧版数据迁移预览</h1>
            <div className="card" style={{ marginBottom: 14 }}>
              <div className="card-body">
                <div style={{ fontSize: 13, color: "var(--text-secondary)", lineHeight: 1.7 }}>
                  {preview.backup.reused ? "沿用已有完整备份" : "已完成旧版数据备份"}：{preview.backup.path}。
                  确认前不上传任何内容、不改动任何 Harness。确认迁移只会初始化本机资源库，分发到 Harness 仍需走分发预览。
                </div>
              </div>
            </div>

            <Section title="技能映射">
              {preview.skills.length === 0 ? (
                <div style={{ fontSize: 13, color: "var(--text-tertiary)" }}>（无）</div>
              ) : (
                <table style={{ width: "100%", borderCollapse: "collapse" }}>
                  <thead>
                    <tr>
                      <th style={thStyle}>旧目录</th>
                      <th style={thStyle}>Skill</th>
                      <th style={thStyle}>变体</th>
                      <th style={thStyle}>版本</th>
                      <th style={thStyle}>修订</th>
                    </tr>
                  </thead>
                  <tbody>
                    {preview.skills.map((skill) => (
                      <tr key={skill.legacyDir}>
                        <td style={tdStyle}>{skill.legacyDir}</td>
                        <td style={tdStyle}>{skill.skill ?? `同名待决定（组 ${skill.pendingGroup}）`}</td>
                        <td style={tdStyle}>{skill.variant === null ? "—" : skill.variant === "general" ? "通用" : skill.variant}</td>
                        <td style={tdStyle}>{skill.versionInferred ? `未标注，按 ${skill.version}` : skill.version}</td>
                        <td style={tdStyle}>
                          <span style={{ fontFamily: "monospace", fontSize: 12 }}>{skill.revision.slice(0, 19)}</span>
                          {skill.mergedWith.length > 0 && (
                            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
                              与 {skill.mergedWith.join("、")} 内容相同，合并为同一修订
                            </div>
                          )}
                          {skill.materializedLinks && skill.materializedLinks.length > 0 && (
                            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2, overflowWrap: "anywhere" }}>
                              技能内链接将复制成普通文件（旧中枢里的原链接不动）：{skill.materializedLinks.map((link) => link.path).join("、")}
                            </div>
                          )}
                          {skill.source && (
                            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
                              来源：{skill.source.sourceUrl}
                            </div>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Section>

            {preview.nameConflicts.length > 0 && (
              <Section title="同名待决定">
                {preview.nameConflicts.map((conflict) => (
                  <div key={conflict.group} style={{ borderBottom: "1px solid var(--border)", paddingBottom: 16, marginBottom: 16 }}>
                    <div style={{ fontSize: 14, fontWeight: 600, marginBottom: 8 }}>
                      组 {conflict.group}（{conflict.title}）
                    </div>
                    {conflict.members.map((member, index) => (
                      <div key={member.revision} style={{ fontSize: 13, marginBottom: 10 }}>
                        <strong>
                          [{index + 1}] {member.legacyDirs.join("、")}{member.primary ? "（锚点 · 固定为通用变体）" : ""}
                        </strong>{" "}
                        版本 {member.version}，修订 <span style={{ fontFamily: "monospace", fontSize: 12 }}>{member.revision.slice(0, 19)}</span>
                        {member.sources.map((source) => (
                          <div key={source.legacyDir} style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 3 }}>
                            路径：{source.legacyPath}；来源记录：{source.source?.sourceUrl ?? "无"}；来源更新时间：{source.sourceUpdatedAt ?? "未知"}；修改时间：{source.modifiedAt ?? "未知"}
                          </div>
                        ))}
                        {!member.primary && (
                          <div style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: 8 }}>
                            {choiceLabels.map((choice) => (
                              <label key={choice.value} style={{ display: "flex", gap: 8, alignItems: "center", fontSize: 13 }}>
                                <input
                                  type="radio"
                                  name={`conflict-${conflict.group}-${member.legacyDirs[0]}`}
                                  checked={decisions[member.legacyDirs[0]] === choice.value}
                                  disabled={confirming || completed}
                                  onChange={() => setDecisions((current) => ({ ...current, [member.legacyDirs[0]]: choice.value }))}
                                />
                                {choice.label}
                              </label>
                            ))}
                          </div>
                        )}
                      </div>
                    ))}
                    {conflict.diffs.map((diff) => (
                      <div key={diff.otherLegacyDir} style={{ marginTop: 8, fontSize: 13 }}>
                        <div style={{ fontWeight: 600 }}>与主修订的差异：{diff.otherLegacyDir}</div>
                        <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                          新增 {diff.added.length} 个{diff.added.length > 0 ? `（${diff.added.join("、")}）` : ""}；删除 {diff.removed.length} 个{diff.removed.length > 0 ? `（${diff.removed.join("、")}）` : ""}；修改 {diff.modified.length} 个
                        </div>
                        {diff.modified.map((modified) => (
                          <div key={modified.path} style={{ marginTop: 6 }}>
                            <div style={{ fontSize: 12 }}>{modified.path}：{modified.summary}</div>
                            {modified.lineDiff && (
                              <pre style={{ margin: "6px 0 0", padding: 10, borderRadius: "var(--radius-sm)", background: "var(--bg-secondary)", overflow: "auto", fontSize: 12 }}>{modified.lineDiff}</pre>
                            )}
                          </div>
                        ))}
                      </div>
                    ))}
                  </div>
                ))}
              </Section>
            )}

            <Section title="分类映射（锁定）">
              {preview.categories.length === 0 ? (
                <div style={{ fontSize: 13, color: "var(--text-tertiary)" }}>（无）</div>
              ) : (
                <table style={{ width: "100%", borderCollapse: "collapse" }}>
                  <tbody>
                    {preview.categories.map((category, index) => (
                      <tr key={index}>
                        <td style={tdStyle}>{category.legacySkill}：{category.legacyTag}</td>
                        <td style={tdStyle}>→ 分类 {category.category}（锁定）</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Section>

            <Section title="本机 Harness 标签（保留在本机，不关联分类）">
              {preview.harnessTags.length === 0 ? (
                <div style={{ fontSize: 13, color: "var(--text-tertiary)" }}>（无）</div>
              ) : (
                <table style={{ width: "100%", borderCollapse: "collapse" }}>
                  <tbody>
                    {preview.harnessTags.map((harness) => (
                      <tr key={harness.harness}>
                        <td style={tdStyle}>{harness.harness}</td>
                        <td style={tdStyle}>{harness.tags.join(", ")}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Section>

            <Section title="无法识别的项（原样保留在备份中）">
              {preview.unrecognized.length === 0 ? (
                <div style={{ fontSize: 13, color: "var(--text-tertiary)" }}>（无）</div>
              ) : (
                <table style={{ width: "100%", borderCollapse: "collapse" }}>
                  <tbody>
                    {preview.unrecognized.map((item, index) => (
                      <tr key={index}>
                        <td style={tdStyle}>{item.item}</td>
                        <td style={tdStyle}><span style={{ fontFamily: "monospace", fontSize: 12 }}>{item.path}</span></td>
                        <td style={tdStyle}>{item.reason}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Section>
          </>
        ) : null}

        {confirmError && (
          <div style={{ fontSize: 13, color: "var(--danger, #dc2626)", marginBottom: 10, whiteSpace: "pre-wrap" }}>{confirmError}</div>
        )}
        {completed && <div style={{ fontSize: 13, color: "var(--success, #16a34a)", marginBottom: 10 }}>迁移完成，正在进入正常界面…</div>}
        {preview && undecidedCount > 0 && (
          <div style={{ fontSize: 12, color: "var(--text-secondary)", marginBottom: 8, textAlign: "right" }}>
            还有 {undecidedCount} 份同名技能未选择
          </div>
        )}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 8, marginBottom: 24 }}>
          <button type="button" className="titlebar-btn" style={{ border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", padding: "8px 18px", fontSize: 13, cursor: "pointer", background: "var(--surface)", color: "var(--text)" }} onClick={handleQuit} disabled={confirming}>
            取消并退出
          </button>
          {preview && (
            <button type="button" className="btn btn-primary" onClick={() => void handleConfirm()} disabled={confirming || completed || undecidedCount > 0}>
              {confirming ? "正在确认迁移…" : "确认迁移"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
