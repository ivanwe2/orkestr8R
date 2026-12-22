import { render, screen } from "@testing-library/react";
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

describe("JobList", () => {
  test("empty list shows the empty message", () => {
    renderList({ jobs: [] });
    expect(screen.getByText("No jobs yet. Your agent starts them; so does ork run.")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  test("keeps the given order and shows a plan row above its first job", () => {
    renderList();
    const buttons = screen.getAllByRole("button");
    // Plan row first (above running, its first job), then running, held, asking, passed.
    expect(buttons[0]).toHaveTextContent("csv-import");
    expect(buttons[0]).toHaveTextContent("1 of 3 merged");
    expect(buttons[1]).toHaveTextContent("parser");
    expect(buttons[2]).toHaveTextContent("import");
    expect(buttons[3]).toHaveTextContent("bbbb");
    expect(buttons[4]).toHaveTextContent("cccc");
  });

  test("a plan with no jobs in the list is not shown", () => {
    const other: PlanRow = { ...plan, id: "p-other", name: "other-plan" };
    renderList({ plans: [plan, other] });
    expect(screen.queryByText("other-plan")).not.toBeInTheDocument();
  });

  test("plan row falls back to the plan id when it has no name", () => {
    renderList({ plans: [{ ...plan, name: null }] });
    expect(screen.getByRole("button", { name: /p-demo/ })).toBeInTheDocument();
  });

  test("job row shows order id, goal, short model, duration, cost, turn and speed while running", () => {
    renderList();
    const row = screen.getByRole("button", { name: /runningparser/ });
    expect(row).toHaveTextContent("Add a CSV parser");
    expect(row).toHaveTextContent("muse-agents");
    expect(row).toHaveTextContent("1m 35s");
    expect(row).toHaveTextContent("turn 7/40");
    expect(row).toHaveTextContent("61.5 t/s");
    const passedRow = screen.getByRole("button", { name: /passedcccc/ });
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
    expect(screen.getByRole("button", { name: /waitingbbbb/ })).toHaveAttribute("aria-current", "true");
    expect(screen.getByRole("button", { name: /runningparser/ })).not.toHaveAttribute("aria-current");
  });

  test("clicking a job opens it and clicking a plan opens the plan", async () => {
    const user = userEvent.setup();
    const { onOpenJob, onOpenPlan } = renderList();
    await user.click(screen.getByRole("button", { name: /runningparser/ }));
    expect(onOpenJob).toHaveBeenCalledWith("aaaa");
    await user.click(screen.getByRole("button", { name: /csv-import/ }));
    expect(onOpenPlan).toHaveBeenCalledWith("p-demo");
  });

  test("notes are shown, held and asks notes in accent", () => {
    renderList();
    const heldRow = screen.getByRole("button", { name: /passedimport/ });
    expect(heldRow).toHaveTextContent("held: conflict");
    expect(heldRow.querySelector(".job-list-note-accent")).not.toBeNull();

    const asksJob = makeJob("eeee", { status: "waiting", note: "asks" });
    const { unmount } = render(<JobList jobs={[asksJob]} plans={[]} selected={null} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />);
    const asksRow = screen.getByRole("button", { name: /eeee/ });
    expect(asksRow.querySelector(".job-list-note-accent")).not.toBeNull();
    unmount();
  });

  test("a plain note is not accent", () => {
    const job = makeJob("ffff", { note: "verifier" });
    render(<JobList jobs={[job]} plans={[]} selected={null} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />);
    const row = screen.getByRole("button", { name: /ffff/ });
    expect(row).toHaveTextContent("verifier");
    expect(row.querySelector(".job-list-note-accent")).toBeNull();
  });

  test("with more than 40 jobs shows live, plan jobs and newest 40, then Show all", async () => {
    const user = userEvent.setup();
    const jobs: JobRow[] = [];
    // 163 jobs: newest first. First 40 are passed; then a running one, a queued one,
    // a waiting one, and a passed job of a running plan, all beyond the first 40.
    for (let i = 0; i < 40; i++) jobs.push(makeJob(`j${String(i).padStart(3, "0")}`));
    jobs.push(makeJob("live-run", { status: "running", seconds: 10, turns: 2, speed: 50 }));
    jobs.push(makeJob("live-queue", { status: "queued" }));
    jobs.push(makeJob("live-wait", { status: "waiting" }));
    jobs.push(makeJob("plan-job", { plan: "p-live" }));
    for (let i = 44; i < 163; i++) jobs.push(makeJob(`j${String(i).padStart(3, "0")}`));
    const livePlan: PlanRow = { ...plan, id: "p-live", status: "running", merged: 0, total: 1 };

    render(
      <JobList jobs={jobs} plans={[livePlan]} selected={null} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />,
    );
    expect(screen.getByRole("button", { name: "Show all 163 jobs" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /live-run/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /live-queue/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /live-wait/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /plan-job/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /j100/ })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Show all 163 jobs" }));
    expect(screen.queryByRole("button", { name: "Show all 163 jobs" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /j100/ })).toBeInTheDocument();
  });

  test("exactly 40 jobs shows no Show all button", () => {
    const jobs = Array.from({ length: 40 }, (_, i) => makeJob(`j${i}`));
    render(<JobList jobs={jobs} plans={[]} selected={null} onOpenJob={vi.fn()} onOpenPlan={vi.fn()} />);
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
    expect(screen.getByRole("button", { name: /waitingbbbb/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /passedimport/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /passedcccc/ })).toBeInTheDocument();
  });
});
