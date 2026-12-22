// Numbers as text, as `ork tui` and `ork stats` write them (src/stats.rs, src/events.rs,
// src/cli/commands/stats.rs). Pure: no React, no DOM. `null` gives "-".

/** A cost in US dollars: $1.23, and four decimals under a cent ($0.0033), as src/stats.rs's money(). */
export function money(dollars: number | null): string {
  if (dollars === null) return "-";
  return dollars < 0.01 ? `$${dollars.toFixed(4)}` : `$${dollars.toFixed(2)}`;
}

/** A total of tokens: 950, 12k, 1.2M. */
export function tokens(n: number | null): string {
  if (n === null) return "-";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${Math.round(n / 1000)}k`;
  return String(Math.round(n));
}

/** A span of time: 45s, 3m 20s, 1h 05m. */
export function duration(seconds: number | null): string {
  if (seconds === null) return "-";
  const s = Math.round(Math.max(0, seconds));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `${h}h ${String(m).padStart(2, "0")}m`;
}

/** A share (0 to 1) as a whole percent: 0.94 is "94%". */
export function percent(share: number | null): string {
  if (share === null) return "-";
  return `${Math.round(share * 100)}%`;
}

/** A speed in tokens a second: "61.5 t/s", whole from 100 up. */
export function speed(tps: number | null): string {
  if (tps === null) return "-";
  return tps >= 100 ? `${Math.round(tps)} t/s` : `${tps.toFixed(1)} t/s`;
}

/** The part of a model's name after the last "/": "deepseek/deepseek-v4.1" is "deepseek-v4.1". */
export function shortModel(model: string | null): string {
  if (model === null) return "-";
  const at = model.lastIndexOf("/");
  return at === -1 ? model : model.slice(at + 1);
}

/** How long ago `from` was, seen from `now`: "just now", 5m ago, 3h ago, 2d ago. */
export function ago(from: string, now: string): string {
  const a = Date.parse(from);
  const b = Date.parse(now);
  if (Number.isNaN(a) || Number.isNaN(b)) return "-";
  const s = Math.max(0, Math.floor((b - a) / 1000));
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86_400)}d ago`;
}

/** A count with its noun: "1 job", "2 jobs". */
export function plural(n: number, one: string, many?: string): string {
  return `${n} ${n === 1 ? one : (many ?? `${one}s`)}`;
}
