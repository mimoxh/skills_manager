import { Suspense, lazy, useEffect, useState } from "react";
import { TooltipProvider } from "./components/ui/tooltip";
import { Toast } from "./components/ui/Toast";
import { Titlebar } from "./components/layout/Titlebar";
import { Sidebar } from "./components/layout/Sidebar";
import { McpView } from "./components/views/McpView";
import { SettingsView } from "./components/views/SettingsView";
import { useAppState } from "./hooks/useAppState";
import { useTheme } from "./hooks/useTheme";
import { installRipple } from "./lib/ripple";

const SkillsView = lazy(() => import("./components/views/SkillsView").then((m) => ({ default: m.SkillsView })));
const WorkbenchView = lazy(() => import("./components/views/WorkbenchView").then((m) => ({ default: m.WorkbenchView })));
const AgentsView = lazy(() => import("./components/views/AgentsView").then((m) => ({ default: m.AgentsView })));

export type View = "workbench" | "skills" | "agents" | "mcp" | "settings";
/** 从工作台跳到某一页时要直接打开的部分。 */
export type Panel = "add" | "ai" | "edits" | "sync";
export type Navigate = (view: View, panel?: Panel) => void;

function ViewLoading() {
  return (
    <div style={{ display: "flex", height: "100%", alignItems: "center", justifyContent: "center" }}>
      <div style={{ fontSize: 14, color: "var(--text-tertiary)" }}>加载中...</div>
    </div>
  );
}

export default function App() {
  const [view, setView] = useState<View>("workbench");
  const [intent, setIntent] = useState<{ panel: Panel } | null>(null);

  const state = useAppState();
  const theme = useTheme();

  useEffect(() => installRipple(), []);

  const navigateTo: Navigate = (next, panel) => {
    setView(next);
    setIntent(panel ? { panel } : null);
  };

  function renderView() {
    switch (view) {
      case "skills":
        return (
          <Suspense fallback={<ViewLoading />}>
            <SkillsView initialTool={intent?.panel === "sync" ? null : intent?.panel} key={intent?.panel ?? "list"} />
          </Suspense>
        );
      case "agents":
        return (
          <Suspense fallback={<ViewLoading />}>
            <AgentsView
              agents={state.agents}
              skills={state.skills}
              presets={state.harnessPresets}
              onAddPreset={state.addPreset}
              busy={state.busy}
              onSave={state.saveAgent}
              onDelete={state.deleteAgent}
              onRepairCowork={state.repairClaudeCoworkManifest}
              onRefresh={state.refreshAll}
            />
          </Suspense>
        );
      case "mcp":
        return <McpView agents={state.agents} />;
      case "settings":
        return <SettingsView agents={state.agents} theme={theme} updates={state.updates} />;
      default:
        return (
          <Suspense fallback={<ViewLoading />}>
            <WorkbenchView agents={state.agents} presets={state.harnessPresets} onNavigate={navigateTo} onChanged={state.refreshAll} />
          </Suspense>
        );
    }
  }

  return (
    <TooltipProvider>
      <div className="app">
        <Sidebar
          view={view}
          onNavigate={navigateTo}
        />
        <div className="main">
          <Titlebar />
          <div className="content">
            {state.isInitialLoading ? (
              <div style={{ display: "flex", height: "100%", alignItems: "center", justifyContent: "center" }}>
                <div style={{ fontSize: 14, color: "var(--text-tertiary)" }}>正在加载...</div>
              </div>
            ) : (
              renderView()
            )}
          </div>
        </div>
      </div>

      <Toast message={state.toast} onDismiss={state.dismissToast} />
    </TooltipProvider>
  );
}
