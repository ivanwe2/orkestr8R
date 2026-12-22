import { Meter, Pill } from "./kit";
import { money, plural, shortModel, speed, tokens } from "./format";
import type { ModelRow, Place } from "./types";
import "./theme.css";
import "./Models.css";

function meterMax(models: ModelRow[]): number {
  let biggest = 0;
  for (const model of models) {
    for (const value of [model.live_speed, model.speed]) {
      if (value !== null && value > biggest) biggest = value;
    }
  }
  // Keep a useful scale even when every speed is missing or zero.
  return Math.max(50, Math.ceil(biggest / 50) * 50);
}

function costOf(models: ModelRow[]): number | null {
  let total = 0;
  let found = false;
  for (const model of models) {
    if (model.cost !== null) {
      total += model.cost;
      found = true;
    }
  }
  return found ? total : null;
}

function SumRow({
  label,
  models,
  place,
}: {
  label: string;
  models: ModelRow[];
  place: Place | null;
}) {
  const calls = models.reduce((sum, model) => sum + model.calls, 0);
  const tokensIn = models.reduce((sum, model) => sum + model.tokens_in, 0);
  const tokensOut = models.reduce((sum, model) => sum + model.tokens_out, 0);
  return (
    <tr className="models-sum-row">
      <th scope="row">{label}</th>
      <td>-</td>
      <td>{place ?? "-"}</td>
      <td>{calls}</td>
      <td>{tokens(tokensIn)}</td>
      <td>{tokens(tokensOut)}</td>
      <td>-</td>
      <td>{money(costOf(models))}</td>
    </tr>
  );
}

export function Models({ models }: { models: ModelRow[] }) {
  if (models.length === 0) {
    return <p className="models-empty">No requests yet.</p>;
  }

  const running = models.filter((model) => model.running > 0);
  const max = meterMax(models);
  const hasLocal = models.some((model) => model.place === "local");
  const hasCloud = models.some((model) => model.place === "cloud");

  return (
    <div className="models">
      <section className="models-section" aria-labelledby="models-running-heading">
        <h2 id="models-running-heading">Running now</h2>
        {running.length === 0 ? (
          <p className="models-empty">No model is working right now.</p>
        ) : (
          <ul className="models-running-list">
            {running.map((model, index) => {
              const short = shortModel(model.model);
              return (
                <li className="models-card" key={`${model.model} @ ${model.server}:${index}`}>
                  <div className="models-card-head">
                    <div className="models-card-name">
                      <h3>{short}</h3>
                      <span className="models-server">{model.server}</span>
                    </div>
                    <Pill status="running" />
                  </div>
                  <div className="models-card-meta">
                    <span className={`models-place models-place-${model.place ?? "unknown"}`}>
                      {model.place ?? "-"}
                    </span>
                    <span>{plural(model.running, "job")}</span>
                  </div>
                  <div className="models-live">
                    <strong className="models-live-speed">{speed(model.live_speed)}</strong>
                    <Meter
                      value={model.live_speed}
                      max={max}
                      label={`${short} live speed`}
                    />
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="models-section" aria-labelledby="models-totals-heading">
        <h2 id="models-totals-heading">Totals</h2>
        <div className="scroll-x models-table-scroll">
          <table className="models-table" aria-label="Totals">
            <thead>
              <tr>
                <th scope="col">Model</th>
                <th scope="col">Server</th>
                <th scope="col">Place</th>
                <th scope="col">Requests</th>
                <th scope="col">Tokens in</th>
                <th scope="col">Tokens out</th>
                <th scope="col">Speed</th>
                <th scope="col">Cost</th>
              </tr>
            </thead>
            <tbody>
              {models.map((model, index) => (
                <tr key={`${model.model} @ ${model.server}:${index}`}>
                  <th scope="row" title={model.model}>
                    {shortModel(model.model)}
                  </th>
                  <td>{model.server}</td>
                  <td>{model.place ?? "-"}</td>
                  <td>{model.calls}</td>
                  <td>{tokens(model.tokens_in)}</td>
                  <td>{tokens(model.tokens_out)}</td>
                  <td>{speed(model.speed)}</td>
                  <td>{money(model.cost)}</td>
                </tr>
              ))}
              {hasLocal && hasCloud && (
                <>
                  <SumRow
                    label="Local"
                    models={models.filter((model) => model.place === "local")}
                    place="local"
                  />
                  <SumRow
                    label="Cloud"
                    models={models.filter((model) => model.place === "cloud")}
                    place="cloud"
                  />
                </>
              )}
              <SumRow label="All" models={models} place={null} />
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
