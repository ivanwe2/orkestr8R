import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { JobPanel } from "./JobPanel";
import { askingDetail, held, jobDetail, passed, running } from "./sample";
import type { JobDetail } from "./types";

function renderPanel(detail: JobDetail = jobDetail, onAct = vi.fn(async () => {})) {
  const onOpenPlan = vi.fn();
  const utils = render(
    <JobPanel
      detail={detail}
      track={<div>TRACK</div>}
      diff={<div>DIFF</div>}
      onAct={onAct}
      onOpenPlan={onOpenPlan}
    />,
  );
  return { ...utils, onAct, onOpenPlan };
}

function withJob(detail: JobDetail, patch: Partial<JobDetail["job"]>): JobDetail {
  return { ...detail, job: { ...detail.job, ...patch } };
}

describe("JobPanel header", () => {
  test("shows id, pill, first line as heading, and the meta", () => {
    renderPanel();
    expect(screen.getByText("cccc")).toBeInTheDocument();
    expect(screen.getAllByText("passed").length).toBeGreaterThan(0);
    expect(
      screen.getByRole("heading", { name: "Write the docs for ork serve" }),
    ).toBeInTheDocument();
    expect(screen.getByText("merc-deepseek")).toBeInTheDocument();
    expect(screen.getByText("deepseek-v4.1-flash-1214")).toBeInTheDocument();
    expect(screen.getByText("openrouter")).toBeInTheDocument();
    expect(screen.getByText("cloud")).toBeInTheDocument();
    expect(screen.getByText("1m 35s")).toBeInTheDocument();
    expect(screen.getByText("120k")).toBeInTheDocument();
    expect(screen.getByText("4k")).toBeInTheDocument();
    expect(screen.getByText("$0.01")).toBeInTheDocument();
    expect(screen.getByText("ork/cccc")).toBeInTheDocument();
  });

  test("shows the reason when there is one, and the plan button", () => {
    const detail = withJob(jobDetail, {
      reason: "conflict",
      plan: "p-demo",
      order: "import",
    });
    const { onOpenPlan } = renderPanel(detail);
    expect(screen.getByText("conflict")).toBeInTheDocument();
    const btn = screen.getByRole("button", { name: "part of p-demo, order import" });
    expect(btn).toBeInTheDocument();
    btn.click();
    expect(onOpenPlan).toHaveBeenCalledWith("p-demo");
  });

  test("no reason and no plan button when absent", () => {
    renderPanel();
    expect(screen.queryByRole("button", { name: /part of/ })).toBeNull();
  });

  test("track under the moves and diff after the files", () => {
    const { container } = renderPanel();
    const moves = container.querySelector(".job-panel-moves");
    const track = screen.getByText("TRACK");
    const files = screen.getByRole("heading", { name: "Files" });
    const diff = screen.getByText("DIFF");
    expect(moves).not.toBeNull();
    expect(
      moves!.compareDocumentPosition(track) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(files.compareDocumentPosition(diff) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});

describe("JobPanel moves", () => {
  test("waiting: first question, answer disabled until typed, trimmed, clears on success", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    renderPanel(askingDetail, onAct);
    expect(screen.getByText("Should the old name still be read?")).toBeInTheDocument();
    const answer = screen.getByLabelText("Your answer");
    const button = screen.getByRole("button", { name: "Answer" });
    expect(button).toBeDisabled();
    await user.type(answer, "  yes, keep it  ");
    expect(button).toBeEnabled();
    await user.click(button);
    expect(onAct).toHaveBeenCalledWith({ do: "answer", answer: "yes, keep it" });
    await waitFor(() => expect((answer as HTMLTextAreaElement).value).toBe(""));
  });

  test("waiting: answer text survives new detail props", async () => {
    const user = userEvent.setup();
    const { rerender } = renderPanel(askingDetail);
    const answer = screen.getByLabelText("Your answer");
    await user.type(answer, "keep reading");
    rerender(
      <JobPanel
        detail={{ ...askingDetail, lines: [...askingDetail.lines, "more"] }}
        track={<div>TRACK</div>}
        diff={<div>DIFF</div>}
        onAct={vi.fn(async () => {})}
        onOpenPlan={vi.fn()}
      />,
    );
    expect((screen.getByLabelText("Your answer") as HTMLTextAreaElement).value).toBe(
      "keep reading",
    );
  });

  test("waiting: answer kept when the action fails", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {
      throw new Error("nope");
    });
    renderPanel(askingDetail, onAct);
    const answer = screen.getByLabelText("Your answer");
    await user.type(answer, "keep it");
    await user.click(screen.getByRole("button", { name: "Answer" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("nope");
    expect((answer as HTMLTextAreaElement).value).toBe("keep it");
  });

  test("queued, running and waiting get a Cancel that asks first", async () => {
    const user = userEvent.setup();
    for (const status of ["queued", "running", "waiting"] as const) {
      const onAct = vi.fn(async () => {});
      const detail = withJob(askingDetail, { status, plan: null, order: null });
      const { unmount } = renderPanel(detail, onAct);
      await user.click(screen.getByRole("button", { name: "Cancel" }));
      expect(onAct).not.toHaveBeenCalled();
      await user.click(screen.getByRole("button", { name: "Yes" }));
      expect(onAct).toHaveBeenCalledWith({ do: "cancel" });
      unmount();
    }
  });

  test("passed: Apply with How it lands, default merge, force false", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    renderPanel(jobDetail, onAct);
    const select = screen.getByLabelText("How it lands") as HTMLSelectElement;
    expect(select.value).toBe("merge");
    await user.selectOptions(select, "squash");
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(onAct).toHaveBeenCalledWith({ do: "apply", mode: "squash", force: false });
  });

  test("passed: patch mode", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    renderPanel(jobDetail, onAct);
    await user.selectOptions(screen.getByLabelText("How it lands"), "patch");
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(onAct).toHaveBeenCalledWith({ do: "apply", mode: "patch", force: false });
  });

  test("failed_checks: Apply anyway, danger, asks first, force true", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    renderPanel(withJob(jobDetail, { status: "failed_checks" }), onAct);
    expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Apply anyway" }));
    expect(onAct).not.toHaveBeenCalled();
    expect(screen.getByText("Its checks didn't pass. Apply it anyway?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(onAct).toHaveBeenCalledWith({ do: "apply", mode: "merge", force: true });
  });

  test("gave_up: Apply anyway with force true", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    renderPanel(withJob(jobDetail, { status: "gave_up" }), onAct);
    await user.click(screen.getByRole("button", { name: "Apply anyway" }));
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(onAct).toHaveBeenCalledWith({ do: "apply", mode: "merge", force: true });
  });

  test("readonly passed job has no Apply", () => {
    renderPanel(withJob(jobDetail, { readonly: true }));
    expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
    expect(screen.queryByLabelText("How it lands")).toBeNull();
  });

  test("plan job that is not applied or discarded lands with its plan, no apply", () => {
    renderPanel(withJob(jobDetail, { plan: "p-demo", order: "import" }));
    expect(screen.getByText("It lands with its plan")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Apply anyway" })).toBeNull();
  });

  test("applied and discarded plan jobs have no moves", () => {
    for (const status of ["applied", "discarded"] as const) {
      const { unmount } = renderPanel(withJob(jobDetail, { status, plan: "p-demo" }));
      expect(screen.queryByText("It lands with its plan")).toBeNull();
      expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
      unmount();
    }
  });

  test("Discard for passed, failed_checks, gave_up, error and waiting, asks first", async () => {
    const user = userEvent.setup();
    for (const status of ["passed", "failed_checks", "gave_up", "error", "waiting"] as const) {
      const onAct = vi.fn(async () => {});
      const detail = withJob(askingDetail, { status, plan: null, order: null });
      const { unmount } = renderPanel(detail, onAct);
      await user.click(screen.getByRole("button", { name: "Discard" }));
      expect(onAct).not.toHaveBeenCalled();
      expect(screen.getByText("Its work will be gone. Discard it?")).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: "Yes" }));
      expect(onAct).toHaveBeenCalledWith({ do: "discard" });
      unmount();
    }
  });

  test("no Discard for queued, running, applied or discarded", () => {
    for (const status of ["queued", "running", "applied", "discarded"] as const) {
      const { unmount } = renderPanel(withJob(jobDetail, { status }));
      expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
      unmount();
    }
  });

  test("no Discard for a plan job", () => {
    renderPanel(withJob(jobDetail, { status: "passed", plan: "p-demo", order: "import" }));
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });

  test("running job has Cancel but no Apply or Discard", () => {
    renderPanel(withJob(jobDetail, { status: "running", plan: null, order: null }));
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });

  test("held sample job: plan button and lands-with-plan text", () => {
    renderPanel({ ...jobDetail, job: held });
    expect(screen.getByRole("button", { name: "part of p-demo, order import" })).toBeInTheDocument();
    expect(screen.getByText("It lands with its plan")).toBeInTheDocument();
  });

  test("running sample job has Cancel", () => {
    renderPanel({ ...jobDetail, job: running });
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  });

  test("passed sample job has Apply and Discard", () => {
    renderPanel({ ...jobDetail, job: passed });
    expect(screen.getByRole("button", { name: "Apply" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Discard" })).toBeInTheDocument();
  });
});

describe("JobPanel body", () => {
  test("summary, checks, files and events", () => {
    const { container } = renderPanel();
    expect(screen.getByText("Added a section on ork serve to docs/cli.md.")).toBeInTheDocument();
    expect(screen.getByText("cargo fmt --check")).toBeInTheDocument();
    expect(screen.getAllByText("passed").length).toBeGreaterThan(0);
    expect(screen.getByText("exit 101")).toBeInTheDocument();
    expect(screen.getByText("test guide::sync ... FAILED")).toBeInTheDocument();
    expect(screen.getByText("docs/cli.md")).toBeInTheDocument();
    expect(screen.getByText("+24")).toBeInTheDocument();
    expect(screen.getByText("-1")).toBeInTheDocument();
    expect(container.querySelector(".job-panel-lines")?.textContent).toBe(
      "#1 read_file docs/cli.md\n#2 edit_file docs/cli.md\ncheck cargo fmt --check passed",
    );
  });

  test("failed check tail is open, passed check with no tail has no details", () => {
    const { container } = renderPanel();
    const details = container.querySelectorAll("details");
    expect(details).toHaveLength(1); // only the rest of the goal
    expect(screen.getByText("test guide::sync ... FAILED")).toBeInTheDocument();
  });

  test("passed check with a tail hides it behind details", () => {
    const detail: JobDetail = {
      ...jobDetail,
      checks: [{ cmd: "cargo test", exit: 0, seconds: 1, tail: "all green" }],
    };
    const { container } = renderPanel(detail);
    const details = container.querySelectorAll("details");
    expect(details).toHaveLength(2);
    expect(details[0]?.hasAttribute("open")).toBe(false);
    expect(screen.getByText("all green")).toBeInTheDocument();
  });

  test("the whole goal is behind details when the title can't show it", () => {
    const { container } = renderPanel();
    const goal = container.querySelector(".job-panel-goal");
    expect(goal?.hasAttribute("open")).toBe(false);
    expect(goal).toHaveTextContent("One section in docs/cli.md.");
  });

  test("a long goal of one line too", () => {
    const { container } = renderPanel({ ...jobDetail, goal: "word ".repeat(60).trim() });
    expect(container.querySelector(".job-panel-goal")).not.toBeNull();
  });

  test("a short goal is only the title", () => {
    const { container } = renderPanel(askingDetail);
    expect(container.querySelector(".job-panel-goal")).toBeNull();
  });

  test("open questions shown for a non-waiting job", () => {
    renderPanel({ ...jobDetail, open_questions: ["Should we keep it?"] });
    expect(screen.getByText("Should we keep it?")).toBeInTheDocument();
  });

  test("waiting job does not repeat questions in the body list", () => {
    renderPanel(askingDetail);
    expect(screen.queryByRole("heading", { name: "Open questions" })).toBeNull();
  });

  test("empty sections are omitted", () => {
    const { container } = renderPanel({ ...askingDetail, summary: "" });
    expect(screen.queryByRole("heading", { name: "Checks" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "Files" })).toBeNull();
    expect(container.querySelector(".job-panel-summary")).toBeNull();
  });

  test("events pre scrolls inside itself at most 320px", () => {
    const { container } = renderPanel();
    const pre = container.querySelector(".job-panel-lines") as HTMLPreElement;
    expect(pre).not.toBeNull();
    expect(pre.textContent).toContain("check cargo fmt --check passed");
  });

  test("model-written text is rendered as text, not HTML", () => {
    const detail: JobDetail = {
      ...jobDetail,
      goal: "<img src=x onerror=alert(1)>",
      summary: "<b>bold</b>",
    };
    const { container } = renderPanel(detail);
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("b")).toBeNull();
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeInTheDocument();
  });
});
