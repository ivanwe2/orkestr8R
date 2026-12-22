import "./PlanGraph.css";
import { Pill } from "./kit";
import type { OrderNode, OrderStatus } from "./types";

export const NODE_W = 168;
export const NODE_H = 60;
const COL_GAP = 48;
const ROW_GAP = 24;
const PAD = 16;

export interface LayoutNode {
  id: string;
  column: number;
  row: number;
}

export interface LayoutEdge {
  from: string;
  to: string;
}

export interface Layout {
  nodes: LayoutNode[];
  edges: LayoutEdge[];
  columns: number;
  rows: number;
}

export function layout(orders: OrderNode[]): Layout {
  const byId = new Map<string, OrderNode>();
  for (const order of orders) {
    if (!byId.has(order.id)) byId.set(order.id, order);
  }

  // Present, non-self needs, de-duplicated, in the order given.
  const presentNeeds = (order: OrderNode): string[] => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const need of order.needs) {
      if (need === order.id || !byId.has(need) || seen.has(need)) continue;
      seen.add(need);
      out.push(need);
    }
    return out;
  };

  // Column: longest chain of needs. A back edge into a node already on the
  // stack is a cycle; ignore it (count -1) so a cycle cannot hang this.
  const state = new Map<string, 1 | 2>(); // 1 = visiting, 2 = done
  const columnOf = new Map<string, number>();
  const column = (id: string): number => {
    const done = columnOf.get(id);
    if (done !== undefined) return done;
    if (state.get(id) === 1) return -1;
    state.set(id, 1);
    let col = 0;
    for (const need of presentNeeds(byId.get(id)!)) {
      const c = column(need);
      if (c >= 0) col = Math.max(col, c + 1);
    }
    state.set(id, 2);
    columnOf.set(id, col);
    return col;
  };
  for (const order of orders) column(order.id);

  // Rows: handed out from the top in each column, in the plan's order.
  const rowOf = new Map<string, number>();
  const nextRow = new Map<number, number>();
  for (const order of orders) {
    const col = columnOf.get(order.id)!;
    const row = nextRow.get(col) ?? 0;
    nextRow.set(col, row + 1);
    rowOf.set(order.id, row);
  }

  // One sort per column, left to right, by the average row of what its
  // orders need (already sorted for earlier columns), so arrows cross less.
  // Stable, so ties keep the plan order; no needs keeps the current row.
  const columns = orders.length === 0 ? 0 : Math.max(...columnOf.values()) + 1;
  for (let col = 0; col < columns; col++) {
    const inColumn = orders.filter((o) => columnOf.get(o.id) === col);
    const keyed = inColumn.map((order) => {
      const needs = presentNeeds(order);
      const key =
        needs.length === 0
          ? rowOf.get(order.id)!
          : needs.reduce((sum, need) => sum + rowOf.get(need)!, 0) / needs.length;
      return { order, key };
    });
    keyed.sort((a, b) => a.key - b.key);
    keyed.forEach(({ order }, i) => rowOf.set(order.id, i));
  }

  const nodes: LayoutNode[] = orders.map((order) => ({
    id: order.id,
    column: columnOf.get(order.id)!,
    row: rowOf.get(order.id)!,
  }));
  const rows = orders.length === 0 ? 0 : Math.max(...nextRow.values());

  // Edges: from the needed order to the one that needs it, minus any edge a
  // longer path already implies (a needs b and c, b needs c: no c -> a).
  const dependents = new Map<string, string[]>();
  for (const order of orders) {
    for (const need of presentNeeds(order)) {
      const list = dependents.get(need) ?? [];
      if (!list.includes(order.id)) list.push(order.id);
      dependents.set(need, list);
    }
  }
  const reaches = (from: string, target: string): boolean => {
    const seen = new Set<string>([from]);
    const stack = [from];
    while (stack.length > 0) {
      const cur = stack.pop()!;
      for (const next of dependents.get(cur) ?? []) {
        if (next === target) return true;
        if (!seen.has(next)) {
          seen.add(next);
          stack.push(next);
        }
      }
    }
    return false;
  };

  const edges: LayoutEdge[] = [];
  for (const order of orders) {
    const needs = presentNeeds(order);
    for (const need of needs) {
      const implied = needs.some((other) => other !== need && reaches(need, other));
      if (!implied) edges.push({ from: need, to: order.id });
    }
  }

  return { nodes, edges, columns, rows };
}

function nodeClass(status: OrderStatus): string {
  switch (status) {
    case "merged":
      return "plan-graph-node--merged";
    case "running":
    case "merging":
    case "verifying":
      return "plan-graph-node--active";
    case "held":
    case "waiting":
      return "plan-graph-node--accent";
    case "dropped":
      return "plan-graph-node--dropped";
    default:
      return "plan-graph-node--default";
  }
}

function accessibleName(order: OrderNode): string {
  const parts = [order.id, order.status];
  if (order.needs.length > 0) parts.push(`needs ${order.needs.join(", ")}`);
  return parts.join(", ");
}

export function PlanGraph({
  orders,
  selected,
  onSelect,
}: {
  orders: OrderNode[];
  selected: string | null;
  onSelect: (id: string) => void;
}) {
  const { nodes, edges, columns, rows } = layout(orders);
  const byId = new Map(orders.map((o) => [o.id, o]));
  const pos = new Map(nodes.map((n) => [n.id, n]));
  const xOf = (n: LayoutNode) => PAD + n.column * (NODE_W + COL_GAP);
  const yOf = (n: LayoutNode) => PAD + n.row * (NODE_H + ROW_GAP);
  const width = columns === 0 ? 0 : PAD * 2 + columns * NODE_W + (columns - 1) * COL_GAP;
  const height = rows === 0 ? 0 : PAD * 2 + rows * NODE_H + (rows - 1) * ROW_GAP;

  return (
    <div className="plan-graph">
      <div className="plan-graph-canvas" style={{ width, height }}>
        <svg className="plan-graph-wires" width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
          {edges.map((edge) => {
            const from = pos.get(edge.from);
            const to = pos.get(edge.to);
            if (!from || !to) return null;
            const x1 = xOf(from) + NODE_W;
            const y1 = yOf(from) + NODE_H / 2;
            const x2 = xOf(to);
            const y2 = yOf(to) + NODE_H / 2;
            const dx = Math.max(24, Math.abs(x2 - x1) / 2);
            const merged = byId.get(edge.from)?.status === "merged";
            const cls = merged ? "plan-graph-edge--merged" : "plan-graph-edge";
            return (
              <g key={`${edge.from}->${edge.to}`} className={cls}>
                <path d={`M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`} fill="none" />
                <polygon points={`${x2},${y2} ${x2 - 8},${y2 - 4} ${x2 - 8},${y2 + 4}`} />
              </g>
            );
          })}
        </svg>
        {orders.map((order) => {
          const node = pos.get(order.id)!;
          const isSelected = selected === order.id;
          return (
            <button
              key={order.id}
              type="button"
              className={`plan-graph-node ${nodeClass(order.status)}${isSelected ? " plan-graph-node--selected" : ""}`}
              style={{ left: xOf(node), top: yOf(node), width: NODE_W, height: NODE_H }}
              aria-label={accessibleName(order)}
              aria-pressed={isSelected}
              onClick={() => onSelect(order.id)}
            >
              <span className="plan-graph-node-top">
                <span className="plan-graph-node-id">{order.id}</span>
                {order.recovered > 0 && (
                  <span className="plan-graph-node-recovered">recovered {order.recovered}x</span>
                )}
              </span>
              <span className="plan-graph-node-meta">
                <Pill status={order.status} />
                {order.job !== null && <span className="plan-graph-node-job">job {order.job}</span>}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
