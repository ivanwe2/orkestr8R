import { render, screen, within } from "@testing-library/react";
import { jobDetail } from "./sample";
import { Track } from "./Track";
import type { Mark } from "./types";

function renderSample() {
  return render(
    <Track
      marks={jobDetail.track}
      context={jobDetail.context}
      contextTokens={jobDetail.context_tokens}
    />,
  );
}

function sparkPoints(): number[][] {
  const line = document.querySelector(".track-spark polyline");
  expect(line).not.toBeNull();
  return (line?.getAttribute("points") ?? "")
    .split(" ")
    .map((point) => point.split(",").map(Number));
}

describe("Track", () => {
  test("the legend explains the marks above them", () => {
    const { container } = renderSample();
    const legend = screen.getByText(
      /Each bar is one turn: the taller, the more it did; red when something in it failed\. The flag: it said it was finished\. The boxes: the checks\./,
    );
    const strip = screen.getByRole("list", { name: "Turns" });
    expect(
      legend.compareDocumentPosition(strip) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(container.querySelector(".track-legend")).toBe(legend);
  });

  test("the sample's marks are turns in order, each with its spoken name and title", () => {
    renderSample();
    const strip = screen.getByRole("list", { name: "Turns" });
    const items = within(strip).getAllByRole("listitem");
    const labels = [
      "turn 1: 3 tools, 0 failed",
      "turn 2: 1 tool, 1 failed",
      "finished",
      "check failed",
      "repair",
      "turn 3: 1 tool, 0 failed",
      "check passed",
    ];

    expect(items).toHaveLength(labels.length);
    items.forEach((item, index) => {
      const label = labels[index] ?? "";
      expect(item).toHaveAccessibleName(label);
      expect(item).toHaveAttribute("title", label);
      expect(item).toHaveTextContent(label);
    });
  });

  test("turns have three heights, hollow no-tool turns, and bad failed turns", () => {
    const marks: Mark[] = [0, 1, 2, 4, 5, 8].map((tools, index) => ({
      kind: "turn",
      turn: index + 1,
      tools,
      failed: 0,
    }));
    marks.push({ kind: "turn", turn: 7, tools: 2, failed: 1 });
    const { container } = render(<Track marks={marks} context={[]} contextTokens={null} />);
    const turns = container.querySelectorAll(".track-turn");

    expect(turns[0]).toHaveClass("track-turn-low", "track-turn-hollow");
    expect(turns[1]).toHaveClass("track-turn-low");
    expect(turns[1]).not.toHaveClass("track-turn-hollow");
    expect(turns[2]).toHaveClass("track-turn-medium");
    expect(turns[3]).toHaveClass("track-turn-medium");
    expect(turns[4]).toHaveClass("track-turn-high");
    expect(turns[5]).toHaveClass("track-turn-high");
    expect(turns[6]).toHaveClass("track-turn-medium", "track-turn-failed");
  });

  test("finish, checks, and repair have their own drawings and tones", () => {
    const { container } = renderSample();
    expect(container.querySelector(".track-finish")).not.toBeNull();
    expect(container.querySelector(".track-repair")).not.toBeNull();
    expect(container.querySelector(".track-check-failed")).not.toBeNull();
    expect(container.querySelector(".track-check-passed")).not.toBeNull();
    expect(container.querySelectorAll("svg")).toHaveLength(5);
  });

  test("the sample context has a 36px sparkline and its latest share", () => {
    renderSample();
    const spark = screen.getByRole("img", { name: "Prompt size by request" });
    expect(spark).toHaveAttribute("preserveAspectRatio", "none");
    expect(spark).toHaveAttribute("height", "36");
    expect(screen.getByText("How full its memory is")).toBeInTheDocument();
    expect(screen.getByText("21k of 131k tokens (16%)")).toBeInTheDocument();
    expect(document.querySelector(".track-context-accent")).toBeNull();

    const limited = sparkPoints();
    expect(limited).toHaveLength(jobDetail.context.length);
    expect(limited[2]?.[1]).toBeGreaterThan(2);
  });

  test("without a limit the biggest request sets the scale and the note is short", () => {
    render(
      <Track marks={[]} context={jobDetail.context} contextTokens={null} />,
    );
    expect(screen.queryByRole("list", { name: "Turns" })).toBeNull();
    expect(screen.queryByText(/Each bar is one turn/)).toBeNull();
    expect(screen.getByText("How full its memory is")).toBeInTheDocument();
    expect(screen.getByText("21k tokens")).toBeInTheDocument();
    expect(screen.queryByText(/of 131k/)).toBeNull();
    const points = sparkPoints();
    expect(points[2]?.[1]).toBe(2);
    expect(points[0]?.[1]).toBeGreaterThan(points[1]?.[1] ?? 0);
    expect(points[1]?.[1]).toBeGreaterThan(points[2]?.[1] ?? 0);
  });

  test("context is in accent from 75 percent up", () => {
    const { rerender } = render(
      <Track marks={[]} context={[90_000]} contextTokens={131_072} />,
    );
    expect(document.querySelector(".track-context-accent")).toBeNull();

    rerender(<Track marks={[]} context={[98_304]} contextTokens={131_072} />);
    expect(screen.getByText("98k of 131k tokens (75%)")).toHaveClass("track-context-accent");
    expect(document.querySelector(".track-spark")).toHaveClass("track-context-accent");
  });

  test("no requests means no context part; no marks or requests means Nothing yet", () => {
    const { rerender } = render(
      <Track marks={jobDetail.track} context={[]} contextTokens={131_072} />,
    );
    expect(screen.getByRole("list", { name: "Turns" })).toBeInTheDocument();
    expect(screen.queryByRole("img")).toBeNull();
    expect(screen.queryByText("How full its memory is")).toBeNull();

    rerender(<Track marks={[]} context={[]} contextTokens={null} />);
    expect(screen.getByText("Nothing yet.")).toBeInTheDocument();
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.queryByRole("img")).toBeNull();
  });
});
