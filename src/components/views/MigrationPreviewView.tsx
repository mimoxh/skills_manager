import { getCurrentWindow } from "@tauri-apps/api/window";
import type { MigrationPreview } from "../../types";
import { useTheme } from "../../hooks/useTheme";

interface MigrationPreviewViewProps {
  preview?: MigrationPreview;
  error?: string;
}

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

// 只读的旧版数据迁移预览：确认前不上传任何内容、不改动任何 Harness。没有确认按钮（属 #6）。
export function MigrationPreviewView({ preview, error }: MigrationPreviewViewProps) {
  useTheme();

  async function handleQuit() {
    await getCurrentWindow().close();
  }

  return (
    <div style={{ height: "100%", overflow: "auto", padding: "28px 32px" }}>
      <div style={{ maxWidth: 880, margin: "0 auto" }}>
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
                  确认前不上传任何内容、不改动任何 Harness。确认迁移将在后续版本提供。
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
                        <td style={tdStyle}>
                          {skill.versionInferred ? `未标注，按 ${skill.version}` : skill.version}
                        </td>
                        <td style={tdStyle}>
                          <span style={{ fontFamily: "monospace", fontSize: 12 }}>{skill.revision.slice(0, 19)}</span>
                          {skill.mergedWith.length > 0 && (
                            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
                              与 {skill.mergedWith.join("、")} 内容相同，合并为同一修订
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

            <Section title="分类映射（锁定）">
              {preview.categories.length === 0 ? (
                <div style={{ fontSize: 13, color: "var(--text-tertiary)" }}>（无）</div>
              ) : (
                <table style={{ width: "100%", borderCollapse: "collapse" }}>
                  <tbody>
                    {preview.categories.map((category, index) => (
                      <tr key={index}>
                        <td style={tdStyle}>
                          {category.legacySkill}：{category.legacyTag}
                        </td>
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
                        <td style={tdStyle}>
                          <span style={{ fontFamily: "monospace", fontSize: 12 }}>{item.path}</span>
                        </td>
                        <td style={tdStyle}>{item.reason}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Section>
          </>
        ) : null}

        <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 8, marginBottom: 24 }}>
          <button type="button" className="titlebar-btn" style={{ border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", padding: "8px 18px", fontSize: 13, cursor: "pointer", background: "var(--surface)", color: "var(--text)" }} onClick={handleQuit}>
            取消并退出
          </button>
        </div>
      </div>
    </div>
  );
}
