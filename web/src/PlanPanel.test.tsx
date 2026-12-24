import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PlanPanel } from "./PlanPanel";
import { planDetail } from "./sample";
import type { OrderNode, PlanAction, PlanDetail, PlanFindingView, PlanStatus } from "./types";

function withPlan(patch: Partial<PlanDetail["plan"]>, rest: Partial<PlanDetail> = {}): PlanDetail {
  return { ...planDetail, ...rest, plan: { ...planDetail.plan, ...patch } };
}

function withOrder(patch: Partial<OrderNode>): PlanDetail {
  return withPlan(
    {},
    {
      orders: planDetail.orders.map((order) =>
        order.id === "import" ? { ...order, ...patch } : order,
      ),
    },
  );
}

function setup(detail: PlanDetail, selected: string | null = null) {
  const acts: PlanAction[] = [];
  const onAct = (a: PlanAction) => {
    acts.push(a);
    return Promise.resolve();
  };
  const opened: string[] = [];
  const onOpenJob = (id: string) => {
    opened.push(id);
  };
  const view = render(
    <PlanPanel
      detail={detail}
      graph={<div data-testid="graph">graph</div>}
      selected={selected}
      onAct={onAct}
      onOpenJob={onOpenJob}
    />,
  );
  return { acts, opened, view };
}

const finding: PlanFindingView = {
  number: 1,
  order: "parser",
  path: "src/parser.rs",
  line: 42,
  what: "A quoted field can swallow the rest of the file.",
  case: "The input \"a,\"b\" parses as one field, then the next line is lost.",
  outcome: "fixing",
};

describe("PlanPanel findings", () => {
  test("shows each finding with its piece, where it is, and the case behind a tap", async () => {
    const user = userEvent.setup();
    setup({ ...planDetail, findings: [finding] });
    expect(screen.getByRole("heading", { name: "What a second model found" })).toBeInTheDocument();
    expect(screen.getByText("parser · src/parser.rs:42")).toBeInTheDocument();
    expect(screen.getByText("A quoted field can swallow the rest of the file.")).toBeInTheDocument();
    const details = screen.getByText("The case").closest("details");
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute("open");
    expect(details).toHaveTextContent("The input");
    await user.click(screen.getByText("The case"));
    expect(details).toHaveAttribute("open");
  });

  test("shows the outcome words, and none when there is no outcome", () => {
    setup({
      ...planDetail,
      findings: [
        { ...finding, number: 1, outcome: "fixed" },
        { ...finding, number: 2, outcome: "not_fixed" },
        { ...finding, number: 3, outcome: "unproved" },
        { ...finding, number: 4, outcome: null },
      ],
    });
    expect(screen.getByText("Fixed, with a test")).toBeInTheDocument();
    expect(screen.getByText("A test shows it, but the fix didn't work.")).toBeInTheDocument();
    expect(screen.getByText("Couldn't be proved")).toBeInTheDocument();
    expect(screen.queryByText("A test shows it. Being fixed.")).toBeNull();
  });

  test("no findings and reviewed says a second model found nothing", () => {
    setup({ ...planDetail, findings: [], reviewed: true });
    expect(screen.getByRole("heading", { name: "What a second model found" })).toBeInTheDocument();
    expect(screen.getByText("A second model read it and found nothing.")).toBeInTheDocument();
  });

  test("no findings and not reviewed shows no section at all", () => {
    setup({ ...planDetail, findings: [], reviewed: false });
    expect(screen.queryByRole("heading", { name: "What a second model found" })).toBeNull();
    expect(screen.queryByText("A second model read it and found nothing.")).toBeNull();
  });

  test("pieces no second model read are counted, and it doesn't say nothing was found", () => {
    setup({ ...planDetail, findings: [], reviewed: false, unreviewed: ["parser", "writer"] });
    expect(screen.getByText("2 pieces weren't read by a second model.")).toBeInTheDocument();
    expect(screen.queryByText("A second model read it and found nothing.")).toBeNull();
  });

  test("a finding for an unknown piece still shows its what", () => {
    setup({ ...planDetail, findings: [{ ...finding, order: "ghost" }] });
    expect(screen.getByText("A quoted field can swallow the rest of the file.")).toBeInTheDocument();
  });
});

describe("PlanPanel as a whole", () => {
  test("a plan that waits for itself, with no order held, is tried again without one", async () => {
    const waits = {
      ...planDetail,
      plan: { ...planDetail.plan, reason: "environment: cargo test exited 1" },
      orders: planDetail.orders.map((order) =>
        order.status === "held" ? { ...order, status: "pending" as const } : order,
      ),
    };
    const onAct = vi.fn().mockResolvedValue(undefined);
    render(
      <PlanPanel detail={waits} graph={null} selected={null} onAct={onAct} onOpenJob={vi.fn()} />,
    );
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(onAct).toHaveBeenCalledWith({ do: "retry" });
  });
});

describe("PlanPanel header", () => {
  test("name, pill and the progress sentence", () => {
    setup(planDetail);
    expect(screen.getByRole("heading", { name: "csv-import" })).toBeInTheDocument();
    expect(screen.getByText("needs you")).toHaveClass("pill-accent");
    expect(
      screen.getByText("1 of 3 pieces done. 1 working, 1 stuck."),
    ).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Pieces done" })).toHaveAttribute(
      "aria-valuenow",
      "1",
    );
    expect(screen.getByRole("progressbar", { name: "Pieces done" })).toHaveAttribute(
      "aria-valuemax",
      "3",
    );
    expect(screen.queryByText("1 of 3 merged")).toBeNull();
  });

  test("falls back to the id when there is no name", () => {
    setup(withPlan({ name: null }));
    expect(screen.getByRole("heading", { name: "p-demo" })).toBeInTheDocument();
  });

  test("an error gives its reason as a sentence; a waiting plan leaves it to its pieces", () => {
    const { view } = setup(withPlan({ status: "error", reason: "error" }));
    expect(screen.getByText("It couldn't run.")).toBeInTheDocument();
    view.unmount();

    setup(withPlan({ status: "waiting", reason: "held: import" }));
    expect(document.querySelector(".plan-panel-head")).not.toHaveTextContent("held: import");
    expect(screen.getByText("held: import")).toBeInTheDocument();
  });

  test("Details starts closed and holds the branch and one check per line", async () => {
    const user = userEvent.setup();
    setup(withPlan({}, { checks: ["cargo test", "cargo fmt --check"] }));
    const details = screen.getByText("Details").closest("details");
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute("open");
    expect(within(details!).getByText("ork/p-demo")).toBeInTheDocument();
    expect(within(details!).getByText("Checked after each piece:")).toBeInTheDocument();
    expect(within(details!).getByText("cargo test")).toBeInTheDocument();
    expect(within(details!).getByText("cargo fmt --check")).toBeInTheDocument();
    expect(within(details!).getByText("p-demo")).toBeInTheDocument();
    await user.click(screen.getByText("Details"));
    expect(details).toHaveAttribute("open");
  });

  test("the graph has its plain instruction", () => {
    setup(planDetail);
    expect(screen.getByText("Each box is a piece. Tap one to see it.")).toBeInTheDocument();
    expect(screen.getByTestId("graph")).toBeInTheDocument();
  });

  test("once it ended, its width in Details counts only pieces with a job", () => {
    const detail = withPlan(
      { status: "done" },
      {
        width: { wall_s: 840, job_s: 1872, average: 2.2, share_3: 0.52 },
        orders: [
          ...planDetail.orders,
          {
            id: "docs",
            goal: "Write the docs",
            needs: [],
            status: "dropped",
            job: null,
            role: null,
            reason: null,
            detail: null,
            recovered: 0,
            refused_writes: [],
          },
        ],
      },
    );
    setup(detail);
    expect(
      screen.getByText(
        "3 pieces in 14.0 min · 31.2 min of work · 2.2 at once · 3 or more for 52%",
      ),
    ).toBeInTheDocument();
  });
});

describe("PlanPanel moves", () => {
  test("done: Apply with the landing mode", async () => {
    const user = userEvent.setup();
    const { acts } = setup(withPlan({ status: "done" }));
    const select = screen.getByLabelText("How it lands");
    expect(select).toHaveValue("merge");
    expect(
      screen.getByText("All of it is checked. Apply puts it on the branch you're on."),
    ).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "merge commit" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "one commit" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "uncommitted changes" })).toBeInTheDocument();
    await user.selectOptions(select, "squash");
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(acts).toEqual([{ do: "apply", mode: "squash", force: false }]);
  });

  test("running: Cancel asks first", async () => {
    const user = userEvent.setup();
    const { acts } = setup(withPlan({ status: "running" }));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByText("Stop the plan and its pieces? Their work stays.")).toBeInTheDocument();
    expect(acts).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(acts).toEqual([{ do: "cancel" }]);
  });

  test("waiting: Cancel and Discard, each asking first", async () => {
    const user = userEvent.setup();
    const { acts } = setup(withPlan({ status: "waiting" }));
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(
      screen.getByText("The plan's branch and its pieces' work will be gone. Discard it?"),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(acts).toEqual([{ do: "discard" }]);
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  });

  test("stopped: Discard and the resume line", () => {
    setup(withPlan({ status: "stopped" }));
    expect(screen.getByRole("button", { name: "Discard" })).toBeInTheDocument();
    expect(
      screen.getByText("Its process is gone: ork plan run --resume p-demo carries on."),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
  });

  test("applied and discarded: no moves", () => {
    for (const status of ["applied", "discarded"] as PlanStatus[]) {
      const { view } = setup(withPlan({ status }));
      expect(screen.queryByRole("button", { name: "Apply" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
      view.unmount();
    }
  });
});

describe("PlanPanel pieces", () => {
  test("with none picked, every piece that needs you is above the graph", () => {
    const detail = withPlan(
      { status: "running" },
      {
        orders: [
          ...planDetail.orders,
          {
            id: "docs",
            goal: "Write the docs",
            needs: [],
            status: "waiting",
            job: "ffff",
            role: "muse",
            reason: null,
            detail: "Should the old name still be read?",
            recovered: 0,
            refused_writes: [],
          },
        ],
      },
    );
    setup(detail);
    const graph = screen.getByTestId("graph");
    const importCard = screen.getByRole("article", { name: "order import" });
    const docsCard = screen.getByRole("article", { name: "order docs" });
    expect(importCard.compareDocumentPosition(graph) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(docsCard.compareDocumentPosition(graph) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByRole("article", { name: "order parser" })).toBeNull();
  });

  test("a picked ordinary piece is below the graph; a stuck one stays above and is never twice", () => {
    const { view } = setup(planDetail, "parser");
    const graph = screen.getByTestId("graph");
    const picked = screen.getByRole("article", { name: "order parser" });
    expect(graph.compareDocumentPosition(picked) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getAllByRole("article", { name: "order import" })).toHaveLength(1);
    view.unmount();

    setup(planDetail, "import");
    const stuck = screen.getAllByRole("article", { name: "order import" });
    expect(stuck).toHaveLength(1);
    expect(
      stuck[0]!.compareDocumentPosition(screen.getByTestId("graph")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(screen.queryByRole("article", { name: "order parser" })).toBeNull();
  });

  test("a piece shows its id, pill, goal, dependencies, reason sentence, detail and job", async () => {
    const user = userEvent.setup();
    const { opened } = setup(planDetail, "import");
    const card = screen.getByRole("article", { name: "order import" });
    expect(within(card).getByText("import")).toBeInTheDocument();
    expect(within(card).getByText("stuck")).toHaveClass("pill-bad");
    expect(within(card).getByText("Use the parser in the import command")).toBeInTheDocument();
    expect(within(card).getByText("Comes after: types, parser")).toBeInTheDocument();
    expect(
      within(card).getByText("It changed the same lines as another piece."),
    ).toBeInTheDocument();
    expect(within(card).queryByText("conflict")).toBeNull();
    const full = within(card).getByText("What went wrong, in full").closest("details");
    expect(full).toHaveAttribute("open");
    expect(
      within(card).getByText("src/import.rs conflicts with what parser merged"),
    ).toBeInTheDocument();
    await user.click(within(card).getByRole("button", { name: "See its work" }));
    expect(opened).toEqual(["dddd"]);
  });

  test("a long error starts closed, while a short one starts open", () => {
    const { view } = setup(withOrder({ detail: "x".repeat(300) }), "import");
    expect(screen.getByText("What went wrong, in full").closest("details")).not.toHaveAttribute(
      "open",
    );
    view.unmount();
    setup(withOrder({ detail: "x".repeat(299) }), "import");
    expect(screen.getByText("What went wrong, in full").closest("details")).toHaveAttribute(
      "open",
    );
  });

  test("a detail that's only a code is said as a sentence", () => {
    setup(withOrder({ reason: "gave_up", detail: "max_turns" }), "import");
    expect(screen.getByText("It used up its turns before it was finished.")).toBeInTheDocument();
    expect(screen.queryByText("max_turns")).toBeNull();
    expect(screen.queryByText("What went wrong, in full")).toBeNull();
  });

  test("what throws work away comes after the pieces", () => {
    setup(withPlan({ status: "waiting" }));
    const piece = screen.getByRole("article", { name: "order import" });
    const discard = screen.getByRole("button", { name: "Discard" });
    expect(piece.compareDocumentPosition(discard) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  test("a waiting piece says its job asks and opens it", async () => {
    const user = userEvent.setup();
    const detail = withPlan(
      { status: "running" },
      {
        orders: [
          {
            id: "docs",
            goal: "Write the docs",
            needs: [],
            status: "waiting",
            job: "ffff",
            role: "muse",
            reason: null,
            detail: "Should the old name still be read?",
            recovered: 0,
            refused_writes: [],
          },
        ],
      },
    );
    const { opened } = setup(detail, "docs");
    expect(screen.getByText("It asks you something")).toBeInTheDocument();
    expect(screen.getByText("Should the old name still be read?")).toBeInTheDocument();
    expect(screen.queryByText("What went wrong, in full")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Answer it" }));
    expect(opened).toEqual(["ffff"]);
  });

  test("Drop asks first and sends the piece", async () => {
    const user = userEvent.setup();
    const { acts } = setup(planDetail, "import");
    await user.click(screen.getByRole("button", { name: "Drop" }));
    expect(screen.getByText("Drop this piece and what needs it?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(acts).toEqual([{ do: "drop", order: "import" }]);
  });

  test("no order moves while the plan is done", () => {
    setup(withPlan({ status: "done" }), "import");
    expect(screen.queryByRole("button", { name: "Drop" })).toBeNull();
    expect(screen.queryByRole("form", { name: "Try again" })).toBeNull();
  });

  test("a merged piece has no Drop", () => {
    setup(planDetail, "types");
    const card = screen.getByRole("article", { name: "order types" });
    expect(within(card).queryByRole("button", { name: "Drop" })).toBeNull();
  });
});

describe("PlanPanel retry", () => {
  test("refused files start checked, and unchecking one leaves it out of the action", async () => {
    const user = userEvent.setup();
    const { acts } = setup(
      withOrder({
        reason: "failed_checks",
        refused_writes: ["src/import.rs", "docs/a/very/long/path/that/must/wrap/import.md"],
      }),
      "import",
    );
    const box = screen.getByRole("region", { name: "Files outside its scope" });
    expect(box).toHaveTextContent("It wanted to change files it wasn't allowed to");
    const first = screen.getByRole("checkbox", { name: "src/import.rs" });
    const second = screen.getByRole("checkbox", {
      name: "docs/a/very/long/path/that/must/wrap/import.md",
    });
    expect(first).toBeChecked();
    expect(second).toBeChecked();
    await user.click(first);
    await user.click(screen.getByRole("button", { name: "Allow these and go on" }));
    expect(acts).toEqual([
      {
        do: "retry",
        order: "import",
        scope: ["docs/a/very/long/path/that/must/wrap/import.md"],
        keep: true,
      },
    ]);
  });

  test("unchecking every refused file disables allowing them", async () => {
    const user = userEvent.setup();
    setup(withOrder({ refused_writes: ["src/import.rs"] }), "import");
    const allow = screen.getByRole("button", { name: "Allow these and try again" });
    expect(allow).toBeEnabled();
    await user.click(screen.getByRole("checkbox", { name: "src/import.rs" }));
    expect(allow).toBeDisabled();
  });

  test("a passed job allows refused files without keep", async () => {
    const user = userEvent.setup();
    const { acts } = setup(
      withOrder({ reason: "conflict", refused_writes: ["src/import.rs", "docs/import.md"] }),
      "import",
    );
    await user.click(screen.getByRole("button", { name: "Allow these and try again" }));
    expect(acts).toEqual([
      { do: "retry", order: "import", scope: ["src/import.rs", "docs/import.md"] },
    ]);
  });

  test("there is no refused-file box without refused files", () => {
    setup(planDetail, "import");
    expect(screen.queryByText("It wanted to change files it wasn't allowed to")).toBeNull();
    expect(screen.queryByRole("button", { name: /Allow these/ })).toBeNull();
  });

  test("failed jobs offer keep and passed jobs offer merging the same job", async () => {
    const user = userEvent.setup();
    for (const reason of ["failed_checks", "gave_up", "error"]) {
      const { acts, view } = setup(withOrder({ reason }), "import");
      expect(screen.getByRole("checkbox", { name: "Go on from its last work" })).toBeInTheDocument();
      expect(screen.queryByRole("checkbox", { name: "Merge the same job again" })).toBeNull();
      await user.click(screen.getByRole("checkbox", { name: "Go on from its last work" }));
      await user.click(screen.getByRole("button", { name: "Retry" }));
      expect(acts).toEqual([{ do: "retry", order: "import", keep: true }]);
      view.unmount();
    }
    for (const reason of ["conflict", "plan_checks", "verifier", "environment"]) {
      const { view } = setup(withOrder({ reason }), "import");
      expect(screen.getByRole("checkbox", { name: "Merge the same job again" })).toBeInTheDocument();
      expect(screen.queryByRole("checkbox", { name: "Go on from its last work" })).toBeNull();
      view.unmount();
    }
  });

  test("sends only the order when nothing was given", async () => {
    const user = userEvent.setup();
    const { acts } = setup(planDetail, "import");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(acts).toEqual([{ do: "retry", order: "import" }]);
  });

  test("sends context and role when given", async () => {
    const user = userEvent.setup();
    const { acts } = setup(planDetail, "import");
    await user.type(screen.getByLabelText("What to do differently"), "keep the old name");
    await user.type(screen.getByLabelText("Role"), "merc");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(acts).toEqual([
      { do: "retry", order: "import", context: "keep the old name", role: "merc" },
    ]);
  });

  test("the same-job checkbox disables the other two and sends same_job", async () => {
    const user = userEvent.setup();
    const { acts } = setup(planDetail, "import");
    const context = screen.getByLabelText("What to do differently");
    const role = screen.getByLabelText("Role");
    await user.type(context, "something");
    await user.click(screen.getByLabelText("Merge the same job again"));
    expect(context).toBeDisabled();
    expect(role).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(acts).toEqual([{ do: "retry", order: "import", same_job: true }]);
  });

  test("what was typed and checked survives new detail props, and goes when another order is picked", async () => {
    const user = userEvent.setup();
    const acts: PlanAction[] = [];
    const onAct = (a: PlanAction) => {
      acts.push(a);
      return Promise.resolve();
    };
    const starting = withOrder({
      reason: "failed_checks",
      refused_writes: ["src/import.rs", "docs/import.md"],
    });
    const { rerender } = render(
      <PlanPanel
        detail={starting}
        graph={null}
        selected="import"
        onAct={onAct}
        onOpenJob={() => {}}
      />,
    );
    await user.type(screen.getByLabelText("What to do differently"), "keep it");
    await user.click(screen.getByRole("checkbox", { name: "Go on from its last work" }));
    await user.click(screen.getByRole("checkbox", { name: "src/import.rs" }));
    rerender(
      <PlanPanel
        detail={withOrder({
          reason: "failed_checks",
          refused_writes: ["src/import.rs", "docs/import.md"],
        })}
        graph={null}
        selected="import"
        onAct={onAct}
        onOpenJob={() => {}}
      />,
    );
    expect(screen.getByLabelText("What to do differently")).toHaveValue("keep it");
    expect(screen.getByRole("checkbox", { name: "Go on from its last work" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "src/import.rs" })).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: "docs/import.md" })).toBeChecked();

    const other = withPlan(
      { status: "running" },
      {
        orders: [
          planDetail.orders[2]!,
          {
            id: "docs",
            goal: "Write the docs",
            needs: [],
            status: "held",
            job: "ffff",
            role: "muse",
            reason: "conflict",
            detail: null,
            recovered: 0,
            refused_writes: [],
          },
        ],
      },
    );
    rerender(
      <PlanPanel
        detail={other}
        graph={null}
        selected="docs"
        onAct={onAct}
        onOpenJob={() => {}}
      />,
    );
    const docsCard = screen.getByRole("article", { name: "order docs" });
    expect(within(docsCard).getByLabelText("What to do differently")).toHaveValue("");
    expect(
      within(docsCard).getByRole("checkbox", { name: "Merge the same job again" }),
    ).not.toBeChecked();
    expect(
      within(docsCard).queryByRole("checkbox", { name: "Go on from its last work" }),
    ).toBeNull();
  });

  test("a failed retry shows the error", async () => {
    const user = userEvent.setup();
    render(
      <PlanPanel
        detail={planDetail}
        graph={null}
        selected="import"
        onAct={() => Promise.reject(new Error("nope"))}
        onOpenJob={() => {}}
      />,
    );
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("nope");
    });
  });
});
