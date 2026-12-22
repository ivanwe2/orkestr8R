// A unified diff, file by file, as `GET /api/jobs/{id}/diff` sends it.
// parseDiff is pure and DiffView is memoized: the page renders again every second.

import { memo, useMemo, useState } from "react";
import "./DiffView.css";
import type { Diff } from "./types";

export interface DiffLine {
  kind: "add" | "del" | "hunk" | "context" | "meta";
  text: string;
  old: number | null;
  new: number | null;
}

export interface DiffFile {
  path: string;
  added: number;
  removed: number;
  lines: DiffLine[];
}

/** Git puts odd names in double quotes: drop the quotes, leave what is inside as it is. */
function unquote(raw: string): string {
  if (raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')) {
    return raw.slice(1, -1);
  }
  return raw;
}

function pathFrom(raw: string, side: "a/" | "b/"): string | null {
  const p = unquote(raw);
  if (p === "/dev/null") return null;
  return p.startsWith(side) ? p.slice(2) : p;
}

const GIT = "diff --git ";

/** The two names on a "diff --git" line, for files that have no ---/+++ lines. */
function gitHeaderPaths(rest: string): { old: string | null; new: string | null } {
  if (rest.startsWith('"')) {
    let i = 1;
    while (i < rest.length) {
      if (rest[i] === "\\") i += 2;
      else if (rest[i] === '"') break;
      else i += 1;
    }
    const first = rest.slice(0, i + 1);
    const second = rest.slice(i + 1).trim();
    return { old: pathFrom(first, "a/"), new: pathFrom(second, "b/") };
  }
  const sep = rest.indexOf(" b/");
  if (sep !== -1) {
    return {
      old: pathFrom(rest.slice(0, sep), "a/"),
      new: pathFrom(rest.slice(sep + 1), "b/"),
    };
  }
  const sp = rest.indexOf(" ");
  if (sp === -1) return { old: null, new: pathFrom(rest, "b/") };
  return { old: pathFrom(rest.slice(0, sp), "a/"), new: pathFrom(rest.slice(sp + 1), "b/") };
}

interface Draft {
  lines: DiffLine[];
  added: number;
  removed: number;
  oldPath: string | null;
  newPath: string | null;
  gitOld: string | null;
  gitNew: string | null;
}

function blank(): Draft {
  return {
    lines: [],
    added: 0,
    removed: 0,
    oldPath: null,
    newPath: null,
    gitOld: null,
    gitNew: null,
  };
}

function hasContent(d: Draft): boolean {
  return (
    d.lines.length > 0 ||
    d.oldPath !== null ||
    d.newPath !== null ||
    d.gitOld !== null ||
    d.gitNew !== null
  );
}

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

/** Split git's unified diff into files, counting each hunk's lines from its header. */
export function parseDiff(diff: string): DiffFile[] {
  const rawLines = diff.split("\n");
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") rawLines.pop();

  const files: DiffFile[] = [];
  let cur = blank();
  let inHunk = false;
  let oldLeft = 0;
  let newLeft = 0;
  let oldNo = 0;
  let newNo = 0;

  function finish() {
    if (!hasContent(cur)) return;
    const path = cur.newPath ?? cur.oldPath ?? cur.gitNew ?? cur.gitOld ?? "";
    files.push({ path, added: cur.added, removed: cur.removed, lines: cur.lines });
    cur = blank();
    inHunk = false;
    oldLeft = 0;
    newLeft = 0;
  }

  for (const line of rawLines) {
    // While the hunk header says lines are left, the first character decides.
    if (inHunk && (oldLeft > 0 || newLeft > 0)) {
      const ch = line[0];
      if (ch === "\\") {
        cur.lines.push({ kind: "meta", text: line, old: null, new: null });
        continue;
      }
      if (ch === "+") {
        cur.lines.push({ kind: "add", text: line.slice(1), old: null, new: newNo });
        cur.added += 1;
        newNo += 1;
        newLeft -= 1;
        continue;
      }
      if (ch === "-") {
        cur.lines.push({ kind: "del", text: line.slice(1), old: oldNo, new: null });
        cur.removed += 1;
        oldNo += 1;
        oldLeft -= 1;
        continue;
      }
      if (ch === undefined || ch === " ") {
        cur.lines.push({
          kind: "context",
          text: ch === " " ? line.slice(1) : "",
          old: oldNo,
          new: newNo,
        });
        oldNo += 1;
        newNo += 1;
        oldLeft -= 1;
        newLeft -= 1;
        continue;
      }
      // Not a hunk line after all: fall through to the file-level headers.
      inHunk = false;
    }

    if (line === "") continue;

    if (line.startsWith(GIT)) {
      finish();
      const { old, new: nw } = gitHeaderPaths(line.slice(GIT.length));
      cur.gitOld = old;
      cur.gitNew = nw;
      continue;
    }

    if (line.startsWith("--- ")) {
      // A plain unified diff without "diff --git" starts a new file here; so does a second "--- "
      // after a "+++ " and its hunk.
      if (cur.newPath !== null) finish();
      cur.oldPath = pathFrom(line.slice(4).split("\t")[0] ?? "", "a/");
      continue;
    }

    if (line.startsWith("+++ ")) {
      cur.newPath = pathFrom(line.slice(4).split("\t")[0] ?? "", "b/");
      continue;
    }

    if (line.startsWith("@@")) {
      const m = HUNK.exec(line);
      if (m) {
        oldNo = Number(m[1]);
        oldLeft = m[2] === undefined ? 1 : Number(m[2]);
        newNo = Number(m[3]);
        newLeft = m[4] === undefined ? 1 : Number(m[4]);
        inHunk = true;
        cur.lines.push({ kind: "hunk", text: line, old: null, new: null });
        continue;
      }
    }

    if (line.startsWith("\\")) {
      cur.lines.push({ kind: "meta", text: line, old: null, new: null });
      continue;
    }

    // index, mode, rename, similarity and Binary lines.
    if (hasContent(cur)) {
      cur.lines.push({ kind: "meta", text: line, old: null, new: null });
    }
  }

  finish();
  return files;
}

const LIMIT = 1500;
const OPEN_ALL = 5;

function signOf(kind: DiffLine["kind"]): string {
  if (kind === "add") return "+";
  if (kind === "del") return "-";
  return "";
}

function LineRows({ lines }: { lines: DiffLine[] }) {
  return lines.map((l, i) => (
    <tr key={i} className={`diff-view-line diff-view-line-${l.kind}`}>
      <td className="diff-view-num">{l.old ?? ""}</td>
      <td className="diff-view-num">{l.new ?? ""}</td>
      <td className="diff-view-sign">{signOf(l.kind)}</td>
      <td className="diff-view-text">{l.text}</td>
    </tr>
  ));
}

function FileDiff({ file, open }: { file: DiffFile; open: boolean }) {
  const [all, setAll] = useState(false);
  const extra = file.lines.length - LIMIT;
  const shown = useMemo(() => (all ? file.lines : file.lines.slice(0, LIMIT)), [all, file.lines]);

  return (
    <details className="diff-view-file" open={open}>
      <summary className="diff-view-summary">
        <span className="diff-view-path">{file.path}</span>
        <span className="diff-view-add">+{file.added}</span>
        <span className="diff-view-del">-{file.removed}</span>
      </summary>
      <div className="diff-view-scroll">
        <table className="diff-view-table">
          <tbody>
            <LineRows lines={shown} />
          </tbody>
        </table>
      </div>
      {!all && extra > 0 && (
        <button type="button" className="btn diff-view-more" onClick={() => setAll(true)}>
          Show the other {extra} lines
        </button>
      )}
    </details>
  );
}

export const DiffView = memo(function DiffView({ diff, truncated }: Diff) {
  const files = useMemo(() => parseDiff(diff), [diff]);
  const open = files.length <= OPEN_ALL;

  return (
    <div className="diff-view">
      {truncated && <p className="diff-view-cut">Cut: ork diff has all of it.</p>}
      {files.length === 0 ? (
        <p className="diff-view-empty">No changes.</p>
      ) : (
        files.map((f, i) => <FileDiff key={`${f.path}-${i}`} file={f} open={open} />)
      )}
    </div>
  );
});
