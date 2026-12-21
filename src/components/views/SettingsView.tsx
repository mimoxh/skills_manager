import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { useTheme, ThemeMode } from "../../hooks/useTheme";
import type { useUpdates } from "../../hooks/useUpdates";
import { SELF_MCP_NAME } from "../../hooks/useWorkbench";
import { THEME_OPTIONS } from "../../lib/themes";
import type { AgentProfile, McpInstallView, MigrationRollbackPlan, MigrationStatus } from "../../types";
import releaseNotes from "../../../RELEASE_NOTES.md?raw";
import { ThemeSwatch } from "../layout/ThemeSwatch";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { AiClassifySettingsPanel } from "./AiClassifySettingsPanel";
import { LibrarySyncPanel } from "./LibrarySyncPanel";
import { McpPlacement } from "./McpPlacement";

const THEME_MODES: Array<{ mode: ThemeMode; label: string }> = [
  { mode: "system", label: "跟随系统" },
  { mode: "light", label: "浅色" },
  { mode: "dark", label: "深色" },
];

export function SettingsView({ agents, theme, updates }: {
  agents: AgentProfile[];
  theme: ReturnType<typeof useTheme>;
  updates: ReturnType<typeof useUpdates>;
}) {
  return (
    <div className="hz settings">
      <header className="page-head"><h1>设置</h1></header>

      <section className="wb-section">
        <div className="wb-section-head"><h2>外观</h2></div>
        <div aria-label="明暗" className="set-row" role="group">
          <span className="set-label">明暗</span>
          {THEME_MODES.map(({ mode, label }) => (
            <button
              aria-pressed={theme.themeMode === mode}
              className="set-choice"
              key={mode}
              onClick={() => theme.setThemeMode(mode)}
              type="button"
            >
              {label}
            </button>
          ))}
        </div>
        <div aria-label="配色" className="set-row" role="group">
          <span className="set-label">配色</span>
          <div className="set-choices">
            {THEME_OPTIONS.map((option) => (
              <button
                aria-pressed={theme.palette === option.value}
                className="set-choice"
                key={option.value}
                onClick={() => theme.setPalette(option.value)}
                title={option.desc}
                type="button"
              >
                <ThemeSwatch option={option} theme={theme.resolvedTheme} />
                {option.label}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className="wb-section">
        <div className="wb-section-head"><h2>同步</h2></div>
        <LibrarySyncPanel />
      </section>

      <section className="wb-section">
        <div className="wb-section-head"><h2>AI 分类</h2></div>
        <AiClassifySettingsPanel />
      </section>

      <section className="wb-section">
        <div className="wb-section-head"><h2>高级</h2></div>
        <SelfRegistration agents={agents} />
        <MigrationRollback />
      </section>

      <section className="wb-section">
        <div className="wb-section-head"><h2>关于与更新</h2></div>
        <About updates={updates} />
      </section>
    </div>
  );
}

/** `服务=目标` 里的目标；这里只有本程序一个服务。 */
const harnessesOf = (pairs: string[]) => pairs.map((pair) => pair.slice(pair.indexOf("=") + 1));

/** 把本程序的 MCP 服务接入本机 Agent：与 MCP 页同一套「先预览再写入」。 */
function SelfRegistration({ agents }: { agents: AgentProfile[] }) {
  const [installs, setInstalls] = useState<McpInstallView[]>([]);
  const [exePath, setExePath] = useState("SkillsManager.exe");
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setInstalls(await api.listMcpInstalls());
      setError(null);
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  useEffect(() => {
    void reload();
    api.getSelfExecutablePath().then(setExePath).catch(() => undefined);
  }, [reload]);

  const claudeCommand = `claude mcp add ${SELF_MCP_NAME} -- "${exePath}" mcp`;
  const json = JSON.stringify({ mcpServers: { [SELF_MCP_NAME]: { command: exePath, args: ["mcp"] } } }, null, 2);

  return (
    <div aria-label="接入本机 Agent" role="group">
      <h3 className="set-title">接入本机 Agent</h3>
      <p className="wb-muted">接入后，Agent 可以查看并整理你的 Skills 和 MCP；高风险变更仍要在工作台由你批准。</p>
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      <McpPlacement
        agents={agents}
        confirm={(pairs, previewId, select, deselect) =>
          api.confirmSelfRegistration(harnessesOf(pairs.targets), harnessesOf(pairs.removes), previewId, select, deselect)}
        installs={installs}
        onChanged={reload}
        preview={(pairs) => api.previewSelfRegistration(harnessesOf(pairs.targets), harnessesOf(pairs.removes))}
        rows={[{ name: SELF_MCP_NAME, head: null }]}
      />
      <details className="set-details">
        <summary>手动接入与命令行</summary>
        <CopyBlock label="程序路径" text={exePath} />
        <CopyBlock label="Claude Code" text={claudeCommand} />
        <CopyBlock label="其他 Agent 的 JSON 配置" text={json} />
        <CopyBlock label="命令行用法" text={`"${exePath}" --help`} />
      </details>
    </div>
  );
}

function CopyBlock({ label, text }: { label: string; text: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setState("copied");
    } catch {
      setState("failed");
    }
    window.setTimeout(() => setState("idle"), 2000);
  }
  return (
    <div className="set-copy">
      <div className="set-copy-head">
        <span>{label}</span>
        <button aria-label={`复制${label}`} className="btn btn-secondary btn-sm" onClick={() => void copy()} type="button">
          {state === "copied" ? "已复制" : state === "failed" ? "复制失败" : "复制"}
        </button>
      </div>
      <pre>{text}</pre>
    </div>
  );
}

/** 只有从旧版迁移来的数据才有回退入口。 */
function MigrationRollback() {
  const [status, setStatus] = useState<MigrationStatus | null>(null);
  const [plan, setPlan] = useState<MigrationRollbackPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.getMigrationStatus().then(setStatus).catch((cause) => setError(String(cause)));
  }, []);

  async function open() {
    setBusy(true);
    setError(null);
    try {
      setPlan(await api.getMigrationRollbackPlan());
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      await api.requestMigrationRollback();
    } catch (cause) {
      setError(String(cause));
      setPlan(null);
      setBusy(false);
    }
  }

  const backup = status?.libraryInitialized ? status.library?.backup : null;
  if (!backup && !error) return null;
  return (
    <div className="set-block">
      <h3 className="set-title">旧版数据</h3>
      {backup && <p className="wb-muted">迁移前的备份：{backup}</p>}
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      {backup && (
        <button className="btn btn-danger btn-sm" disabled={busy} onClick={() => void open()} type="button">回退到旧版数据</button>
      )}
      {plan && (
        <ConfirmDialog
          busy={busy}
          confirmLabel="回退并重启"
          message="将用迁移前的备份恢复旧版数据和旧中枢；新版资源库会移到回退存档并标记为未初始化。回退不会改动 Harness。应用将重启。"
          onClose={() => setPlan(null)}
          onConfirm={() => void confirm()}
          title="回退到旧版数据"
        >
          <RollbackLeftBehind plan={plan} />
        </ConfirmDialog>
      )}
    </div>
  );
}

/** 回退前列出仍留在 Harness 的新版安装与 MCP 写入，提醒先卸载。 */
function RollbackLeftBehind({ plan }: { plan: MigrationRollbackPlan }) {
  if (plan.harnessInstalls.length + plan.mcpWrites.length + plan.unreadableRecords.length === 0) return null;
  return (
    <div className="set-left-behind">
      <strong>以下内容由新版装到 Harness，建议取消后先卸载；回退后安装记录会随资源库移走，只能手动清理。</strong>
      <ul>
        {plan.harnessInstalls.map((install) => (
          <li key={`${install.skill}@${install.path}`}>
            技能 {install.skill} → {install.targetName}（{install.path}）{install.linked ? "，链接安装，回退后失效" : ""}
          </li>
        ))}
        {plan.mcpWrites.map((write) => (
          <li key={`${write.server}@${write.target}`}>MCP {write.server} → {write.target}（{write.configPath}）</li>
        ))}
        {plan.unreadableRecords.map((record) => (
          <li key={record}>无法读取 {record}；可能还有未列出的安装，请自行检查各 Harness</li>
        ))}
      </ul>
    </div>
  );
}

/** macOS 只提供发布页跳转；其他平台在程序内下载，校验 SHA-256 后替换。 */
const IS_MAC = navigator.userAgent.includes("Macintosh");

function About({ updates }: { updates: ReturnType<typeof useUpdates> }) {
  const [confirming, setConfirming] = useState(false);
  const { appUpdate: info, appUpdateChecking: checking, appUpdateInstalling: installing, appUpdateInstalled: installed } = updates;
  const canInstall = !IS_MAC && Boolean(info?.canAutoInstall);

  return (
    <div>
      <div className="set-row">
        <strong>Skills Manager v{__APP_VERSION__}</strong>
        {info && !info.hasUpdate && <span className="wb-tag">已是最新</span>}
        {info?.hasUpdate && <span className="wb-tag warning">有新版本 v{info.latestVersion}</span>}
        <div className="page-head-space" />
        <button className="btn btn-secondary btn-sm" disabled={checking || installing} onClick={() => void updates.checkAppUpdate(false)} type="button">
          {checking ? "检查中…" : "检查更新"}
        </button>
        <button className="btn btn-secondary btn-sm" onClick={() => void updates.openReleasePage()} type="button">打开发布页</button>
      </div>
      {info?.hasUpdate && !installed && (
        <div className="set-update">
          {info.releaseNotes && (
            <details className="set-details">
              <summary>新版本说明</summary>
              <Notes text={info.releaseNotes} />
            </details>
          )}
          {info.message && !IS_MAC && <p className="wb-muted">{info.message}</p>}
          {IS_MAC && <p className="wb-muted">请从发布页下载新版本并手动替换。</p>}
          {canInstall && (
            <button className="btn btn-primary btn-sm" disabled={installing} onClick={() => setConfirming(true)} type="button">
              {installing ? "下载中…" : "下载并安装"}
            </button>
          )}
        </div>
      )}
      {installed && (
        <div className="set-row">
          <div className="wb-note success" role="status">{installed.message}</div>
          <button className="btn btn-primary btn-sm" onClick={() => void updates.restartApp()} type="button">立即重启</button>
        </div>
      )}
      <details className="set-details">
        <summary>版本说明</summary>
        <Notes label="版本说明" text={releaseNotes} />
      </details>
      {confirming && (
        <ConfirmDialog
          busy={installing}
          confirmLabel="下载并安装"
          message={`将下载 v${info?.latestVersion ?? ""}，SHA-256 校验通过后替换当前程序；校验不通过不会安装。完成后需要重启。`}
          onClose={() => setConfirming(false)}
          onConfirm={() => {
            setConfirming(false);
            void updates.installAppUpdate();
          }}
          title="安装新版本"
        />
      )}
    </div>
  );
}

/** 版本说明只用到标题和列表，按行显示即可。 */
function Notes({ text, label }: { text: string; label?: string }) {
  return (
    <div aria-label={label} className="set-notes" role={label ? "region" : undefined}>
      {text.split(/\r?\n/).filter((line) => line.trim()).map((line, index) => {
        const plain = line.replace(/^\s*(#+|-)\s+/, "").replace(/\*\*|`/g, "");
        if (/^#+\s/.test(line)) return <h4 key={index}>{plain}</h4>;
        return <p className={/^\s*-\s/.test(line) ? "item" : undefined} key={index}>{plain}</p>;
      })}
    </div>
  );
}
