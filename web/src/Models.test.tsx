import { render, screen, within } from "@testing-library/react";
import { Models } from "./Models";
import { state } from "./sample";
import type { ModelRow } from "./types";

function model(overrides: Partial<ModelRow>): ModelRow {
  return {
    model: "muse-agents",
    server: "box",
    place: "local",
    calls: 1,
    tokens_in: 100,
    tokens_out: 20,
    speed: 10,
    cost: null,
    running: 0,
    live_speed: null,
    ...overrides,
  };
}

describe("Models", () => {
  test("shows the running model and a shared meter scale", () => {
    render(<Models models={state.models} />);

    expect(screen.getByRole("heading", { name: "Running now" })).toBeInTheDocument();
    const card = screen.getByRole("listitem");
    expect(within(card).getByText("box")).toBeInTheDocument();
    expect(within(card).getByText("local")).toBeInTheDocument();
    expect(within(card).getByText("1 job")).toBeInTheDocument();
    expect(within(card).getByText("61.5 t/s")).toBeInTheDocument();
    const meter = screen.getByRole("meter", { name: "muse-agents live speed" });
    expect(meter).toHaveAttribute("aria-valuenow", "61.5");
    expect(meter).toHaveAttribute("aria-valuemax", "100");
  });

  test("uses idle models' own speeds when choosing the common maximum", () => {
    const models = [
      model({ running: 2, live_speed: 40, speed: 40 }),
      model({
        model: "other/model",
        server: "cloud",
        place: "cloud",
        speed: 120,
        running: 1,
        live_speed: 80,
      }),
    ];
    render(<Models models={models} />);

    const meters = screen.getAllByRole("meter");
    expect(meters).toHaveLength(2);
    for (const meter of meters) expect(meter).toHaveAttribute("aria-valuemax", "150");
    expect(screen.getByText("2 jobs")).toBeInTheDocument();
  });

  test("says when no model is running", () => {
    render(<Models models={state.models.map((row) => ({ ...row, running: 0, live_speed: null }))} />);
    expect(screen.getByText("No model is working right now.")).toBeInTheDocument();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
  });

  test("keeps model order and adds local, cloud and all totals", () => {
    render(<Models models={state.models} />);
    const table = screen.getByRole("table", { name: "Totals" });
    const rows = within(table).getAllByRole("row");

    expect(rows[1]).toHaveTextContent("muse-agents");
    expect(rows[1]).toHaveTextContent("42");
    expect(rows[1]).toHaveTextContent("910k");
    expect(rows[1]).toHaveTextContent("31k");
    expect(rows[1]).toHaveTextContent("74.2 t/s");
    expect(rows[2]).toHaveTextContent("deepseek-v4.1-flash-1214");
    expect(rows[2]).toHaveTextContent("openrouter");
    expect(rows[2]).toHaveTextContent("cloud");
    expect(rows[2]).toHaveTextContent("$0.01");
    expect(screen.getByTitle("deepseek/deepseek-v4.1-flash-1214")).toBeInTheDocument();

    const local = within(table).getByRole("row", { name: /Local/ });
    expect(local).toHaveTextContent("42");
    expect(local).toHaveTextContent("910k");
    expect(local).toHaveTextContent("31k");
    const cloud = within(table).getByRole("row", { name: /Cloud/ });
    expect(cloud).toHaveTextContent("12");
    expect(cloud).toHaveTextContent("240k");
    expect(cloud).toHaveTextContent("9k");
    expect(cloud).toHaveTextContent("$0.01");
    const all = within(table).getByRole("row", { name: /All/ });
    expect(all).toHaveTextContent("54");
    expect(all).toHaveTextContent("1.1M");
    expect(all).toHaveTextContent("40k");
    expect(all).toHaveTextContent("$0.01");
    expect(within(all).getAllByText("-")).toHaveLength(3);
  });

  test("a null place is counted only in All", () => {
    const models = [
      model({ calls: 2, tokens_in: 200, tokens_out: 20 }),
      model({ model: "cloud/model", server: "cloud", place: "cloud", calls: 3, tokens_in: 300, tokens_out: 30 }),
      model({ model: "unknown/model", server: "unknown", place: null, calls: 5, tokens_in: 500, tokens_out: 50 }),
    ];
    render(<Models models={models} />);
    const table = screen.getByRole("table", { name: "Totals" });

    expect(within(table).getByRole("row", { name: /Local/ })).toHaveTextContent("2");
    expect(within(table).getByRole("row", { name: /Cloud/ })).toHaveTextContent("3");
    expect(within(table).getByRole("row", { name: /All/ })).toHaveTextContent("10");
  });

  test("leaves the total cost blank when no model reported one", () => {
    render(
      <Models
        models={[
          model({}),
          model({ model: "cloud/model", server: "cloud", place: "cloud" }),
        ]}
      />,
    );
    const all = screen.getByRole("row", { name: /All/ });
    expect(within(all).getAllByText("-")).toHaveLength(4);
  });

  test("has an empty state", () => {
    render(<Models models={[]} />);
    expect(screen.getByText("No requests yet.")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });
});
