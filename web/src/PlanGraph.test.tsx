import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PlanGraph, layout } from "./PlanGraph";
import { planDetail } from "./sample";
import type { OrderNode, OrderStatus } from "./types";

function order(id: string, needs: string[] = [], status: OrderStatus = "pending"): OrderNode {
  return {
    id,
    goal: `Goal for ${id}`,
    needs,
    status,
    job: null,
    role: null,
    reason: null,
    detail: null,
    recovered: 0,
    refused_writes: [],
  };
}

function byId(result: ReturnType<typeof layout>) {
  return new Map(result.nodes.map((n) => [n.id, n]));
}

describe("layout", () => {
  test("a chain goes one column per order", () => {
    const result = layout([order("a"), order("b", ["a"]), order("c", ["b"])]);
    const nodes = byId(result);
    expect(nodes.get("a")).toEqual({ id: "a", column: 0, row: 0 });
    expect(nodes.get("b")).toEqual({ id: "b", column: 1, row: 0 });
    expect(nodes.get("c")).toEqual({ id: "c", column: 2, row: 0 });
    expect(result.columns).toBe(3);
    expect(result.rows).toBe(1);
    expect(result.edges).toEqual([
      { from: "a", to: "b" },
      { from: "b", to: "c" },
    ]);
  });

  test("a diamond shares a column for the two middle orders", () => {
    const result = layout([
      order("a"),
      order("b", ["a"]),
      order("c", ["a"]),
      order("d", ["b", "c"]),
    ]);
    const nodes = byId(result);
    expect(nodes.get("a")).toEqual({ id: "a", column: 0, row: 0 });
    expect(nodes.get("b")).toEqual({ id: "b", column: 1, row: 0 });
    expect(nodes.get("c")).toEqual({ id: "c", column: 1, row: 1 });
    expect(nodes.get("d")).toEqual({ id: "d", column: 2, row: 0 });
    expect(result.columns).toBe(3);
    expect(result.rows).toBe(2);
    expect(result.edges).toEqual([
      { from: "a", to: "b" },
      { from: "a", to: "c" },
      { from: "b", to: "d" },
      { from: "c", to: "d" },
    ]);
  });

  test("two separate chains keep their own rows", () => {
    const result = layout([order("a"), order("b", ["a"]), order("x"), order("y", ["x"])]);
    const nodes = byId(result);
    expect(nodes.get("a")).toEqual({ id: "a", column: 0, row: 0 });
    expect(nodes.get("x")).toEqual({ id: "x", column: 0, row: 1 });
    expect(nodes.get("b")).toEqual({ id: "b", column: 1, row: 0 });
    expect(nodes.get("y")).toEqual({ id: "y", column: 1, row: 1 });
    expect(result.columns).toBe(2);
    expect(result.rows).toBe(2);
    expect(result.edges).toEqual([
      { from: "a", to: "b" },
      { from: "x", to: "y" },
    ]);
  });

  test("an edge a longer path implies is left out", () => {
    const result = layout([order("a"), order("b", ["a"]), order("c", ["a", "b"])]);
    expect(result.edges).toEqual([
      { from: "a", to: "b" },
      { from: "b", to: "c" },
    ]);
    // The sample plan is the same shape: import needs types and parser.
    expect(layout(planDetail.orders).edges).toEqual([
      { from: "types", to: "parser" },
      { from: "parser", to: "import" },
    ]);
  });

  test("a need that isn't in the plan is ignored", () => {
    const result = layout([order("a", ["ghost"]), order("b", ["a", "ghost"])]);
    const nodes = byId(result);
    expect(nodes.get("a")).toEqual({ id: "a", column: 0, row: 0 });
    expect(nodes.get("b")).toEqual({ id: "b", column: 1, row: 0 });
    expect(result.edges).toEqual([{ from: "a", to: "b" }]);
  });

  test("a cycle does not hang it", () => {
    const result = layout([order("a", ["b"]), order("b", ["a"])]);
    expect(result.nodes).toHaveLength(2);
    expect(result.columns).toBe(2);
    expect(result.rows).toBe(1);
    expect(result.edges).toHaveLength(2);
    // A self-need is ignored too.
    const self = layout([order("a", ["a"])]);
    expect(self.nodes).toEqual([{ id: "a", column: 0, row: 0 }]);
    expect(self.edges).toEqual([]);
  });

  test("each column is sorted once by the average row of its needs", () => {
    // x is listed first but needs b (row 1); y needs a (row 0), so y moves up.
    const result = layout([order("a"), order("b"), order("x", ["b"]), order("y", ["a"])]);
    const nodes = byId(result);
    expect(nodes.get("y")).toEqual({ id: "y", column: 1, row: 0 });
    expect(nodes.get("x")).toEqual({ id: "x", column: 1, row: 1 });
  });

  test("no orders", () => {
    expect(layout([])).toEqual({ nodes: [], edges: [], columns: 0, rows: 0 });
  });
});

describe("PlanGraph", () => {
  test("buttons are named by id, status and needs", () => {
    render(<PlanGraph orders={planDetail.orders} selected={null} onSelect={() => {}} />);
    expect(screen.getByRole("button", { name: "types, done" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "parser, working, needs types" })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "import, stuck, needs types, parser" }),
    ).toBeInTheDocument();
  });

  test("shows tried again when it has been recovered, and no job ids", () => {
    render(<PlanGraph orders={planDetail.orders} selected={null} onSelect={() => {}} />);
    expect(screen.getByText("tried again")).toBeInTheDocument();
    expect(screen.queryByText("recovered 1x")).not.toBeInTheDocument();
    expect(screen.queryByText("job aaaa")).not.toBeInTheDocument();
    expect(screen.queryByText("job dddd")).not.toBeInTheDocument();
    expect(screen.queryByText("job eeee")).not.toBeInTheDocument();
  });

  test("aria-pressed follows selected and a click reports the id", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const { rerender } = render(
      <PlanGraph orders={planDetail.orders} selected={null} onSelect={onSelect} />,
    );
    const parser = screen.getByRole("button", { name: "parser, working, needs types" });
    expect(parser).toHaveAttribute("aria-pressed", "false");
    await user.click(parser);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onSelect).toHaveBeenCalledWith("parser");

    rerender(<PlanGraph orders={planDetail.orders} selected="parser" onSelect={onSelect} />);
    expect(screen.getByRole("button", { name: "parser, working, needs types" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByRole("button", { name: "types, done" })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
  });

  test("the border follows the status", () => {
    const orders = [
      order("m", [], "merged"),
      order("r", [], "running"),
      order("h", [], "held"),
      order("w", [], "waiting"),
      order("d", [], "dropped"),
      order("p", [], "pending"),
    ];
    render(<PlanGraph orders={orders} selected={null} onSelect={() => {}} />);
    expect(screen.getByRole("button", { name: "m, done" })).toHaveClass("plan-graph-node--merged");
    expect(screen.getByRole("button", { name: "r, working" })).toHaveClass("plan-graph-node--active");
    expect(screen.getByRole("button", { name: "h, stuck" })).toHaveClass("plan-graph-node--bad");
    expect(screen.getByRole("button", { name: "w, needs you" })).toHaveClass(
      "plan-graph-node--accent",
    );
    expect(screen.getByRole("button", { name: "d, dropped" })).toHaveClass("plan-graph-node--dropped");
    expect(screen.getByRole("button", { name: "p, waiting" })).toHaveClass("plan-graph-node--default");
  });

  test("the arrows are one hidden SVG behind the buttons", () => {
    const { container } = render(
      <PlanGraph orders={planDetail.orders} selected={null} onSelect={() => {}} />,
    );
    const svg = container.querySelector("svg");
    expect(svg).not.toBeNull();
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg?.querySelectorAll("path")).toHaveLength(2);
  });

  test("works for one order and for twenty", () => {
    const { rerender } = render(
      <PlanGraph orders={[order("only")]} selected={null} onSelect={() => {}} />,
    );
    expect(screen.getAllByRole("button")).toHaveLength(1);

    const twenty = Array.from({ length: 20 }, (_, i) =>
      order(`o${i}`, i === 0 ? [] : [`o${i - 1}`]),
    );
    rerender(<PlanGraph orders={twenty} selected={null} onSelect={() => {}} />);
    expect(screen.getAllByRole("button")).toHaveLength(20);
  });
});
