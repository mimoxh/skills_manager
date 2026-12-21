import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { LibraryListing } from "../../types";
import { LibrarySkillsPanel } from "./LibrarySkillsPanel";

export function SkillsView({ initialTool }: { initialTool?: "add" | "ai" | "edits" | null }) {
  const [listing, setListing] = useState<LibraryListing | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setListing(await api.listLibrarySkills());
      setError(null);
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  if (error) return <div className="library-error" role="alert">资源库读取失败：{error}</div>;
  if (!listing) return <div className="library-empty">正在读取资源库…</div>;
  return <LibrarySkillsPanel initialTool={initialTool} listing={listing} onImported={reload} />;
}
