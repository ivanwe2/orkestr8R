import { useEffect, useRef, useState } from "react";
import type { Api } from "./api";
import { DiffView } from "./DiffView";
import type { Diff } from "./types";

/** A job's diff, read when you ask for it. Give it the job's id as its key. */
export function JobDiff({ api, job }: { api: Api; job: string }) {
  const [diff, setDiff] = useState<Diff | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(false);
  const [busy, setBusy] = useState(false);
  const request = useRef<AbortController | null>(null);

  useEffect(() => () => request.current?.abort(), []);

  async function load() {
    const controller = new AbortController();
    request.current = controller;
    setAsked(true);
    setBusy(true);
    setError(null);
    try {
      const answer = await api.diff(job, controller.signal);
      if (!controller.signal.aborted) setDiff(answer);
    } catch (cause) {
      if (!controller.signal.aborted) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <div className="app-diff">
      <button type="button" className="btn" disabled={busy} onClick={() => void load()}>
        {asked ? "Reload" : "Show the diff"}
      </button>
      {error !== null && <p className="app-error">{error}</p>}
      {diff !== null && <DiffView {...diff} />}
    </div>
  );
}
