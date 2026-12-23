import { useMemo } from "react";
import { useShell } from "../../shell";

/** 修订号对应的版本号；资源库里已经没有的修订返回空。 */
export function useVersionOf(): (revision?: string) => string | undefined {
  const { wb } = useShell();
  const map = useMemo(() => {
    const found = new Map<string, string>();
    for (const skill of wb.data.library?.skills ?? [])
      for (const variant of skill.variants)
        for (const version of variant.versions) for (const revision of version.revisions) found.set(revision.revision, version.version);
    return found;
  }, [wb.data.library]);
  return (revision) => (revision ? map.get(revision) : undefined);
}
