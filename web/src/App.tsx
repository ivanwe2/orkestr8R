import { useEffect, useMemo, useState } from "react";
import { Api, takeToken, type RequestError } from "./api";
import { usePolled } from "./usePolled";
import { Header, type Tab } from "./Header";
import { itemsFor, NeedsYou } from "./NeedsYou";
import { Overview } from "./Overview";
import { JobList } from "./JobList";
import { JobPanel } from "./JobPanel";
import { JobDiff } from "./JobDiff";
import { Track } from "./Track";
import { PlanGraph } from "./PlanGraph";
import { PlanPanel } from "./PlanPanel";
import { Models } from "./Models";
import { ScoreTable } from "./ScoreTable";
import { Servers } from "./Servers";
import type { JobAction, ModelRow, PlanAction, ServerRow } from "./types";
import "./app.css";

/** What's open beside the list. */
type Open = { kind: "job" | "plan"; id: string };

const LIVE_MS = 1_000;
const ENDED_MS = 10_000;
const SCORES_MS = 15_000;

/** The page: the room behind the link's token, or why there is none. */
export function App({ fetcher }: { fetcher?: typeof fetch } = {}) {
  const [token] = useState(() =>
    takeToken(window.location, window.history, window.sessionStorage),
  );
  const [expired, setExpired] = useState(false);
  const api = useMemo(
    () => (token === null ? null : new Api(token, fetcher)),
    [token, fetcher],
  );

  if (api === null || expired) {
    return (
      <div className="app">
        <Header />
        <p className="app-message">
          {expired
            ? "This link is from an earlier ork serve. Open the one it printed now."
            : "Open the link that ork serve printed. It has the key to this page in it."}
        </p>
      </div>
    );
  }
  return <Room api={api} onExpired={() => setExpired(true)} />;
}

function Room({ api, onExpired }: { api: Api; onExpired: () => void }) {
  const [tab, setTab] = useState<Tab>("work");
  const [open, setOpen] = useState<Open | null>(null);
  const { value: state, error, reload } = usePolled((signal) => api.state(signal), LIVE_MS, "state");
  const offline = error?.status === 0;

  useEffect(() => {
    if (error?.status === 401) onExpired();
  }, [error, onExpired]);

  // The browser's back button (a phone's back gesture) closes what's open.
  useEffect(() => {
    const close = () => setOpen(null);
    window.addEventListener("popstate", close);
    return () => window.removeEventListener("popstate", close);
  }, []);

  const needs = state ? itemsFor(state.jobs, state.plans).length : 0;
  const repo = state?.repo;
  useEffect(() => {
    document.title = `${needs > 0 ? `(${needs}) ` : ""}orkestr8R${repo ? ` · ${repo}` : ""}`;
  }, [needs, repo]);

  function show(next: Open) {
    if (open === null) window.history.pushState({ orkOpen: true }, "");
    setOpen(next);
    setTab("work");
  }

  function close() {
    if (window.history.state?.orkOpen) window.history.back();
    else setOpen(null);
  }

  const openJob = (id: string) => show({ kind: "job", id });
  const openPlan = (id: string) => show({ kind: "plan", id });

  return (
    <div className="app">
      {offline && (
        <div className="app-offline" role="status">
          ork serve isn't answering. Trying again…
        </div>
      )}
      <div className={offline ? "app-dim" : undefined}>
        <Header state={state} tab={tab} onTab={setTab} />
        <main className="app-main">
          {state === undefined ? (
            <Loading error={error} />
          ) : tab === "models" ? (
            <ModelsTab
              api={api}
              models={state.models}
              servers={state.servers}
              onDone={reload}
            />
          ) : (
            <div className={`app-work${open ? " app-work-open" : ""}`}>
              <div className="app-list">
                <Overview state={state} />
                <NeedsYou
                  jobs={state.jobs}
                  plans={state.plans}
                  onOpenJob={openJob}
                  onOpenPlan={openPlan}
                />
                <JobList
                  jobs={state.jobs}
                  plans={state.plans}
                  selected={open?.id ?? null}
                  onOpenJob={openJob}
                  onOpenPlan={openPlan}
                />
              </div>
              <div className="app-detail">
                {open === null ? (
                  <p className="app-message">Pick something on the left to see it.</p>
                ) : (
                  <>
                    <button type="button" className="btn app-back" onClick={close}>
                      Back
                    </button>
                    {open.kind === "job" ? (
                      <OpenJob key={open.id} api={api} id={open.id} onDone={reload} onOpenPlan={openPlan} />
                    ) : (
                      <OpenPlan key={open.id} api={api} id={open.id} onDone={reload} onOpenJob={openJob} />
                    )}
                  </>
                )}
              </div>
            </div>
          )}
        </main>
      </div>
    </div>
  );
}

/** Before the first answer: that it's coming, or why it isn't. */
function Loading({ error }: { error: RequestError | undefined }) {
  if (error === undefined || error.status === 0) return <p className="app-message">Loading…</p>;
  return <p className="app-message app-error">{error.message}</p>;
}

function OpenJob({
  api,
  id,
  onDone,
  onOpenPlan,
}: {
  api: Api;
  id: string;
  onDone: () => void;
  onOpenPlan: (id: string) => void;
}) {
  const [ms, setMs] = useState(LIVE_MS);
  const { value: detail, error, reload } = usePolled((signal) => api.job(id, signal), ms, id);
  const status = detail?.job.status;

  useEffect(() => {
    if (status !== undefined) {
      setMs(["queued", "running", "waiting"].includes(status) ? LIVE_MS : ENDED_MS);
    }
  }, [status]);

  async function act(action: JobAction) {
    await api.jobAct(id, action);
    onDone();
    reload();
  }

  if (detail === undefined) return <Loading error={error} />;
  const hasDiff =
    !detail.job.readonly && !["queued", "applied", "discarded"].includes(detail.job.status);
  return (
    <JobPanel
      detail={detail}
      onAct={act}
      onOpenPlan={onOpenPlan}
      track={
        <Track
          marks={detail.track}
          context={detail.context}
          contextTokens={detail.context_tokens}
        />
      }
      diff={hasDiff ? <JobDiff api={api} job={id} /> : null}
    />
  );
}

function OpenPlan({
  api,
  id,
  onDone,
  onOpenJob,
}: {
  api: Api;
  id: string;
  onDone: () => void;
  onOpenJob: (id: string) => void;
}) {
  const [ms, setMs] = useState(LIVE_MS);
  const [selected, setSelected] = useState<string | null>(null);
  const { value: detail, error, reload } = usePolled((signal) => api.plan(id, signal), ms, id);
  const status = detail?.plan.status;

  useEffect(() => {
    if (status !== undefined) {
      setMs(["running", "waiting"].includes(status) ? LIVE_MS : ENDED_MS);
    }
  }, [status]);

  async function act(action: PlanAction) {
    await api.planAct(id, action);
    onDone();
    reload();
  }

  if (detail === undefined) return <Loading error={error} />;
  return (
    <PlanPanel
      detail={detail}
      selected={selected}
      onAct={act}
      onOpenJob={onOpenJob}
      graph={<PlanGraph orders={detail.orders} selected={selected} onSelect={setSelected} />}
    />
  );
}

function ModelsTab({
  api,
  models,
  servers,
  onDone,
}: {
  api: Api;
  models: ModelRow[];
  servers: ServerRow[];
  onDone: () => void;
}) {
  const { value: scores, error } = usePolled((signal) => api.scoreboard(signal), SCORES_MS, "scores");
  return (
    <div className="app-models">
      <Servers
        servers={servers}
        onAct={async (name, action) => {
          await api.drain(name, action);
          onDone();
        }}
      />
      <Models models={models} />
      <section>
        <h2>How often they pass</h2>
        {scores === undefined ? <Loading error={error} /> : <ScoreTable rows={scores.rows} />}
      </section>
    </div>
  );
}
