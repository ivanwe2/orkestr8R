import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { JobList } from "./JobList";
import { asking, held, passed, plan, state } from "./sample";
import type { JobRow, PlanRow } from "./types";

function renderList(overrides: Partial<Parameters<typeof JobList>[0]> = {}) {
  const onOpenJob = vi.fn();
  const onOpenPlan = vi.fn();
  render(
    <JobList
      jobs={state.jobs}
      plans={state.plans}
      selected={null}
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
    model: "muse-agents",
    server: "box",
    place: "local",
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

function group(name: "Now" | "Earlier") {
  const heading = screen.getByRole("heading", { name });
  return heading.closest("section") as HTMLElement;
}

describe("JobList", () => {
  test("empty list shows the empty message", () => {
    renderList({ jobs: [], plans: [] });
    expect(screen.getByText("No jobs yet. Your agent starts them; so does ork run.")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  test("shows Now and Earlier, Now first, newest first inside each", () => {
    const old = makeJob("old1", { status: "discarded", created_at: "2026-12-20T10:00:00Z" });
    const donePlan = makePlan("p-done", { status: "applied", created_at: "2026-12-21T10:00:00Z" });
    renderList({ jobs: [...state.jobs, old], plans: [...state.plans, donePlan] });

    const headings = screen.getAllByRole("heading").map((h) => h.textContent);
    expect(headings).toEqual(["Now", "Earlier"]);

    const now = group("Now");
    const earlier = group("Earlier");
    // Now: the waiting plan with its jobs, and the loose asking and passed jobs.
    expect(within(now).getByRole("button", { name: /csv-import/ })).toBeInTheDocument();
    expect(within(now).getByRole("button", { name: /workingparser/ })).toBeInTheDocument();
    expect(within(now).getByRole("button", { name: /stuckimport/ })).toBeInTheDocument();
    expect(within(now).getByRole("button", { name: /needs youbbbb/ })).toBeInTheDocument();
    expect(within(now).getByRole("button", { name: /readycccc/ })).toBeInTheDocument();
    // Earlier: the done plan and the discarded job.
    expect(within(earlier).getByRole("button", { name: /plan-p-done/ })).toBeInTheDocument();
    expect(within(earlier).getByRole("button", { name: /old1/ })).toBeInTheDocument();
  });

  test("Now lists plans and loose jobs together, newest first", () => {
    const planNew = makePlan("p-new", { status: "running", name: "new-plan", created_at: "2026-12-22T10:05:00Z" });
    const planOld = makePlan("p-old", { status: "waiting", name: "old-plan", created_at: "2026-12-22T09:00:00Z" });
    const jobs = [
      makeJob("j-new", { status: "running", created_at: "2026-12-22T10:10:00Z" }),
      makeJob("j-mid", { status: "queued", created_at: "2026-12-22T10:02:00Z" }),
      makeJob("j-plan", { status: "running", plan: "p-new", order: "one", created_at: "2026-12-22T10:06:00Z" }),
    ];
    renderList({ jobs, plans: [planNew, planOld] });
    const now = group("Now");
    const names = within(now)
      .getAllByRole("button")
      .map((b) => b.textContent ?? "");
    // j-new (10:10), p-new (10:05) with its job, j-mid (10:02), p-old (09:00), which has no job yet.
    expect(names[0]).toContain("Goal j-new");
    expect(names[1]).toContain("new-plan");
    expect(names[2]).toContain("one");
    expect(names[3]).toContain("Goal j-mid");
    expect(names[4]).toContain("old-plan");
    expect(names).toHaveLength(5);
  });

  test("a finished plan is one line and its jobs are not listed", () => {
    const donePlan = makePlan("p-done", { status: "applied", name: "shipped", total: 9 });
    const jobs = [
      makeJob("j1", { plan: "p-done", order: "one", status: "passed" }),
      makeJob("j2", { plan: "p-done", order: "two", status: "passed" }),
    ];
    renderList({ jobs, plans: [donePlan] });
    const earlier = group("Earlier");
    const row = within(earlier).getByRole("button", { name: /shipped/ });
    expect(row).toHaveTextContent("9 pieces");
    expect(within(earlier).queryByRole("button", { name: /j1/ })).not.toBeInTheDocument();
    expect(within(earlier).queryByRole("button", { name: /j2/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Now" })).not.toBeInTheDocument();
  });

  test("a plan in Now shows how many pieces are done", () => {
    renderList();
    const row = screen.getByRole("button", { name: /csv-import/ });
    expect(row).toHaveTextContent("1 of 3 pieces done.");
    expect(row).not.toHaveTextContent("merged");
  });

  test("a plan that has just started, with no job yet, is there already", () => {
    const other: PlanRow = { ...plan, id: "p-other", name: "other-plan", status: "running", merged: 0 };
    renderList({ jobs: [], plans: [other] });
    const row = within(group("Now")).getByRole("button", { name: /other-plan/ });
    expect(row).toHaveTextContent("0 of 3 pieces done. 3 waiting.");
    expect(within(row).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "0");
  });

  test("plan row falls back to the plan id when it has no name", () => {
    renderList({ plans: [{ ...plan, name: null }] });
    expect(screen.getByRole("button", { name: /p-demo/ })).toBeInTheDocument();
  });

  test("job row shows order id, goal, short model, duration, cost, turn and speed while running", () => {
    renderList();
    const row = screen.getByRole("button", { name: /workingparser/ });
    expect(row).toHaveTextContent("Add a CSV parser");
    expect(row).toHaveTextContent("muse-agents");
    expect(row).toHaveTextContent("1m 35s");
    expect(row).toHaveTextContent("turn 7/40");
    expect(row).toHaveTextContent("61.5 t/s");
    const passedRow = screen.getByRole("button", { name: /readycccc/ });
    expect(passedRow).toHaveTextContent("deepseek-v4.1-flash-1214");
    expect(passedRow).toHaveTextContent("$0.01");
    expect(passedRow).not.toHaveTextContent("turn");
  });

  test("job row falls back to the job id when it has no order", () => {
    renderList();
    expect(screen.getByRole("button", { name: /bbbb/ })).toHaveTextContent("Rename the settings file");
  });

  test("selected job gets aria-current, others do not", () => {
    renderList({ selected: "bbbb" });
    expect(screen.getByRole("button", { name: /needs youbbbb/ })).toHaveAttribute("aria-current", "true");
    expect(screen.getByRole("button", { name: /workingparser/ })).not.toHaveAttribute("aria-current");
  });

  test("clicking a job opens it and clicking a plan opens the plan", async () => {
    const user = userEvent.setup();
    const { onOpenJob, onOpenPlan } = renderList();
    await user.click(screen.getByRole("button", { name: /workingparser/ }));
    expect(onOpenJob).toHaveBeenCalledWith("aaaa");
    await user.click(screen.getByRole("button", { name: /csv-import/ }));
    expect(onOpenPlan).toHaveBeenCalledWith("p-demo");
  });

  test("a held order whose job passed reads stuck, with the reason in plain words", () => {
    renderList();
    const row = screen.getByRole("button", { name: /stuckimport/ });
    expect(row).toHaveTextContent("It changed the same lines as another piece.");
    expect(row).not.toHaveTextContent("held");
    expect(row.querySelector(".job-list-note-accent")).not.toBeNull();
  });

  test("a held note keeps its other parts, and says tried again by itself", () => {
    const job = makeJob("h1", {
      status: "passed",
      plan: "p-live",
      order: "import",
      note: "held: conflict · wanted src/a.rs +2 · recovered 1x",
    });
    const livePlan = makePlan("p-live", { status: "running", name: "live" });
    renderList({ jobs: [job], plans: [livePlan] });
    const row = screen.getByRole("button", { name: /stuckimport/ });
    expect(row).toHaveTextContent(
      "It changed the same lines as another piece. · wanted src/a.rs +2 · tried again by itself",
    );
    expect(row).not.toHaveTextContent("recovered");
  });

  test("merged and asks notes are not shown, the pill says it", () => {
    const merged = makeJob("m1", { status: "passed", plan: "p-live", order: "one", note: "merged" });
    const asks = makeJob("a1", { status: "waiting", plan: "p-live", order: "two", note: "asks" });
    const livePlan = makePlan("p-live", { status: "running", name: "live" });
    renderList({ jobs: [merged, asks], plans: [livePlan] });
    const mergedRow = screen.getByRole("button", { name: /doneone/ });
    expect(mergedRow).not.toHaveTextContent("merged");
    expect(mergedRow.querySelector(".job-list-note")).toBeNull();
    const asksRow = screen.getByRole("button", { name: /needs youtwo/ });
    expect(asksRow).not.toHaveTextContent("asks");
    expect(asksRow.querySelector(".job-list-note")).toBeNull();
  });

  test("a verifier job is listed with its note in plain words", () => {
    const verifier = makeJob("v1", {
      status: "passed",
      plan: "p-live",
      order: "one",
      note: "verifier",
    });
    const livePlan = makePlan("p-live", { status: "running", name: "live" });
    renderList({ jobs: [verifier], plans: [livePlan] });
    const row = screen.getByRole("button", { name: /v1/ });
    expect(row).toHaveTextContent("a second model's test");
    expect(row).not.toHaveTextContent("verifier");
    expect(row.querySelector(".job-list-note-accent")).toBeNull();
  });

  test("only the newest try of an order is listed, with how many it had", () => {
    const older = makeJob("t1", {
      status: "passed",
      plan: "p-live",
      order: "one",
      created_at: "2026-12-22T09:00:00Z",
    });
    const newer = makeJob("t2", {
      status: "running",
      plan: "p-live",
      order: "one",
      created_at: "2026-12-22T10:00:00Z",
    });
    const livePlan = makePlan("p-live", { status: "running", name: "live" });
    renderList({ jobs: [older, newer], plans: [livePlan] });
    const row = screen.getByRole("button", { name: /workingone/ });
    expect(row).toHaveTextContent("try 2");
    expect(screen.queryByRole("button", { name: /t1/ })).not.toBeInTheDocument();
  });

  test("Earlier shows the first 8, then Show all with the rest", async () => {
    const user = userEvent.setup();
    const jobs = Array.from({ length: 37 }, (_, i) =>
      makeJob(`e${String(i).padStart(2, "0")}`, {
        status: "discarded",
        created_at: `2026-12-20T10:${String(i).padStart(2, "0")}:00Z`,
      }),
    );
    renderList({ jobs, plans: [] });
    const earlier = group("Earlier");
    expect(within(earlier).getAllByRole("button")).toHaveLength(9); // 8 rows and Show all
    expect(within(earlier).getByRole("button", { name: /e36/ })).toBeInTheDocument();
    expect(within(earlier).queryByRole("button", { name: /e28/ })).not.toBeInTheDocument();

    await user.click(within(earlier).getByRole("button", { name: "Show all 37" }));
    expect(screen.queryByRole("button", { name: "Show all 37" })).not.toBeInTheDocument();
    expect(within(group("Earlier")).getByRole("button", { name: /e00/ })).toBeInTheDocument();
  });

  test("8 or fewer in Earlier shows no Show all button", () => {
    const jobs = Array.from({ length: 8 }, (_, i) => makeJob(`e${i}`, { status: "discarded" }));
    renderList({ jobs, plans: [] });
    expect(screen.queryByRole("button", { name: /Show all/ })).not.toBeInTheDocument();
  });

  test("goal text is rendered as text, not HTML", () => {
    const job = makeJob("html1", { goal: "<img src=x onerror=alert(1)>" });
    const { container } = render(
      <JobList jobs={[job]} plans={[]} selected={null} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />,
    );
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByRole("button", { name: /html1/ })).toHaveTextContent("<img src=x onerror=alert(1)>");
  });

  test("sample jobs render: asking and held are in the list", () => {
    renderList({ jobs: [asking, held, passed] });
    expect(screen.getByRole("button", { name: /needs youbbbb/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /readycccc/ })).toBeInTheDocument();
    // held belongs to a plan that isn't in the list, so it stands on its own.
    expect(screen.getByRole("button", { name: /stuckimport/ })).toBeInTheDocument();
  });
});
