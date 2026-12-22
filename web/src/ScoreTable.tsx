import { useId, useState } from "react";
import { money, percent, shortModel } from "./format";
import type { ScoreRow } from "./types";
import "./theme.css";
import "./ScoreTable.css";

function rate(value: number | null, few: boolean): string {
  if (value === null) return "-";
  return `${few ? "~" : ""}${percent(value)}`;
}

function keyParts(key: string): { model: string; server: string } {
  const at = key.lastIndexOf(" @ ");
  if (at === -1) return { model: key, server: "-" };
  return { model: key.slice(0, at), server: key.slice(at + 3) };
}

function minutes(value: number | null): string {
  return value === null ? "-" : value.toFixed(1);
}

function ScoreCells({ row }: { row: ScoreRow }) {
  return (
    <>
      <td>{row.n}</td>
      <td className={row.first_try !== null && row.first_try >= 0.8 ? "score-table-good" : undefined}>
        {rate(row.first_try, row.few)}
      </td>
      <td className={row.passed !== null && row.passed >= 0.8 ? "score-table-good" : undefined}>
        {rate(row.passed, row.few)}
      </td>
      <td>{rate(row.applied, row.few)}</td>
      <td>{minutes(row.avg_minutes)}</td>
      <td>{money(row.cost)}</td>
      <td className={row.errors > 0 ? "score-table-bad" : undefined}>{row.errors}</td>
    </>
  );
}

export function ScoreTable({ rows }: { rows: ScoreRow[] }) {
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const id = useId();
  const allRows = rows
    .map((row, index) => ({ row, index }))
    .filter(({ row }) => row.kind === null)
    .sort((a, b) => b.row.n - a.row.n || a.index - b.index);

  if (allRows.length === 0) {
    return <p className="score-table-empty">No finished jobs yet.</p>;
  }

  function toggle(key: string) {
    setOpen((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  return (
    <div className="score-table">
      <div className="scroll-x score-table-scroll">
        <table className="score-table-table" aria-label="Scoreboard">
          <thead>
            <tr>
              <th scope="col">Model</th>
              <th scope="col">Server</th>
              <th scope="col">Jobs</th>
              <th scope="col">First try</th>
              <th scope="col">Passed</th>
              <th scope="col">Applied</th>
              <th scope="col">Min/job</th>
              <th scope="col">Cost</th>
              <th scope="col">Errors</th>
            </tr>
          </thead>
          {allRows.map(({ row, index }) => {
              const parts = keyParts(row.key);
              const expanded = open.has(row.key);
              const detailsId = `${id}-kinds-${index}`;
              const details = rows.filter(
                (candidate) => candidate.key === row.key && candidate.kind !== null,
              );
              return (
                <tbody key={`${row.key}:${index}`} id={detailsId}>
                  <tr className="score-table-main-row">
                    <th scope="row" title={parts.model}>
                      <button
                        type="button"
                        className="score-table-toggle"
                        aria-expanded={expanded}
                        aria-controls={detailsId}
                        aria-label={`${expanded ? "Hide" : "Show"} kinds for ${row.key}`}
                        onClick={() => toggle(row.key)}
                      >
                        <span aria-hidden="true">{expanded ? "▾" : "▸"}</span>
                        {shortModel(parts.model)}
                      </button>
                    </th>
                    <td>{parts.server}</td>
                    <ScoreCells row={row} />
                  </tr>
                  {expanded &&
                    details.map((detail, detailIndex) => (
                      <tr
                        className="score-table-kind-row"
                        key={`${detail.key}:${detail.kind ?? "all"}:${detailIndex}`}
                      >
                        <th scope="row" title={detail.key}>
                          <span aria-hidden="true">↳ </span>
                          {detail.kind}
                        </th>
                        <td>-</td>
                        <ScoreCells row={detail} />
                      </tr>
                    ))}
                </tbody>
              );
            })}
        </table>
      </div>
      <p className="score-table-note">~ fewer than 10 jobs: too few to trust</p>
    </div>
  );
}
