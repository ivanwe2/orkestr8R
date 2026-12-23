import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Overview, headline, planCounts } from "./Overview";
import { asking, held, plan, running, state } from "./sample";
import type { JobRow, PlanRow, State } from "./types";

function makeJob(id: string, overrides: Partial<JobRow> = {}): JobRow {
  return {
    id,
    status: "running",
    goal: `Goal ${id}`,
    role: null,
    model: null,
    server: null,
    place: null,
    created_at: "2026-12-22T10:00:00Z",
    seconds: 30,
    turns: 1,
    max_turns: 40,
    tokens_in: 0,
    tokens_out: 0,
    cost: null,
    speed: null,
    reason: null,
    readonly: false,
    plan: "p-demo",
    order: id,
    note: null,
    ...overrides,
  };
}

function makePlan(id: string, overrides: Partial<PlanRow> = {}): PlanRow {
  return {
    id,
    name: `plan-${id}`,
    status: "running",
    reason: null,
    merged: 0,
    total: 2,
    created_at: "2026-12-22T09:59:00Z",
    ...overrides,
  };
}

function makeState(overrides: Partial<State> = {}): State {
  return { ...state, jobs: [], plans: [], ...overrides };
}

describe("headline", () => {
  test("one thing needs you", () => {
    expect(headline(makeState({ jobs: [asking] }))).toBe("1 thing needs you.");
  });

  test("more than one thing needs you", () => {
    expect(headline(state)).toBe("3 things need you.");
  });

  test("nothing needs you and a job is running", () => {
    expect(headline(makeState({ jobs: [running] }))).toBe("Work is under way. Nothing needs you.");
  });

  test("nothing needs you and a job is queued", () => {
    expect(headline(makeState({ jobs: [makeJob("q1", { status: "queued", plan: null })] }))).toBe(
      "Work is under way. Nothing needs you.",
    );
  });

  test("nothing runs and nothing needs you", () => {
    expect(headline(makeState())).toBe("Nothing is running, and nothing needs you.");
  });
});

describe("planCounts", () => {
  test("counts the sample plan's pieces", () => {
    expect(planCounts(plan, state.jobs)).toEqual({
      done: 1,
      total: 3,
      working: 1,
      checking: 0,
      waiting: 0,
      stuck: 1,
      asking: 0,
    });
  });

  test("a retried order counts once, as its newer job says, and a verifier doesn't count", () => {
    const older = makeJob("old", {
      status: "gave_up",
      order: "parser",
      created_at: "2026-12-22T09:00:00Z",
    });
    const newer = makeJob("new", {
      status: "running",
      order: "parser",
      created_at: "2026-12-22T10:00:00Z",
    });
    const verifier = makeJob("ver", {
      status: "passed",
      order: "parser",
      note: "verifier",
      created_at: "2026-12-22T11:00:00Z",
    });
    const counts = planCounts(makePlan("p-demo", { merged: 0, total: 2 }), [older, newer, verifier]);
    expect(counts.working).toBe(1);
    expect(counts.stuck).toBe(0);
    expect(counts.checking).toBe(0);
    expect(counts.waiting).toBe(1);
  });

  test("a passed job of a live plan is being checked, and a waiting one asks", () => {
    const passed = makeJob("p1", { status: "passed", order: "a", note: null });
    const asks = makeJob("p2", { status: "waiting", order: "b" });
    const counts = planCounts(makePlan("p-demo", { merged: 0, total: 2 }), [passed, asks]);
    expect(counts.checking).toBe(1);
    expect(counts.asking).toBe(1);
    expect(counts.waiting).toBe(0);
  });

  test("waiting never goes below zero", () => {
    const counts = planCounts(makePlan("p-demo", { merged: 5, total: 2 }), []);
    expect(counts.waiting).toBe(0);
  });
});

describe("Overview", () => {
  test("shows the headline and the plan under way", () => {
    render(<Overview state={state} onOpenPlan={vi.fn()} />);
    const section = screen.getByRole("region", { name: "What's going on" });
    expect(within(section).getByRole("heading", { level: 2 })).toHaveTextContent("3 things need you.");
    const button = within(section).getByRole("button", { name: /csv-import/ });
    expect(button).toHaveTextContent("needs you");
    expect(button).toHaveTextContent("1 of 3 pieces done, 1 being worked on, 1 stuck.");
    expect(within(button).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "1");
  });

  test("a done plan says all its pieces are done and to open it", () => {
    const done = makePlan("p-done", { name: "csv-import", status: "done", merged: 9, total: 9 });
    render(<Overview state={makeState({ plans: [done] })} onOpenPlan={vi.fn()} />);
    const button = screen.getByRole("button", { name: /csv-import/ });
    expect(button).toHaveTextContent("All 9 pieces are done. Open it to apply them.");
    expect(within(button).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "9");
    expect(within(button).getByRole("progressbar")).toHaveAttribute("aria-valuemax", "9");
  });

  test("a stopped plan says it stopped and to open it to see why", () => {
    const stopped = makePlan("p-stop", { name: "csv-import", status: "stopped", merged: 1, total: 3 });
    const jobs = [makeJob("j1", { status: "running", order: "parser", plan: "p-stop" })];
    render(<Overview state={makeState({ plans: [stopped], jobs })} onOpenPlan={vi.fn()} />);
    const button = screen.getByRole("button", { name: /csv-import/ });
    expect(button).toHaveTextContent("1 of 3 pieces done, 1 being worked on, 1 waiting. It stopped: open it to see why.");
  });

  test("no plan under way shows no plan cards", () => {
    const applied = makePlan("p-old", { status: "applied" });
    render(<Overview state={makeState({ plans: [applied] })} onOpenPlan={vi.fn()} />);
    expect(screen.queryAllByRole("button")).toHaveLength(0);
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "Nothing is running, and nothing needs you.",
    );
  });

  test("at most 3 plans, newest first", () => {
    const plans = [
      makePlan("p1", { name: "one", created_at: "2026-12-22T09:00:00Z" }),
      makePlan("p2", { name: "two", created_at: "2026-12-22T10:00:00Z" }),
      makePlan("p3", { name: "three", created_at: "2026-12-22T11:00:00Z" }),
      makePlan("p4", { name: "four", created_at: "2026-12-22T12:00:00Z" }),
    ];
    render(<Overview state={makeState({ plans })} onOpenPlan={vi.fn()} />);
    const buttons = screen.getAllByRole("button");
    expect(buttons).toHaveLength(3);
    expect(buttons.map((b) => b.textContent)).toEqual([
      expect.stringContaining("four"),
      expect.stringContaining("three"),
      expect.stringContaining("two"),
    ]);
  });

  test("a plan without a name shows its id", () => {
    const unnamed = makePlan("p-raw", { name: null });
    render(<Overview state={makeState({ plans: [unnamed] })} onOpenPlan={vi.fn()} />);
    expect(screen.getByRole("button", { name: /p-raw/ })).toBeInTheDocument();
  });

  test("opening a plan calls onOpenPlan with its id", async () => {
    const onOpenPlan = vi.fn();
    render(<Overview state={state} onOpenPlan={onOpenPlan} />);
    await userEvent.click(screen.getByRole("button", { name: /csv-import/ }));
    expect(onOpenPlan).toHaveBeenCalledWith("p-demo");
  });

  test("a job on its own that is running gets a line", () => {
    const solo = makeJob("s1", { plan: null, order: null, status: "running" });
    render(<Overview state={makeState({ jobs: [solo] })} onOpenPlan={vi.fn()} />);
    expect(screen.getByText("1 job on its own is being worked on.")).toBeInTheDocument();
  });

  test("two jobs on their own that are running get a line", () => {
    const a = makeJob("s1", { plan: null, order: null, status: "running" });
    const b = makeJob("s2", { plan: null, order: null, status: "running" });
    render(<Overview state={makeState({ jobs: [a, b] })} onOpenPlan={vi.fn()} />);
    expect(screen.getByText("2 jobs on their own are being worked on.")).toBeInTheDocument();
  });

  test("a plan's job is not a job on its own", () => {
    render(<Overview state={makeState({ jobs: [running] })} onOpenPlan={vi.fn()} />);
    expect(screen.queryByText(/on its own|on their own/)).not.toBeInTheDocument();
  });

  test("a plan name is shown as text, not HTML", () => {
    const evil = makePlan("p-html", { name: "<b>bold</b>" });
    const { container } = render(<Overview state={makeState({ plans: [evil] })} onOpenPlan={vi.fn()} />);
    expect(container.querySelector("b")).toBeNull();
    expect(screen.getByRole("button", { name: /<b>bold<\/b>/ })).toBeInTheDocument();
  });

  test("the sample's held job counts as stuck, not as a passed job", () => {
    const counts = planCounts(plan, [running, held, asking]);
    expect(counts.stuck).toBe(1);
    expect(counts.asking).toBe(0);
  });
});
