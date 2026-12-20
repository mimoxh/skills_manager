import { useEffect, useState } from "react";
import { api } from "../../api";
import type { InstallListing, LibraryVariantEntry } from "../../types";
import { DistributionPreviewPanel } from "./DistributionPreviewPanel";
import { InstallVersionsPanel } from "./InstallVersionsPanel";

export function LibraryInstallPanel({
  skillName,
  variants,
}: {
  skillName: string;
  variants: LibraryVariantEntry[];
}) {
  const [listing, setListing] = useState<InstallListing | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function refresh() {
    setLoading(true);
    try {
      setError(null);
      setListing(await api.listLibraryInstalls(skillName));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void refresh();
    // 切换 Skill 时重新读取本机 Harness 与安装记录。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [skillName]);

  return (
    <section className="library-install-panel">
      <div className="library-install-header">
        <div className="card-title">安装到本机</div>
        {loading && <span className="library-muted">读取中…</span>}
      </div>
      {error && <div className="library-error">{error}</div>}
      <DistributionPreviewPanel
        listing={listing}
        loading={loading}
        onRecordsChanged={refresh}
        skillName={skillName}
        variants={variants}
      />
      <InstallVersionsPanel
        listing={listing}
        onRecordsChanged={refresh}
        skillName={skillName}
        variants={variants}
      />
    </section>
  );
}
