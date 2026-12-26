import { clientName, layoutFlow, type FlowRow } from "./flow";
import { cx } from "../../lib/utils";

const WIDTH = 284;
const ROW = 31;

const countText = (row: FlowRow) =>
  row.broken ? "读取失败" : row.loading ? "正在读取" : [`${row.count} 个 Skill`, row.unmanaged && `其中 ${row.unmanaged} 个未接管`, row.loose && `${row.loose} 个没有登记`].filter(Boolean).join("，");

/** 资源库装到了哪里：线越粗装的 Skill 越多，琥珀色是待更新或待安装。点工具跳到它的卡片。 */
export function FlowMap({ total, rows, onOpen }: { total: number; rows: FlowRow[]; onOpen: (id: string) => void }) {
  const { height, middle, hub, lines } = layoutFlow(rows, ROW);
  return (
    <svg aria-label="每个工具装了多少 Skill" className="sm-flow" role="group" viewBox={`0 0 ${WIDTH} ${height}`}>
      {lines.map(({ row, path, waitPath, width, waitWidth, y }) => (
        <g
          aria-label={`${row.name}，${countText(row)}`}
          key={row.id}
          onClick={() => onOpen(row.id)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            onOpen(row.id);
          }}
          role="button"
          tabIndex={0}
        >
          <title>{`${row.name}：${countText(row)}`}</title>
          <rect height={ROW} width={WIDTH - 42} x="42" y={y - ROW / 2} />
          {row.broken ? <path className="sm-f-bad" d={path} strokeWidth="1.6" /> : <path d={path} strokeWidth={width} />}
          {!row.broken && row.waiting > 0 && <path className="sm-f-wait" d={waitPath} strokeWidth={waitWidth} />}
          <text x="152" y={y}>{clientName(row.name)}</text>
          <text className={cx("sm-f-n", row.broken && "sm-f-err")} x={WIDTH} y={y}>{row.broken ? "读取失败" : row.loading ? "…" : row.count}</text>
        </g>
      ))}
      <rect className="sm-f-hub" height={hub.height} rx="11" width="44" x="0" y={hub.y} />
      <text className="sm-f-lib" x="22" y={middle}>{total}</text>
    </svg>
  );
}
