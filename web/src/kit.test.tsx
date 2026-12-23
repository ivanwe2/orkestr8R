import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ActButton, Meter, Pill, Progress } from "./kit";

describe("Pill", () => {
  test("says a state in the page's words", () => {
    const { rerender } = render(<Pill status="failed_checks" />);
    expect(screen.getByText("stuck")).toBeInTheDocument();
    rerender(<Pill status="running" />);
    expect(screen.getByText("working")).toBeInTheDocument();
    rerender(<Pill status="merged" />);
    expect(screen.getByText("done")).toBeInTheDocument();
  });

  test("one look per word: stuck is red, needs you is amber, done is quiet", () => {
    const { rerender } = render(<Pill status="held" />);
    for (const status of ["held", "failed_checks", "gave_up", "error"] as const) {
      rerender(<Pill status={status} />);
      expect(screen.getByText("stuck")).toHaveClass("pill-bad");
    }
    for (const status of ["passed", "merged"] as const) {
      rerender(<Pill status={status} />);
      expect(screen.getByText("done")).toHaveClass("pill-green", "pill-quiet");
    }
    rerender(<Pill status="waiting" />);
    expect(screen.getByText("needs you")).toHaveClass("pill-accent");
    rerender(<Pill status="done" />);
    expect(screen.getByText("ready")).toHaveClass("pill-green");
    expect(screen.getByText("ready")).not.toHaveClass("pill-quiet");
    rerender(<Pill status="queued" />);
    expect(screen.getByText("waiting")).toHaveClass("pill-muted");
  });

  test("a running status has a pulsing dot", () => {
    const { container, rerender } = render(<Pill status="running" />);
    expect(container.querySelector(".pill-dot")).not.toBeNull();
    rerender(<Pill status="passed" />);
    expect(container.querySelector(".pill-dot")).toBeNull();
  });
});

describe("Progress", () => {
  test("a sentence, and a bar that's as full as the work is", () => {
    const { container, rerender } = render(<Progress done={3} total={4} text="3 of 4 pieces done." />);
    expect(screen.getByText("3 of 4 pieces done.")).toBeInTheDocument();
    const bar = screen.getByRole("progressbar", { name: "Pieces done" });
    expect(bar).toHaveAttribute("aria-valuenow", "3");
    expect(bar).toHaveAttribute("aria-valuemax", "4");
    expect(container.querySelector(".progress-fill")).toHaveStyle({ width: "75%" });
    rerender(<Progress done={0} total={0} text="Nothing." />);
    expect(container.querySelector(".progress-fill")).toHaveStyle({ width: "0%" });
  });
});

describe("ActButton", () => {
  test("runs onAct on click", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    render(<ActButton label="Apply" onAct={onAct} />);
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(onAct).toHaveBeenCalledTimes(1);
  });

  test("with confirm, asks first and only Yes acts", async () => {
    const user = userEvent.setup();
    const onAct = vi.fn(async () => {});
    render(<ActButton label="Discard" onAct={onAct} confirm="Discard this job?" />);
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(onAct).not.toHaveBeenCalled();
    expect(screen.getByText("Discard this job?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "No" }));
    expect(onAct).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Discard" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Discard" }));
    await user.click(screen.getByRole("button", { name: "Yes" }));
    expect(onAct).toHaveBeenCalledTimes(1);
  });

  test("says LABEL… and is disabled while it runs", async () => {
    const user = userEvent.setup();
    let done: () => void = () => {};
    const onAct = () =>
      new Promise<void>((resolve) => {
        done = resolve;
      });
    render(<ActButton label="Apply" onAct={onAct} />);
    await user.click(screen.getByRole("button", { name: "Apply" }));
    const busy = screen.getByRole("button", { name: "Apply…" });
    expect(busy).toBeDisabled();
    done();
    await waitFor(() => expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled());
  });

  test("shows the error beside it until the next try", async () => {
    const user = userEvent.setup();
    let fail = true;
    const onAct = async () => {
      if (fail) throw new Error("branch is dirty");
    };
    render(<ActButton label="Apply" onAct={onAct} />);
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("branch is dirty");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  test("nothing is set after it's unmounted", async () => {
    const user = userEvent.setup();
    let reject: (e: Error) => void = () => {};
    const onAct = () =>
      new Promise<void>((_, r) => {
        reject = r;
      });
    const { unmount } = render(<ActButton label="Apply" onAct={onAct} />);
    await user.click(screen.getByRole("button", { name: "Apply" }));
    unmount();
    reject(new Error("late"));
    await Promise.resolve();
  });
});

describe("Meter", () => {
  test("has the meter role and its numbers", () => {
    render(<Meter value={5} max={10} label="speed" />);
    const meter = screen.getByRole("meter", { name: "speed" });
    expect(meter).toHaveAttribute("aria-valuemin", "0");
    expect(meter).toHaveAttribute("aria-valuemax", "10");
    expect(meter).toHaveAttribute("aria-valuenow", "5");
  });

  test("12 segments, lit up to value/max, the last two in accent", () => {
    const { container } = render(<Meter value={10} max={10} label="speed" />);
    const leds = container.querySelectorAll(".led");
    expect(leds).toHaveLength(12);
    expect(container.querySelectorAll(".led-on")).toHaveLength(10);
    expect(container.querySelectorAll(".led-accent")).toHaveLength(2);
  });

  test("at least one lit when value > 0, none when max is 0 or value is null", () => {
    const { container, rerender } = render(<Meter value={0.01} max={100} label="speed" />);
    expect(container.querySelectorAll(".led-on, .led-accent")).toHaveLength(1);
    rerender(<Meter value={5} max={0} label="speed" />);
    expect(container.querySelectorAll(".led-on, .led-accent")).toHaveLength(0);
    rerender(<Meter value={null} max={10} label="speed" />);
    expect(container.querySelectorAll(".led-on, .led-accent")).toHaveLength(0);
    expect(screen.getByRole("meter")).toHaveAttribute("aria-valuenow", "0");
  });
});
