import { useEffect, useMemo, useRef, useState } from "react";
import { Api, takeToken } from "./api";
import { usePolled } from "./usePolled";
import { NeedsYou } from "./NeedsYou";
import { JobList } from "./JobList";
import { JobPanel } from "./JobPanel";
import { Track } from "./Track";
import { DiffView } from "./DiffView";
import { PlanGraph } from "./PlanGraph";
import { PlanPanel } from "./PlanPanel";
import { Models } from "./Models";
import { ScoreTable } from "./ScoreTable";
import { Meter } from "./kit";
import { speed } from "./format";
import type { Diff, JobAction, JobDetail, PlanAction, PlanDetail, Scoreboard, State } from "./types";
import "./app.css";

type Open = { kind: "job" | "plan"; id: string } | null;

function paused<T>(signal: AbortSignal): Promise<T> {
  return new Promise((_, reject) => {
    if (signal.aborted) reject(new DOMException("Aborted", "AbortError"));
    else signal.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
  });
}

export function App({ fetcher }: { fetcher?: typeof fetch } = {}) {
  const tokenRef = useRef<{ value: string | null } | null>(null);
  const [token] = useState(() => {
    if (tokenRef.current === null) tokenRef.current = { value: takeToken(window.location, window.history, window.sessionStorage) };
    return tokenRef.current.value;
  });
  const [unauthorized, setUnauthorized] = useState(false);
  const api = useMemo(() => new Api(token ?? "", async (input, init) => {
    const response = await (fetcher ?? fetch)(input, init);
    if (response.status === 401 && !init?.signal?.aborted) setUnauthorized(true);
    return response;
  }), [token, fetcher]);
  const [tab, setTab] = useState<"work" | "models">("work");
  const [open, setOpen] = useState<Open>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const selectedPlan = useRef<string | null>(null);
  const [diff, setDiff] = useState<Diff | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [diffAsked, setDiffAsked] = useState(false);
  const [diffBusy, setDiffBusy] = useState(false);
  const diffRequest = useRef<AbortController | null>(null);

  const state = usePolled<State>((signal) => token && !unauthorized ? api.state(signal) : paused(signal), 1000, token && !unauthorized ? "state" : "no-token");
  const jobId = open?.kind === "job" ? open.id : null;
  const planId = open?.kind === "plan" ? open.id : null;
  const jobStatus = state.value?.jobs.find((item) => item.id === jobId)?.status;
  const planStatus = state.value?.plans.find((item) => item.id === planId)?.status;
  const jobMs = !jobStatus || ["queued", "running", "waiting"].includes(jobStatus) ? 1000 : 10000;
  const planMs = !planStatus || ["running", "waiting"].includes(planStatus) ? 1000 : 10000;
  const job = usePolled<JobDetail>((signal) => jobId && !unauthorized ? api.job(jobId, signal) : paused(signal), jobMs, `job:${jobId}:${unauthorized}`);
  const plan = usePolled<PlanDetail>((signal) => planId && !unauthorized ? api.plan(planId, signal) : paused(signal), planMs, `plan:${planId}:${unauthorized}`);
  const scores = usePolled<Scoreboard>((signal) => token && !unauthorized && tab === "models" ? api.scoreboard(signal) : paused(signal), 15000, `scores:${tab}:${unauthorized}`);

  useEffect(() => {
    const close = () => { setOpen(null); setSelected(null); selectedPlan.current = null; };
    window.addEventListener("popstate", close);
    return () => window.removeEventListener("popstate", close);
  }, []);

  useEffect(() => {
    diffRequest.current?.abort();
    setDiff(null);
    setDiffError(null);
    setDiffAsked(false);
    setDiffBusy(false);
    return () => diffRequest.current?.abort();
  }, [jobId]);

  const data = state.value;
  const needCount = data ? data.jobs.filter((j) => j.status === "waiting" || (j.status === "passed" && !j.readonly && j.plan === null)).length + data.plans.filter((p) => p.status === "waiting" || p.status === "stopped" || p.status === "done").length : 0;
  useEffect(() => {
    document.title = `${needCount ? `(${needCount}) ` : ""}orkestr8R${data ? ` · ${data.repo}` : ""}`;
  }, [needCount, data]);

  function show(kind: "job" | "plan", id: string) {
    if (open?.kind === kind && open.id === id) return;
    if (!open) window.history.pushState({ orkOpen: true }, "", window.location.href);
    setOpen({ kind, id });
    if (kind === "plan" && selectedPlan.current !== id) {
      selectedPlan.current = id;
      setSelected(null);
    }
    setTab("work");
  }
  function close() {
    if (window.history.state?.orkOpen) window.history.back();
    else { setOpen(null); setSelected(null); selectedPlan.current = null; }
  }
  async function loadDiff() {
    if (!jobId) return;
    diffRequest.current?.abort();
    const controller = new AbortController();
    diffRequest.current = controller;
    setDiffAsked(true);
    setDiffBusy(true);
    setDiffError(null);
    try {
      const result = await api.diff(jobId, controller.signal);
      if (!controller.signal.aborted) setDiff(result);
    } catch (error) {
      if (!controller.signal.aborted) setDiffError(error instanceof Error ? error.message : String(error));
    } finally {
      if (!controller.signal.aborted) setDiffBusy(false);
    }
  }
  async function jobAct(action: JobAction) {
    if (!jobId) return;
    await api.jobAct(jobId, action);
    state.reload();
    job.reload();
  }
  async function planAct(action: PlanAction) {
    if (!planId) return;
    await api.planAct(planId, action);
    state.reload();
    plan.reload();
  }
  const offline = state.error?.status === 0;
  const liveSpeeds = data?.models.map((m) => m.live_speed).filter((n): n is number => n !== null) ?? [];
  const totalSpeed = liveSpeeds.length ? liveSpeeds.reduce((a, b) => a + b, 0) : null;
  const canDiff = job.value && !job.value.job.readonly && !["queued", "applied", "discarded"].includes(job.value.job.status);

  return (
    <div className="app">
      {offline && !unauthorized && <div className="app-offline" role="status">ork serve isn't answering. Trying again…</div>}
      <div className={offline ? "app-page app-dim" : "app-page"}>
        <header className="app-header">
          <div className="app-brand">
            <svg className="app-mark" viewBox="0 -9 200 200" aria-hidden="true" focusable="false">
              <g fill="none" stroke="#5DAE3F" strokeWidth="5" strokeLinecap="round"><path d="M100 44 L100 12"/><path d="M100 44 L76 20"/><path d="M100 44 L124 20"/></g>
              <circle cx="76" cy="19" r="6" fill="#5DAE3F"/><circle cx="124" cy="19" r="6" fill="#5DAE3F"/><circle cx="100" cy="10" r="8" fill="#FFB627"/>
              <path d="M56 86 L10 62 L50 120 Z" fill="#5DAE3F"/><path d="M144 86 L190 62 L150 120 Z" fill="#5DAE3F"/>
              <path d="M50 92 L24 76 L48 110 Z" fill="#0B1208" fillOpacity="0.3"/><path d="M150 92 L176 76 L152 110 Z" fill="#0B1208" fillOpacity="0.3"/>
              <path d="M68 46 Q100 30 132 46 Q146 62 152 84 Q164 116 158 144 Q150 176 100 180 Q50 176 42 144 Q36 116 48 84 Q54 62 68 46 Z" fill="#5DAE3F"/>
              <path d="M48 150 Q100 170 152 150 Q150 176 100 180 Q50 176 48 150 Z" fill="#0B1208" fillOpacity="0.14"/><path d="M54 90 L100 102 L146 90 L144 104 L100 116 L56 104 Z" fill="#0B1208" fillOpacity="0.5"/>
              <path d="M66 108 L92 115 L88 124 L69 119 Z" fill="#FFB627"/><path d="M134 108 L108 115 L112 124 L131 119 Z" fill="#FFB627"/><path d="M96 117 L104 117 L109 132 L91 132 Z" fill="#0B1208" fillOpacity="0.16"/>
              <ellipse cx="94" cy="134" rx="3.5" ry="2.5" fill="#0B1208" fillOpacity="0.55"/><ellipse cx="106" cy="134" rx="3.5" ry="2.5" fill="#0B1208" fillOpacity="0.55"/>
              <path d="M62 152 Q100 164 138 152" fill="none" stroke="#0B1208" strokeOpacity="0.7" strokeWidth="5" strokeLinecap="round"/><path d="M68 157 L63 126 Q71 136 82 156 Z" fill="#F3EBD2"/><path d="M132 157 L137 126 Q129 136 118 156 Z" fill="#F3EBD2"/>
            </svg>
            <h1><span className="app-skin">ork</span>estr<span className="app-accent">8</span>R</h1>
          </div>
          {data && token && !unauthorized && <div className="app-header-info"><span>{data.repo} · {data.branch ?? "-"}</span><span>{data.jobs.filter((j) => j.status === "running").length} running · {data.jobs.filter((j) => j.status === "queued").length} queued</span><span className="app-speed"><Meter value={totalSpeed} max={Math.max(50, Math.ceil((totalSpeed ?? 0) / 50) * 50)} label="Live model speed" /> {speed(totalSpeed)}</span></div>}
          {token && !unauthorized && <nav className="app-tabs" role="tablist" aria-label="Views"><button role="tab" aria-selected={tab === "work"} onClick={() => setTab("work")}>Work</button><button role="tab" aria-selected={tab === "models"} onClick={() => setTab("models")}>Models</button></nav>}
        </header>
        {!token ? <p className="app-message">Open the link that ork serve printed. It has the key to this page in it.</p> : unauthorized ? <p className="app-message">This link is from an earlier ork serve. Open the one it printed now.</p> : data ? (
          <main className="app-main">
            {tab === "work" ? <>
              <NeedsYou jobs={data.jobs} plans={data.plans} onOpenJob={(id) => show("job", id)} onOpenPlan={(id) => show("plan", id)} />
              <div className={`app-work${open ? " app-work-open" : ""}`}>
                <div className="app-list">
                  <JobList jobs={data.jobs} plans={data.plans} selected={open?.id ?? null} onOpenJob={(id) => show("job", id)} onOpenPlan={(id) => show("plan", id)} />
                  {data.plans.filter((p) => !data.jobs.some((j) => j.plan === p.id)).map((p) => <button key={p.id} className="btn app-orphan-plan" onClick={() => show("plan", p.id)}>{p.name ?? p.id} · {p.status} · {p.merged} of {p.total} merged</button>)}
                </div>
                <div className="app-detail">
                  {open && <button className="btn app-back" onClick={close}>Back</button>}
                  {!open && <p className="app-placeholder">Pick a job or a plan.</p>}
                  {jobId && job.error && job.error.status !== 0 && job.error.status !== 401 && <p className="app-error">{job.error.message}</p>}
                  {planId && plan.error && plan.error.status !== 0 && plan.error.status !== 401 && <p className="app-error">{plan.error.message}</p>}
                  {job.value && <JobPanel key={jobId} detail={job.value} onAct={jobAct} onOpenPlan={(id) => show("plan", id)} track={<Track marks={job.value.track} context={job.value.context} contextTokens={job.value.context_tokens} />} diff={canDiff ? <div className="app-diff"><button className="btn" disabled={diffBusy} onClick={() => void loadDiff()}>{diffAsked ? "Reload" : "Show the diff"}</button>{diffError && <p className="app-error">{diffError}</p>}{diff && <DiffView {...diff} />}</div> : null} />}
                  {plan.value && <PlanPanel key={planId} detail={plan.value} selected={selected} onAct={planAct} onOpenJob={(id) => show("job", id)} graph={<PlanGraph orders={plan.value.orders} selected={selected} onSelect={setSelected} />} />}
                </div>
              </div>
            </> : <div className="app-models"><Models models={data.models} />{scores.value && <ScoreTable rows={scores.value.rows} />}{scores.error && scores.error.status !== 0 && scores.error.status !== 401 && <p className="app-error">{scores.error.message}</p>}</div>}
          </main>
        ) : state.error && !offline && state.error.status !== 401 ? <p className="app-message app-error">{state.error.message}</p> : null}
      </div>
    </div>
  );
}
