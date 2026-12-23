import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { itemsFor, NeedsYou } from "./NeedsYou";
import { asking, held, running, state } from "./sample";
import type { JobRow, PlanRow } from "./types";

function renderNeeds(overrides: Partial<Parameters<typeof NeedsYou>[0]> = {}) {
  const onOpenJob = vi.fn();
  const onOpenPlan = vi.fn();
  render(
    <NeedsYou
      jobs={state.jobs}
      plans={state.plans}
      onOpenJob={onOpenJob}
      onOpenPlan={onOpenPlan}
      {...overrides}
    />,
  );
  return { onOpenJob, onOpenPlan };
}

function makeJob(id: string, overrides: Partial<JobRow> = {}): JobRow {
  return {
    id,
    status: "passed",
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
    plan: null,
    order: null,
    note: null,
    ...overrides,
  };
}

function makePlan(id: string, overrides: Partial<PlanRow> = {}): PlanRow {
  return {
    id,
    name: `plan-${id}`,
    status: "done",
    reason: null,
    merged: 1,
    total: 2,
    created_at: "2026-12-22T09:59:00Z",
    ...overrides,
  };
}

describe("NeedsYou", () => {
  test("renders nothing when there is nothing to wait for", () => {
    const { container } = render(
      <NeedsYou jobs={[running]} plans={[]} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />,
    );
    expect(container.firstChild).toBeNull();
  });

  test("shows waiting jobs, waiting plans and passed jobs in order", () => {
    renderNeeds();
    expect(screen.getByRole("heading", { name: "Needs you" })).toBeInTheDocument();
    const buttons = screen.getAllByRole("button");
    expect(buttons).toHaveLength(3);
    expect(buttons[0]).toHaveTextContent("A question about: Rename the settings file");
    expect(buttons[1]).toHaveTextContent("Stuck in csv-import: import");
    expect(buttons[2]).toHaveTextContent("Ready to apply: Write the docs for ork serve");
  });

  test("clicking opens the right job or plan", async () => {
    const user = userEvent.setup();
    const { onOpenJob, onOpenPlan } = renderNeeds();
    await user.click(screen.getByRole("button", { name: "A question about: Rename the settings file" }));
    expect(onOpenJob).toHaveBeenCalledWith("bbbb");
    await user.click(screen.getByRole("button", { name: "Stuck in csv-import: import" }));
    expect(onOpenPlan).toHaveBeenCalledWith("p-demo");
    await user.click(screen.getByRole("button", { name: "Ready to apply: Write the docs for ork serve" }));
    expect(onOpenJob).toHaveBeenCalledWith("cccc");
  });

  test("a plan that only a question holds up isn't listed a second time", () => {
    const waiting = makePlan("p-ask", { status: "waiting" });
    const asks = makeJob("j1", { status: "waiting", plan: "p-ask", order: "docs", note: "asks" });
    expect(itemsFor([asks], [waiting])).toEqual([
      { kind: "job", id: "j1", label: "A question about: Goal j1" },
    ]);
  });

  test("a plan that waits as a whole says to open it", () => {
    const waiting = makePlan("p-env", { status: "waiting", name: "csv-import" });
    expect(itemsFor([], [waiting])).toEqual([
      { kind: "plan", id: "p-env", label: "csv-import needs you: open it to see why" },
    ]);
  });

  test("stopped and done plans are shown, running plans are not", () => {
    renderNeeds({
      jobs: [],
      plans: [
        makePlan("p-stop", { status: "stopped", name: "stopped-plan" }),
        makePlan("p-done", { status: "done", name: "done-plan" }),
        makePlan("p-run", { status: "running", name: "running-plan" }),
      ],
    });
    expect(screen.getByRole("button", { name: "stopped-plan stopped: open it to see why" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "done-plan is ready to apply" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /running-plan/ })).not.toBeInTheDocument();
  });

  test("plan without a name falls back to its id", () => {
    renderNeeds({ jobs: [], plans: [makePlan("p-noname", { name: null, status: "done" })] });
    expect(screen.getByRole("button", { name: "p-noname is ready to apply" })).toBeInTheDocument();
  });

  test("passed jobs with a plan or readonly are not shown", () => {
    renderNeeds({
      jobs: [
        makeJob("with-plan", { status: "passed", plan: "p-demo" }),
        makeJob("readonly-job", { status: "passed", readonly: true }),
        makeJob("plain", { status: "passed" }),
      ],
      plans: [],
    });
    expect(screen.queryByRole("button", { name: /with-plan/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /readonly-job/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ready to apply: Goal plain" })).toBeInTheDocument();
  });

  test("held job in a plan is not a passed-job item", () => {
    renderNeeds({ jobs: [held], plans: [] });
    expect(screen.queryByRole("button", { name: /dddd/ })).not.toBeInTheDocument();
  });

  test("at most 6 items, then 'and N more' as text", () => {
    const jobs = Array.from({ length: 9 }, (_, i) =>
      makeJob(`w${i}`, { status: "waiting", goal: `Waiting ${i}` }),
    );
    renderNeeds({ jobs, plans: [] });
    expect(screen.getAllByRole("button")).toHaveLength(6);
    expect(screen.getByText("and 3 more")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Waiting 8/ })).not.toBeInTheDocument();
  });

  test("exactly 6 items shows no 'more' text", () => {
    const jobs = Array.from({ length: 6 }, (_, i) =>
      makeJob(`w${i}`, { status: "waiting", goal: `Waiting ${i}` }),
    );
    renderNeeds({ jobs, plans: [] });
    expect(screen.getAllByRole("button")).toHaveLength(6);
    expect(screen.queryByText(/more/)).not.toBeInTheDocument();
  });

  test("goal text is rendered as text, not HTML", () => {
    const job = makeJob("html1", { status: "waiting", goal: "<b>bold</b>" });
    const { container } = render(
      <NeedsYou jobs={[job]} plans={[]} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />,
    );
    expect(container.querySelector("b")).toBeNull();
    expect(screen.getByRole("button", { name: "A question about: <b>bold</b>" })).toBeInTheDocument();
  });

  test("sample asking job appears", () => {
    renderNeeds({ jobs: [asking], plans: [] });
    expect(screen.getByRole("button", { name: "A question about: Rename the settings file" })).toBeInTheDocument();
  });
});
