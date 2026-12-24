import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Servers } from "./Servers";
import type { ServerRow } from "./types";

const box: ServerRow = { name: "box", place: "local", running: 2, drained: false };
const cloud: ServerRow = { name: "openrouter", place: "cloud", running: 1, drained: false };

describe("Servers", () => {
  test("gives a machine back after asking once", async () => {
    const onAct = vi.fn().mockResolvedValue(undefined);
    render(<Servers servers={[box, cloud]} onAct={onAct} />);

    expect(screen.getByText("2 jobs working")).toBeInTheDocument();
    expect(screen.queryByText("openrouter")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Give it back" }));
    expect(screen.getByText(/Nothing new starts on box/)).toBeInTheDocument();
    expect(onAct).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: /^yes/i }));

    expect(onAct).toHaveBeenCalledWith("box", { on: true, now: true });
  });

  test("a machine that was given back can be used again, at once", async () => {
    const onAct = vi.fn().mockResolvedValue(undefined);
    render(
      <Servers
        servers={[
          { ...box, running: 0, drained: true },
          { ...cloud, drained: true },
        ]}
        onAct={onAct}
      />,
    );

    expect(screen.getByText("Given back: ork leaves it alone")).toBeInTheDocument();
    expect(screen.getByText("Given back, 1 job still finishing")).toBeInTheDocument();
    const again = screen.getAllByRole("button", { name: "Use it again" });
    await userEvent.click(again[0]!);

    expect(onAct).toHaveBeenCalledWith("box", { on: false, now: false });
  });

  test("shows nothing without a machine of your own", () => {
    const { container } = render(<Servers servers={[cloud]} onAct={vi.fn()} />);
    expect(container).toBeEmptyDOMElement();
  });
});
