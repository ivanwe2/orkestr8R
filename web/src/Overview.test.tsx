import { render, screen, within } from "@testing-library/react";
import { Overview, headline, planCounts, planProgress } from "./Overview";
import { asking, plan, running, state } from "./sample";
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

describe("planProgress", () => {
  test("a plan under way: its sentence and its bar", () => {
    expect(planProgress(plan, state.jobs)).toEqual({
      done: 1,
      total: 3,
      text: "1 of 3 pieces done. 1 working, 1 stuck.",
    });
  });

  test("a done plan says all its pieces are done and to open it", () => {
    const done = makePlan("p-done", { status: "done", merged: 9, total: 10 });
    expect(planProgress(done, [])).toEqual({
      done: 9,
      total: 9,
      text: "All 9 pieces are done. Open it to apply them.",
    });
  });

  test("a stopped plan says it stopped and to open it to see why", () => {
    const stopped = makePlan("p-stop", { status: "stopped", merged: 1, total: 3 });
    const jobs = [makeJob("j1", { status: "running", order: "parser", plan: "p-stop" })];
    expect(planProgress(stopped, jobs).text).toBe(
      "1 of 3 pieces done. 1 working, 1 waiting. It stopped: open it to see why.",
    );
  });
});

describe("Overview", () => {
  test("is the headline", () => {
    render(<Overview state={state} />);
    const section = screen.getByRole("region", { name: "What's going on" });
    expect(within(section).getByRole("heading", { level: 2 })).toHaveTextContent("3 things need you.");
  });
});
