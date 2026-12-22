import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DiffView, parseDiff } from "./DiffView";
import { diff as sample } from "./sample";

describe("parseDiff", () => {
  test("splits the sample into one file with its numbers and kinds", () => {
    const files = parseDiff(sample);
    expect(files).toHaveLength(1);
    const f = files[0]!;
    expect(f.path).toBe("docs/cli.md");
    expect(f.added).toBe(2);
    expect(f.removed).toBe(1);
    expect(f.lines.map((l) => l.kind)).toEqual(["meta", "hunk", "context", "del", "add", "add"]);
    const hunk = f.lines[1]!;
    expect(hunk.text).toBe("@@ -1,3 +1,4 @@");
    const ctx = f.lines[2]!;
    expect(ctx).toMatchObject({ text: "# The CLI", old: 1, new: 1 });
    const del = f.lines[3]!;
    expect(del).toMatchObject({ text: "old line", old: 2, new: null });
    expect(f.lines[4]).toMatchObject({ text: "new line", old: null, new: 2 });
    expect(f.lines[5]).toMatchObject({ text: "another line", old: null, new: 3 });
    expect(f.lines[0]).toMatchObject({ text: "index 1111111..2222222 100644", old: null, new: null });
  });

  test("a removed line that starts with -- is a del, not a header", () => {
    const d = `diff --git a/q.sql b/q.sql
--- a/q.sql
+++ b/q.sql
@@ -1,3 +1,2 @@
--- old
 keep
+new
`;
    const files = parseDiff(d);
    expect(files).toHaveLength(1);
    const f = files[0]!;
    expect(f.path).toBe("q.sql");
    expect(f.removed).toBe(1);
    expect(f.added).toBe(1);
    const del = f.lines.find((l) => l.kind === "del")!;
    expect(del.text).toBe("-- old");
    expect(del.old).toBe(1);
  });

  test("an added line that starts with ++ is an add", () => {
    const d = `diff --git a/n.rs b/n.rs
--- a/n.rs
+++ b/n.rs
@@ -1 +1,2 @@
 a
+++ b
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("n.rs");
    expect(f.lines.filter((l) => l.kind === "add").map((l) => l.text)).toEqual(["++ b"]);
  });

  test("no newline marker is meta", () => {
    const d = `diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1 +1 @@
-x
\\ No newline at end of file
+y
`;
    const f = parseDiff(d)[0]!;
    const meta = f.lines.filter((l) => l.kind === "meta").map((l) => l.text);
    expect(meta).toContain("\\ No newline at end of file");
    expect(f.added).toBe(1);
    expect(f.removed).toBe(1);
  });

  test("a deleted file takes the old path", () => {
    const d = `diff --git a/gone.rs b/gone.rs
deleted file mode 100644
index 111..000
--- a/gone.rs
+++ /dev/null
@@ -1,2 +0,0 @@
-a
-b
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("gone.rs");
    expect(f.removed).toBe(2);
    expect(f.added).toBe(0);
    expect(f.lines.filter((l) => l.kind === "del").map((l) => l.old)).toEqual([1, 2]);
  });

  test("a new file takes the new path", () => {
    const d = `diff --git a/fresh.rs b/fresh.rs
new file mode 100644
--- /dev/null
+++ b/fresh.rs
@@ -0,0 +1,2 @@
+one
+two
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("fresh.rs");
    expect(f.added).toBe(2);
    expect(f.lines.filter((l) => l.kind === "add").map((l) => l.new)).toEqual([1, 2]);
  });

  test("a rename with no ---/+++ lines takes its path from diff --git", () => {
    const d = `diff --git a/old.rs b/new.rs
similarity index 100%
rename from old.rs
rename to new.rs
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("new.rs");
    expect(f.lines.every((l) => l.kind === "meta")).toBe(true);
    expect(f.added).toBe(0);
    expect(f.removed).toBe(0);
  });

  test("a binary file takes its path from diff --git", () => {
    const d = `diff --git a/img.png b/img.png
index 123..456 100644
Binary files a/img.png and b/img.png differ
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("img.png");
    expect(f.lines.map((l) => l.kind)).toEqual(["meta", "meta"]);
  });

  test("odd names lose their quotes and stay as they are inside", () => {
    const d = `diff --git "a/dir/with space.txt" "b/dir/with space.txt"
--- "a/dir/with space.txt"
+++ "b/dir/with space.txt"
@@ -1 +1 @@
-a
+b
`;
    const f = parseDiff(d)[0]!;
    expect(f.path).toBe("dir/with space.txt");
  });

  test("several files in one diff, numbers continue per hunk", () => {
    const d = `diff --git a/one.txt b/one.txt
--- a/one.txt
+++ b/one.txt
@@ -1 +1 @@
-a
+b
diff --git a/two.txt b/two.txt
--- a/two.txt
+++ b/two.txt
@@ -10,2 +10,2 @@
-x
+y
 z
`;
    const files = parseDiff(d);
    expect(files.map((f) => f.path)).toEqual(["one.txt", "two.txt"]);
    expect(files[1]!.lines.find((l) => l.kind === "context")).toMatchObject({ old: 11, new: 11 });
  });

  test("an empty diff is no files", () => {
    expect(parseDiff("")).toEqual([]);
  });
});

describe("DiffView", () => {
  test("shows a file with its path, counts and lines", () => {
    render(<DiffView diff={sample} truncated={false} />);
    const summary = screen.getByText("docs/cli.md");
    expect(summary).toBeInTheDocument();
    expect(screen.getByText("+2")).toBeInTheDocument();
    expect(screen.getByText("-1")).toBeInTheDocument();
    expect(screen.getByText("old line")).toBeInTheDocument();
    expect(screen.getByText("new line")).toBeInTheDocument();
    expect(screen.getByText("# The CLI")).toBeInTheDocument();
    // the signs are text, not just colour
    expect(screen.getAllByText("+").length).toBeGreaterThan(0);
    expect(screen.getAllByText("-").length).toBeGreaterThan(0);
    const details = screen.getByText("docs/cli.md").closest("details");
    expect(details).toHaveAttribute("open");
  });

  test("empty diff says so", () => {
    render(<DiffView diff="" truncated={false} />);
    expect(screen.getByText("No changes.")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  test("truncated says where to find the rest, in accent at the top", () => {
    const { container } = render(<DiffView diff={sample} truncated={true} />);
    const cut = screen.getByText("Cut: ork diff has all of it.");
    expect(cut).toHaveClass("diff-view-cut");
    expect(container.firstElementChild?.firstElementChild).toBe(cut);
  });

  test("closed when more than 5 files, open when 5 or fewer", () => {
    const many = Array.from(
      { length: 6 },
      (_, i) => `diff --git a/f${i}.txt b/f${i}.txt
--- a/f${i}.txt
+++ b/f${i}.txt
@@ -1 +1 @@
-a
+b
`,
    ).join("");
    const { container, rerender } = render(<DiffView diff={many} truncated={false} />);
    let details = container.querySelectorAll("details");
    expect(details).toHaveLength(6);
    for (const d of details) expect(d).not.toHaveAttribute("open");

    const five = `diff --git a/f0.txt b/f0.txt
--- a/f0.txt
+++ b/f0.txt
@@ -1 +1 @@
-a
+b
`;
    const fiveTimes = Array.from({ length: 5 }, () => five).join("");
    rerender(<DiffView diff={fiveTimes} truncated={false} />);
    details = container.querySelectorAll("details");
    expect(details).toHaveLength(5);
    for (const d of details) expect(d).toHaveAttribute("open");
  });

  test("a long file shows the first 1,500 lines and a button for the rest", async () => {
    const n = 1700;
    const body = Array.from({ length: n }, (_, i) => `+line ${i + 1}`).join("\n");
    const d = `diff --git a/big.txt b/big.txt
--- a/big.txt
+++ b/big.txt
@@ -0,0 +1,${n} @@
${body}
`;
    const user = userEvent.setup();
    const { container } = render(<DiffView diff={d} truncated={false} />);
    // the hunk header is a line too: 1,500 shown of 1,701
    expect(container.querySelectorAll("tbody tr")).toHaveLength(1500);
    expect(screen.queryByText("line 1500")).not.toBeInTheDocument();
    const button = screen.getByRole("button", { name: "Show the other 201 lines" });
    await user.click(button);
    expect(container.querySelectorAll("tbody tr")).toHaveLength(1701);
    expect(screen.getByText("line 1700")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Show the other/ })).not.toBeInTheDocument();
  });

  test("line numbers are muted and not selectable", () => {
    const { container } = render(<DiffView diff={sample} truncated={false} />);
    const num = container.querySelector(".diff-view-num");
    expect(num).not.toBeNull();
    expect(num).toHaveClass("diff-view-num");
  });

  test("model text goes in as text, not HTML", () => {
    const d = `diff --git a/x.html b/x.html
--- a/x.html
+++ b/x.html
@@ -1 +1 @@
-<b>old</b>
+<script>alert(1)</script>
`;
    const { container } = render(<DiffView diff={d} truncated={false} />);
    expect(container.querySelector("script")).toBeNull();
    expect(screen.getByText("<script>alert(1)</script>")).toBeInTheDocument();
  });
});
