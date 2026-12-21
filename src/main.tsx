import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { MigrationPreviewView } from "./components/views/MigrationPreviewView";
import { api } from "./api";
import type { MigrationStartup } from "./types";
import "./index.css";
import "./themes.css";
import "./neutral.css";

type StartupState =
  | { phase: "pending" }
  | { phase: "notNeeded"; notice?: string }
  | { phase: "ready"; startup: Extract<MigrationStartup, { status: "ready" }> }
  | { phase: "error"; error: string };

// 启动分流：先查迁移预览；ready/出错时只渲染只读预览（绝不渲染 App、绝不调 get_initial_data）。
function Root() {
  const [state, setState] = React.useState<StartupState>({ phase: "pending" });

  React.useEffect(() => {
    let cancelled = false;
    api
      .getMigrationPreview()
      .then((startup) => {
        if (cancelled) return;
        if (startup.status === "ready") {
          setState({ phase: "ready", startup });
        } else {
          setState({ phase: "notNeeded", notice: startup.notice });
        }
      })
      .catch((error) => {
        if (!cancelled) {
          setState({ phase: "error", error: String(error) });
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (state.phase === "pending") {
    return (
      <div style={{ display: "flex", height: "100vh", alignItems: "center", justifyContent: "center" }}>
        <div style={{ fontSize: 14, color: "var(--text-tertiary)" }}>正在检查旧版数据…</div>
      </div>
    );
  }
  if (state.phase === "error") {
    return <MigrationPreviewView error={state.error} />;
  }
  if (state.phase === "ready") {
    return <MigrationPreviewView preview={state.startup.preview} notice={state.startup.notice} />;
  }
  return (
    <>
      {state.phase === "notNeeded" && state.notice && (
        <div style={{ padding: "10px 16px", fontSize: 13, color: "var(--warning, var(--text))", background: "var(--surface)", borderBottom: "1px solid var(--border)", whiteSpace: "pre-wrap" }}>
          {state.notice}
        </div>
      )}
      <App />
    </>
  );
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
