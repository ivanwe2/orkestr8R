import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ScoreTable } from "./ScoreTable";
import { scoreboard } from "./sample";
import type { ScoreRow } from "./types";

function score(overrides: Partial<ScoreRow>): ScoreRow {
  return {
    key: "muse-agents @ box",
    kind: null,
    n: 10,
    first_try: 0.8,
    passed: 0.9,
    applied: 0.5,
    avg_minutes: 2.25,
    cost: null,
    errors: 0,
    few: false,
    ...overrides,
  };
}

describe("ScoreTable", () => {
  test("shows the all-kinds row and its formatted numbers", () => {
    render(<ScoreTable rows={scoreboard.rows} />);

    const table = screen.getByRole("table", { name: "Scoreboard" });
    const row = within(table).getByRole("row", { name: /muse-agents/ });
    expect(row).toHaveTextContent("box");
    expect(row).toHaveTextContent("33");
    expect(row).toHaveTextContent("94%");
    expect(row).toHaveTextContent("21%");
    expect(row).toHaveTextContent("4.7");
    expect(row).toHaveTextContent("3");
    expect(screen.getByText("~ fewer than 10 jobs: too few to trust")).toHaveClass(
      "score-table-note",
    );
    expect(screen.queryByText("test")).not.toBeInTheDocument();
  });

  test("expands and collapses the rows for that key's kinds", async () => {
    const user = userEvent.setup();
    render(<ScoreTable rows={scoreboard.rows} />);
    const button = screen.getByRole("button", { name: "Show kinds for muse-agents @ box" });
    expect(button).toHaveAttribute("aria-expanded", "false");

    await user.click(button);
    expect(button).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("row", { name: /test/ });
    expect(detail).toHaveTextContent("4");
    expect(detail).toHaveTextContent("~100%");
    expect(detail).toHaveTextContent("1.2");
    expect(within(detail).getAllByText("-")).toHaveLength(3);

    await user.click(screen.getByRole("button", { name: "Hide kinds for muse-agents @ box" }));
    expect(screen.queryByText("test")).not.toBeInTheDocument();
  });

  test("puts the most jobs first and only opens the selected key", async () => {
    const user = userEvent.setup();
    const rows = [
      score({ key: "small/model @ one", n: 2 }),
      score({ key: "small/model @ one", kind: "fix", n: 2 }),
      score({ key: "large/model @ two", n: 20 }),
      score({ key: "large/model @ two", kind: "feature", n: 20 }),
    ];
    render(<ScoreTable rows={rows} />);

    const buttons = screen.getAllByRole("button");
    expect(buttons[0]).toHaveAccessibleName("Show kinds for large/model @ two");
    expect(buttons[1]).toHaveAccessibleName("Show kinds for small/model @ one");
    expect(screen.getByRole("button", { name: "Show kinds for large/model @ two" })).toHaveTextContent(
      "model",
    );
    expect(screen.getByText("two")).toBeInTheDocument();

    await user.click(buttons[0]!);
    expect(screen.getByText("feature")).toBeInTheDocument();
    expect(screen.queryByText("fix")).not.toBeInTheDocument();
  });

  test("marks every uncertain rate and formats missing values", () => {
    render(
      <ScoreTable
        rows={[
          score({
            few: true,
            first_try: null,
            passed: 0.25,
            applied: 0.5,
            avg_minutes: null,
            cost: 0.0033,
            errors: 2,
          }),
        ]}
      />,
    );
    const row = screen.getByRole("row", { name: /muse-agents/ });
    expect(row).toHaveTextContent("~25%");
    expect(row).toHaveTextContent("~50%");
    expect(row).toHaveTextContent("$0.0033");
    expect(row).toHaveTextContent("2");
    expect(within(row).getAllByText("-")).toHaveLength(2);
  });

  test("has an empty state", () => {
    render(<ScoreTable rows={[]} />);
    expect(screen.getByText("No finished jobs yet.")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });
});
