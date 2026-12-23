import { StrictMode, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { api } from "./api";
import App from "./App";
import { MigrationPreviewView } from "./components/migration/MigrationPreviewView";
import { Loading } from "./components/ui/Loading";
import { useTheme } from "./hooks/useTheme";
import { errorText } from "./lib/text";
import type { MigrationStartup } from "./types";
import "./styles/index.css";

type Startup = { phase: "pending" } | { phase: "error"; error: string } | { phase: "done"; startup: MigrationStartup };

/** 启动分流：先查迁移预览；需要迁移或出错时只显示预览页，不加载 App，也不读取其他数据。 */
function Root() {
  const theme = useTheme();
  const [state, setState] = useState<Startup>({ phase: "pending" });

  useEffect(() => {
    let current = true;
    api.getMigrationPreview()
      .then((startup) => current && setState({ phase: "done", startup }))
      .catch((error) => current && setState({ phase: "error", error: errorText(error) }));
    return () => {
      current = false;
    };
  }, []);

  if (state.phase === "done" && state.startup.status === "notNeeded") return <App notice={state.startup.notice} theme={theme} />;
  return (
    <div className="sm-app sm-solo" data-hue={theme.hue} data-theme={theme.resolved}>
      {state.phase === "pending" && <Loading text="正在检查旧版数据…" />}
      {state.phase === "error" && <MigrationPreviewView error={state.error} />}
      {state.phase === "done" && state.startup.status === "ready" && <MigrationPreviewView notice={state.startup.notice} preview={state.startup.preview} />}
    </div>
  );
}

createRoot(document.getElementById("root") as HTMLElement).render(<StrictMode><Root /></StrictMode>);
