import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Header } from "./Header";
import { running, state } from "./sample";

describe("Header", () => {
  test("shows how many are working and waiting", () => {
    render(<Header state={state} tab="work" onTab={() => {}} />);
    expect(screen.getByText("orkestr8R · main")).toBeInTheDocument();
    expect(screen.getByText("1 working · 0 waiting")).toBeInTheDocument();
  });

  test("counts queued jobs as waiting", () => {
    const queued = { ...running, id: "ffff", status: "queued" as const };
    render(
      <Header state={{ ...state, jobs: [...state.jobs, queued] }} tab="work" onTab={() => {}} />,
    );
    expect(screen.getByText("1 working · 1 waiting")).toBeInTheDocument();
  });

  test("says nothing running when neither is under way", () => {
    render(<Header state={{ ...state, jobs: [] }} tab="work" onTab={() => {}} />);
    expect(screen.getByText("nothing running")).toBeInTheDocument();
    expect(screen.queryByText(/working ·/)).not.toBeInTheDocument();
  });

  test("shows the speed only when a model has a live speed", () => {
    const { rerender } = render(<Header state={state} tab="work" onTab={() => {}} />);
    expect(screen.getByText("61.5 t/s")).toBeInTheDocument();
    expect(screen.getByRole("meter", { name: "All models together" })).toBeInTheDocument();

    const idle = {
      ...state,
      models: state.models.map((model) => ({ ...model, live_speed: null })),
    };
    rerender(<Header state={idle} tab="work" onTab={() => {}} />);
    expect(screen.queryByText("61.5 t/s")).not.toBeInTheDocument();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
  });

  test("the tabs call onTab and mark the current one", async () => {
    const user = userEvent.setup();
    const onTab = vi.fn();
    render(<Header state={state} tab="work" onTab={onTab} />);
    const work = screen.getByRole("tab", { name: "Work" });
    const models = screen.getByRole("tab", { name: "Models" });
    expect(work).toHaveAttribute("aria-selected", "true");
    expect(models).toHaveAttribute("aria-selected", "false");

    await user.click(models);
    expect(onTab).toHaveBeenCalledTimes(1);
    expect(onTab).toHaveBeenCalledWith("models");

    await user.click(work);
    expect(onTab).toHaveBeenCalledTimes(2);
    expect(onTab).toHaveBeenLastCalledWith("work");
  });

  test("without a state or onTab, only the wordmark shows", () => {
    render(<Header />);
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.queryByText(/working|waiting|nothing running/)).not.toBeInTheDocument();
  });
});
