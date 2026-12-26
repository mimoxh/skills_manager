import { dependencyText } from "../../../lib/text";
import type { DependencyDir } from "../../../types";

/** 大依赖目录只是提示：勾了就整份带入，本程序不会删减。 */
export function DependencyNote({ again, list }: { again: string; list?: DependencyDir[] }) {
  const text = dependencyText(list);
  if (!text) return null;
  return <span className="sm-block sm-t-amber sm-brk">{text}。勾选就会一起收进资源库，以后核对和同步都要读一遍；不想带入，先自己去掉再{again}。</span>;
}
