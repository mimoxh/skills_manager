import { Suspense, lazy, useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Inbox, Moon, Sun } from "lucide-react";
import { api } from "./api";
import { ChangeCenter } from "./components/changes/ChangeCenter";
import { CommandPalette } from "./components/layout/CommandPalette";
import { Brand, SearchButton, Sidebar } from "./components/layout/Sidebar";
import { TopBar } from "./components/layout/TopBar";
import { CategoriesDialog } from "./components/skills/CategoriesDialog";
import { Count, Icon, IconButton, Note } from "./components/ui/kit";
import { Loading } from "./components/ui/Loading";
import { Toasts } from "./components/ui/Toasts";
import { WorkbenchView } from "./components/workbench/WorkbenchView";
import { useAppState } from "./hooks/useAppState";
import type { Theme } from "./hooks/useTheme";
import { useToasts } from "./hooks/useToasts";
import { useUpdates } from "./hooks/useUpdates";
import { useWorkbench } from "./hooks/useWorkbench";
import { railShortcut, toggledRail } from "./lib/appearance";
import { isParked } from "./lib/changes";
import { errorText } from "./lib/text";
import { pendingRequests } from "./lib/todos";
import { ShellContext, useShell, type DrawerTab, type Flash, type Shell, type SkillsPlace, type View } from "./shell";

const SkillsView = lazy(() => import("./components/skills/SkillsView").then((m) => ({ default: m.SkillsView })));
const McpView = lazy(() => import("./components/mcp/McpView").then((m) => ({ default: m.McpView })));
const HarnessView = lazy(() => import("./components/harness/HarnessView").then((m) => ({ default: m.HarnessView })));
const SettingsView = lazy(() => import("./components/settings/SettingsView").then((m) => ({ default: m.SettingsView })));

const PAGES: Record<View, () => ReactNode> = {
  workbench: () => <WorkbenchView />,
  skills: () => <SkillsView />,
  mcp: () => <McpView />,
  agents: () => <HarnessView />,
  settings: () => <SettingsView />,
};

export default function App({ theme, notice }: { theme: Theme; notice?: string }) {
  const { toasts, show: toast, dismiss } = useToasts();
  const state = useAppState(toast);
  const wb = useWorkbench();
  const updates = useUpdates({ showToast: toast });
  const [view, setView] = useState<View>("workbench");
  const [skills, setSkillsState] = useState<SkillsPlace>({ filter: { kind: "all" }, skill: null, task: null, draft: null });
  const [flash, setFlash] = useState<Flash | null>(null);
  const [drawer, setDrawer] = useState<DrawerTab | null>(null);
  const [palette, setPalette] = useState(false);
  const [categories, setCategories] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const { refresh } = state;
  const { reload, reloadCategories } = wb;

  const refreshAll = useCallback(async () => {
    await Promise.all([refresh(), reload()]);
  }, [refresh, reload]);

  const refreshCategories = useCallback(async () => {
    try {
      await reloadCategories();
      return true;
    } catch (error) {
      toast(`已保存，但界面没能刷新：${errorText(error)}`, { bad: true });
      return false;
    }
  }, [reloadCategories, toast]);

  const setSkills = useCallback<Shell["setSkills"]>((update) =>
    setSkillsState((current) => ({ ...current, ...(typeof update === "function" ? update(current) : update) })), []);

  const go = useCallback((next: View, target?: string) => {
    if (next !== "skills") setSkillsState((current) => ({ ...current, task: null, skill: null }));
    setView(next);
    setDrawer(null);
    setFlash(target ? { id: target } : null);
  }, []);

  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), 1500);
    return () => window.clearTimeout(timer);
  }, [flash]);

  const attempt = useCallback<Shell["attempt"]>(async (task, done) => {
    try {
      await task();
      if (done) toast(done);
      return true;
    } catch (error) {
      toast(errorText(error), { bad: true });
      return false;
    }
  }, [toast]);

  const runSync = useCallback(async () => {
    setSyncing(true);
    await attempt(async () => {
      const report = await api.runLibrarySync();
      const held = report.blocked.length + (report.mcpBlocked?.length ?? 0);
      const moved = [report.uploaded.length && `上传 ${report.uploaded.length} 项`, report.downloaded.length && `下载 ${report.downloaded.length} 项`].filter(Boolean).join("，");
      toast(`已同步${moved ? `：${moved}` : "，没有新的改动"}${held ? `；另有 ${held} 处疑似敏感内容，先拦下了` : ""}`, { bad: held > 0 });
    });
    await reload();
    setSyncing(false);
  }, [attempt, reload, toast]);

  const toggleRail = useCallback(() => {
    theme.setRail(toggledRail(theme.rail));
  }, [theme]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const key = event.key.toLowerCase();
      if (key === "b") {
        const editing = event.target instanceof Element && event.target.closest('input, textarea, select, [contenteditable="true"]') !== null;
        const action = railShortcut(event, editing);
        if (!action) return;
        event.preventDefault();
        if (action === "toggle") toggleRail();
        return;
      }
      if (event.isComposing || event.altKey || event.shiftKey || !(event.ctrlKey || event.metaKey)) return;
      if (key !== "k") return;
      event.preventDefault();
      setPalette((open) => (open ? false : !document.querySelector(".sm-dialog")));
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [toggleRail]);

  const shell = useMemo<Shell>(() => ({
    state, wb, theme, updates, toast, view, go, flash, skills, setSkills, refreshAll, refreshCategories, attempt,
    openSkill(name) {
      go("skills");
      setSkills({ skill: name, task: null, filter: { kind: "all" } });
    },
    openTask(task) {
      go("skills");
      setSkills({ task });
    },
    openDrawer: setDrawer,
    manageCategories: () => setCategories(true),
    sync: { busy: syncing, run: runSync },
  }), [state, wb, theme, updates, toast, view, go, flash, skills, setSkills, refreshAll, refreshCategories, attempt, syncing, runSync]);

  return (
    <ShellContext.Provider value={shell}>
      <div className="sm-app" data-background={theme.background} data-rail={theme.rail} data-hue={theme.hue} data-theme={theme.resolved}>
        <TopBar title={<Brand />}>
          <SearchButton onSearch={() => setPalette(true)} />
          <BarActions />
        </TopBar>
        <Sidebar />
        <main className="sm-sheet">
          {notice && <div className="sm-banner"><Note>{notice}</Note></div>}
          {state.isInitialLoading ? <Loading /> : <Suspense fallback={<Loading />}>{PAGES[view]()}</Suspense>}
        </main>
        {drawer && <ChangeCenter onClose={() => setDrawer(null)} onTab={setDrawer} tab={drawer} />}
        {categories && <CategoriesDialog onClose={() => setCategories(false)} />}
        {palette && <CommandPalette onClose={() => setPalette(false)} />}
        <Toasts onDismiss={dismiss} toasts={toasts} />
      </div>
    </ShellContext.Provider>
  );
}

function BarActions() {
  const { wb, theme, openDrawer } = useShell();
  const pending = pendingRequests(wb.data).length;
  const total = pending + wb.data.conflicts.length + wb.changes.filter((change) => !isParked(change)).length;
  const dark = theme.resolved === "dark";
  return (
    <>
      <button
        aria-label={`变更中心，${pending ? `${pending} 项待批准，` : ""}共 ${total} 项`}
        className="sm-btn sm-b-bare sm-sm"
        onClick={() => openDrawer(pending ? "approve" : "change")}
        type="button"
      >
        <Icon icon={Inbox} />
        <span>变更中心</span>
        {total > 0 && <Count amber={pending > 0} value={pending || total} />}
      </button>
      <IconButton icon={dark ? Sun : Moon} label={dark ? "切换到浅色" : "切换到深色"} onClick={() => theme.setMode(dark ? "light" : "dark")} />
    </>
  );
}
