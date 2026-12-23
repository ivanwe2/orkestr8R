import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PlanPanel } from "./PlanPanel";
import { planDetail } from "./sample";
import type { PlanAction, PlanDetail, PlanStatus } from "./types";

function withPlan(patch: Partial<PlanDetail["plan"]>, rest: Partial<PlanDetail> = {}): PlanDetail {
  return { ...planDetail, ...rest, plan: { ...planDetail.plan, ...patch } };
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
  test("name, pill, merged count, branch and checks", () => {
    setup(planDetail);
    expect(screen.getByRole("heading", { name: "csv-import" })).toBeInTheDocument();
    expect(screen.getByText("waiting")).toHaveClass("pill-accent");
    expect(screen.getByText("1 of 3 merged")).toBeInTheDocument();
    expect(screen.getByText("ork/p-demo")).toBeInTheDocument();
    expect(screen.getByText(/cargo test/)).toBeInTheDocument();
  });

  test("falls back to the id when there is no name", () => {
    setup(withPlan({ name: null }));
    expect(screen.getByRole("heading", { name: "p-demo" })).toBeInTheDocument();
  });

  test("shows the reason when it has one", () => {
    setup(withPlan({ status: "error", reason: "order import failed" }));
    expect(screen.getByText("order import failed")).toBeInTheDocument();
  });

  test("the graph goes under the header", () => {
    setup(planDetail);
    expect(screen.getByTestId("graph")).toBeInTheDocument();
  });

  test("once it ended, its width, counting only orders with a job", () => {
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
        "3 orders in 14.0 min · 31.2 min of work · 2.2 at once · 3 or more for 52%",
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
    expect(screen.getByText("Stop the plan and its jobs? Their work stays.")).toBeInTheDocument();
    expect(acts).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(acts).toEqual([{ do: "cancel" }]);
  });

  test("waiting: Cancel and Discard, each asking first", async () => {
    const user = userEvent.setup();
    const { acts } = setup(withPlan({ status: "waiting" }));
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(
      screen.getByText("The plan's branch and its jobs' work will be gone. Discard it?"),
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

describe("PlanPanel orders", () => {
  test("with none picked, every held or waiting order, one under the other", () => {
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
    expect(screen.getByText("import")).toBeInTheDocument();
    expect(screen.getByText("docs")).toBeInTheDocument();
    expect(screen.queryByText("parser")).toBeNull();
  });

  test("the picked order shows its id, pill, goal, needs, reason, detail and job", async () => {
    const user = userEvent.setup();
    const { opened } = setup(planDetail, "import");
    expect(screen.getByText("import")).toBeInTheDocument();
    expect(screen.getByText("held")).toHaveClass("pill-accent");
    expect(screen.getByText("Use the parser in the import command")).toBeInTheDocument();
    expect(screen.getByText(/types, parser/)).toBeInTheDocument();
    expect(screen.getByText("conflict")).toBeInTheDocument();
    expect(screen.getByText("src/import.rs conflicts with what parser merged")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "job dddd" }));
    expect(opened).toEqual(["dddd"]);
  });

  test("a waiting order says its job asks and opens it", async () => {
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
    expect(screen.getByText("Its job asks you something")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Answer it" }));
    expect(opened).toEqual(["ffff"]);
  });

  test("Drop asks first and sends the order", async () => {
    const user = userEvent.setup();
    const { acts } = setup(planDetail, "import");
    await user.click(screen.getByRole("button", { name: "Drop" }));
    expect(screen.getByText("Drop this order and what needs it?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(acts).toEqual([{ do: "drop", order: "import" }]);
  });

  test("no order moves while the plan is done", () => {
    setup(withPlan({ status: "done" }), "import");
    expect(screen.queryByRole("button", { name: "Drop" })).toBeNull();
    expect(screen.queryByRole("form", { name: "Try again" })).toBeNull();
  });

  test("a merged order has no Drop", () => {
    setup(planDetail, "types");
    expect(screen.queryByRole("button", { name: "Drop" })).toBeNull();
  });
});

describe("PlanPanel retry", () => {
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

  test("what was typed survives new detail props, and goes when another order is picked", async () => {
    const user = userEvent.setup();
    const acts: PlanAction[] = [];
    const onAct = (a: PlanAction) => {
      acts.push(a);
      return Promise.resolve();
    };
    const { rerender } = render(
      <PlanPanel
        detail={planDetail}
        graph={null}
        selected="import"
        onAct={onAct}
        onOpenJob={() => {}}
      />,
    );
    await user.type(screen.getByLabelText("What to do differently"), "keep it");
    rerender(
      <PlanPanel
        detail={{ ...planDetail }}
        graph={null}
        selected="import"
        onAct={onAct}
        onOpenJob={() => {}}
      />,
    );
    expect(screen.getByLabelText("What to do differently")).toHaveValue("keep it");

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
    expect(screen.getByLabelText("What to do differently")).toHaveValue("");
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
