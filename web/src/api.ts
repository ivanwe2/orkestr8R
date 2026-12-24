import type {
  Diff,
  JobAction,
  JobDetail,
  PlanAction,
  PlanDetail,
  Scoreboard,
  ServerAction,
  State,
} from "./types";

export class RequestError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
    this.name = "RequestError";
  }
}

type RequestOptions = {
  method: "GET" | "POST";
  signal?: AbortSignal;
  body?: string;
};

function isAbortError(cause: unknown): boolean {
  return (
    typeof cause === "object" &&
    cause !== null &&
    "name" in cause &&
    cause.name === "AbortError"
  );
}

function throwIfAborted(cause: unknown): void {
  if (isAbortError(cause)) throw cause;
}

export class Api {
  constructor(
    private readonly token: string,
    private readonly fetcher: typeof fetch = (...args) => fetch(...args),
  ) {}

  state(signal?: AbortSignal): Promise<State> {
    return this.get("/api/state", signal);
  }

  job(id: string, signal?: AbortSignal): Promise<JobDetail> {
    return this.get(`/api/jobs/${encodeURIComponent(id)}`, signal);
  }

  diff(id: string, signal?: AbortSignal): Promise<Diff> {
    return this.get(`/api/jobs/${encodeURIComponent(id)}/diff`, signal);
  }

  plan(id: string, signal?: AbortSignal): Promise<PlanDetail> {
    return this.get(`/api/plans/${encodeURIComponent(id)}`, signal);
  }

  scoreboard(signal?: AbortSignal): Promise<Scoreboard> {
    return this.get("/api/scoreboard", signal);
  }

  async jobAct(id: string, action: JobAction): Promise<void> {
    await this.act("jobs", id, action);
  }

  async planAct(id: string, action: PlanAction): Promise<void> {
    await this.act("plans", id, action);
  }

  async drain(name: string, action: ServerAction): Promise<void> {
    await this.send(`/api/servers/${encodeURIComponent(name)}/drain`, {
      method: "POST",
      body: JSON.stringify(action),
    });
  }

  private async act(
    collection: "jobs" | "plans",
    id: string,
    action: JobAction | PlanAction,
  ): Promise<void> {
    const { do: verb, ...body } = action;
    await this.send(`/${collection === "jobs" ? "api/jobs" : "api/plans"}/${encodeURIComponent(id)}/${verb}`, {
      method: "POST",
      body: JSON.stringify(body),
    });
  }

  private async get<T>(path: string, signal?: AbortSignal): Promise<T> {
    const response = await this.send(path, { method: "GET", signal });
    try {
      return (await response.json()) as T;
    } catch (cause) {
      throwIfAborted(cause);
      throw new RequestError(`the server answered ${response.status}`, response.status);
    }
  }

  private async send(path: string, options: RequestOptions): Promise<Response> {
    const headers: Record<string, string> = {
      Authorization: `Bearer ${this.token}`,
    };
    if (options.body !== undefined) headers["Content-Type"] = "application/json";

    const init: RequestInit = { method: options.method, headers };
    if (options.signal !== undefined) init.signal = options.signal;
    if (options.body !== undefined) init.body = options.body;

    let response: Response;
    try {
      response = await this.fetcher(path, init);
    } catch (cause) {
      throwIfAborted(cause);
      throw new RequestError("ork serve isn't answering", 0);
    }

    if (response.ok) return response;

    let message = `the server answered ${response.status}`;
    try {
      const body: unknown = await response.json();
      if (
        typeof body === "object" &&
        body !== null &&
        "error" in body &&
        typeof body.error === "string"
      ) {
        message = body.error;
      }
    } catch (cause) {
      throwIfAborted(cause);
    }
    throw new RequestError(message, response.status);
  }
}

export function takeToken(location: Location, history: History, storage: Storage): string | null {
  if (location.hash.startsWith("#token=")) {
    const token = location.hash.slice("#token=".length);
    try {
      storage.setItem("ork-token", token);
    } catch {
      // Storage can be unavailable in private windows; the link still works for this page load.
    }
    history.replaceState(null, "", location.pathname + location.search);
    return token;
  }

  try {
    return storage.getItem("ork-token");
  } catch {
    return null;
  }
}
