import { briefName } from "../ui/toolIcon";

export interface FlowRow {
  id: string;
  name: string;
  count: number;
  waiting: number;
  /** 其中资源库里没有的。 */
  unmanaged: number;
  /** 其中没有登记、不由资源库管理的。 */
  loose: number;
  broken: boolean;
  /** 还没读到安装记录，数量未知。 */
  loading: boolean;
}

const LIMIT = 9;

/** 名称太长会压到右边的数字。 */
export function clientName(name: string): string {
  const brief = briefName(name);
  const width = [...brief].reduce((sum, char) => sum + (char.charCodeAt(0) > 255 ? 2 : 1), 0);
  if (width <= LIMIT * 2) return brief;
  let used = 0;
  return `${[...brief].filter((char) => (used += char.charCodeAt(0) > 255 ? 2 : 1) <= LIMIT * 2 - 2).join("")}…`;
}

export function layoutFlow(rows: FlowRow[], rowHeight: number) {
  // 装得多时按比例收窄，中间的方块不超过图的高度。
  const height = Math.max(rows.length * rowHeight + 4, 76);
  const sum = rows.reduce((total, row) => total + row.count, 0);
  const unit = Math.min(0.92, (height - 24 - rows.length) / Math.max(sum, 1));
  const total = Math.max(rows.reduce((value, row) => value + row.count * unit + 1, 0), 26);
  const middle = height / 2;
  let top = middle - total / 2;
  const curve = (a: number, b: number) => `M42 ${a.toFixed(1)}C100 ${a.toFixed(1)} 92 ${b.toFixed(1)} 142 ${b.toFixed(1)}`;
  const lines = rows.map((row, index) => {
    const size = row.count * unit;
    const from = top + size / 2;
    const y = 17 + index * rowHeight;
    const waitWidth = Math.max(row.waiting * unit, 1.6);
    const shift = size / 2 - waitWidth / 2;
    top += size + 1;
    return { row, y, path: curve(from, y), waitPath: curve(from + shift, y + shift), width: Math.max(size, 1), waitWidth };
  });
  return { height, middle, hub: { y: middle - total / 2 - 7, height: total + 14 }, lines };
}
