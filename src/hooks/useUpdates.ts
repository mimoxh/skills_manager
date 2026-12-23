import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { ShowToast } from "./useToasts";
import { hasTauriRuntime } from "../lib/env";
import type { AppUpdateInfo, AppUpdateInstallResult } from "../types";

interface Props {
  showToast: ShowToast;
}

export function useUpdates({ showToast }: Props) {
  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);
  const [appUpdateChecking, setAppUpdateChecking] = useState(false);
  const [appUpdateInstalling, setAppUpdateInstalling] = useState(false);
  const [appUpdateInstalled, setAppUpdateInstalled] = useState<AppUpdateInstallResult | null>(null);
  const startupCheckedRef = useRef(false);

  const checkAppUpdate = useCallback(async (silent = false) => {
    setAppUpdateChecking(true);
    try {
      const info = await api.checkAppUpdate();
      setAppUpdate(info);
      if (info.hasUpdate) {
        showToast(`发现新版本 v${info.latestVersion}，可在设置页更新。`);
      } else if (!silent) {
        showToast(info.message ?? "当前已是最新版本。");
      }
    } catch (error) {
      if (!silent) showToast(`检查程序更新失败：${String(error)}`, { bad: true });
    } finally {
      setAppUpdateChecking(false);
    }
  }, [showToast]);

  async function installAppUpdate() {
    setAppUpdateInstalling(true);
    try {
      const result = await api.installAppUpdate();
      setAppUpdateInstalled(result);
      showToast(result.message);
    } catch (error) {
      showToast(`安装更新失败：${String(error)}`, { bad: true });
    } finally {
      setAppUpdateInstalling(false);
    }
  }

  async function openReleasePage() {
    try {
      await api.openReleasePage();
    } catch (error) {
      showToast(String(error), { bad: true });
    }
  }

  async function restartApp() {
    try {
      await api.restartApp();
    } catch (error) {
      showToast(`重启失败，请手动重新打开程序：${String(error)}`, { bad: true });
    }
  }

  // 启动后静默检查一次程序更新；失败不打扰用户
  useEffect(() => {
    if (startupCheckedRef.current || !hasTauriRuntime()) return;
    const timer = window.setTimeout(() => {
      startupCheckedRef.current = true;
      void checkAppUpdate(true);
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [checkAppUpdate]);

  return {
    appUpdate,
    appUpdateChecking,
    appUpdateInstalling,
    appUpdateInstalled,
    checkAppUpdate,
    installAppUpdate,
    restartApp,
    openReleasePage,
  };
}

export type Updates = ReturnType<typeof useUpdates>;
