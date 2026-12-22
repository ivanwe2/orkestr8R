import { Api, RequestError, takeToken } from "./api";

function response(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: vi.fn().mockResolvedValue(body),
  } as unknown as Response;
}

function badJson(status: number): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: vi.fn().mockRejectedValue(new SyntaxError("not JSON")),
  } as unknown as Response;
}

describe("Api GET routes", () => {
  test("state, job, diff, plan and scoreboard use their routes, auth and signals", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(response(200, { ok: true }));
    const api = new Api("secret", fetcher);
    const signal = new AbortController().signal;
    const id = "a/b ?#%";
    const encoded = encodeURIComponent(id);
    const calls: Array<[Promise<unknown>, string]> = [
      [api.state(signal), "/api/state"],
      [api.job(id, signal), `/api/jobs/${encoded}`],
      [api.diff(id, signal), `/api/jobs/${encoded}/diff`],
      [api.plan(id, signal), `/api/plans/${encoded}`],
      [api.scoreboard(signal), "/api/scoreboard"],
    ];

    for (const [pending, path] of calls) {
      await expect(pending).resolves.toEqual({ ok: true });
      expect(fetcher).toHaveBeenCalledWith(path, {
        method: "GET",
        headers: { Authorization: "Bearer secret" },
        signal,
      });
      expect(path).not.toContain("secret");
    }
    expect(fetcher).toHaveBeenCalledTimes(5);
  });

  test("the default fetcher delegates to global fetch", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(response(200, { rows: [] }));
    vi.stubGlobal("fetch", fetcher);
    await expect(new Api("secret").scoreboard()).resolves.toEqual({ rows: [] });
    expect(fetcher).toHaveBeenCalledWith("/api/scoreboard", {
      method: "GET",
      headers: { Authorization: "Bearer secret" },
    });
    vi.unstubAllGlobals();
  });
});

describe("Api actions", () => {
  test.each([
    [{ do: "answer", answer: "yes" } as const, "answer", { answer: "yes" }],
    [{ do: "apply", mode: "squash", force: true } as const, "apply", { mode: "squash", force: true }],
    [{ do: "discard" } as const, "discard", {}],
    [{ do: "cancel" } as const, "cancel", {}],
  ])("jobAct sends %j without the do field", async (action, verb, body) => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(response(200, { ignored: true }));
    const api = new Api("secret", fetcher);

    await expect(api.jobAct("a/b", action)).resolves.toBeUndefined();
    expect(fetcher).toHaveBeenCalledWith(`/api/jobs/a%2Fb/${verb}`, {
      method: "POST",
      headers: { Authorization: "Bearer secret", "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  });

  test.each([
    [
      { do: "retry", order: "one", context: "ctx", role: "muse", same_job: true } as const,
      "retry",
      { order: "one", context: "ctx", role: "muse", same_job: true },
    ],
    [{ do: "drop", order: "one" } as const, "drop", { order: "one" }],
    [{ do: "apply", mode: "merge", force: false } as const, "apply", { mode: "merge", force: false }],
    [{ do: "discard" } as const, "discard", {}],
    [{ do: "cancel" } as const, "cancel", {}],
  ])("planAct sends %j to the plan route", async (action, verb, body) => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(response(200, null));
    const api = new Api("secret", fetcher);

    await expect(api.planAct("p/1", action)).resolves.toBeUndefined();
    expect(fetcher).toHaveBeenCalledWith(`/api/plans/p%2F1/${verb}`, {
      method: "POST",
      headers: { Authorization: "Bearer secret", "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  });
});

describe("RequestError", () => {
  test("uses the server's error text and HTTP status", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(response(409, { error: "command refused" }));
    const pending = new Api("secret", fetcher).state();

    await expect(pending).rejects.toMatchObject({
      name: "RequestError",
      message: "command refused",
      status: 409,
    });
    await expect(pending).rejects.toBeInstanceOf(RequestError);
  });

  test.each([response(404, {}), response(500, { error: 42 }), badJson(502)])(
    "falls back to the status when an error body has no error text",
    async (answer) => {
      const fetcher = vi.fn<typeof fetch>().mockResolvedValue(answer);
      await expect(new Api("secret", fetcher).state()).rejects.toMatchObject({
        message: `the server answered ${answer.status}`,
        status: answer.status,
      });
    },
  );

  test("uses the status fallback for a successful answer that is not JSON", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(badJson(200));
    await expect(new Api("secret", fetcher).state()).rejects.toMatchObject({
      message: "the server answered 200",
      status: 200,
    });
  });

  test("maps a network failure to status 0", async () => {
    const fetcher = vi.fn<typeof fetch>().mockRejectedValue(new TypeError("offline"));
    await expect(new Api("secret", fetcher).state()).rejects.toMatchObject({
      message: "ork serve isn't answering",
      status: 0,
    });
  });

  test("rethrows the exact AbortError instead of wrapping it", async () => {
    const abort = new DOMException("aborted", "AbortError");
    const fetcher = vi.fn<typeof fetch>().mockRejectedValue(abort);
    await expect(new Api("secret", fetcher).state()).rejects.toBe(abort);
  });
});

describe("takeToken", () => {
  function browser(hash: string) {
    const location = { hash, pathname: "/war room", search: "?plan=one" } as Location;
    const history = { replaceState: vi.fn() } as unknown as History;
    const storage = {
      getItem: vi.fn(),
      setItem: vi.fn(),
    } as unknown as Storage;
    return { location, history, storage };
  }

  test("stores a hash token and removes only the hash from the address", () => {
    const { location, history, storage } = browser("#token=abc123");
    expect(takeToken(location, history, storage)).toBe("abc123");
    expect(storage.setItem).toHaveBeenCalledWith("ork-token", "abc123");
    expect(history.replaceState).toHaveBeenCalledWith(null, "", "/war room?plan=one");
    expect(storage.getItem).not.toHaveBeenCalled();
  });

  test("returns the stored token when the hash has none", () => {
    const { location, history, storage } = browser("");
    vi.mocked(storage.getItem).mockReturnValue("stored");
    expect(takeToken(location, history, storage)).toBe("stored");
    expect(storage.getItem).toHaveBeenCalledWith("ork-token");
    expect(history.replaceState).not.toHaveBeenCalled();
  });

  test("returns null when there is no stored token", () => {
    const { location, history, storage } = browser("#other");
    vi.mocked(storage.getItem).mockReturnValue(null);
    expect(takeToken(location, history, storage)).toBeNull();
  });

  test("treats storage that throws as empty", () => {
    const { location, history, storage } = browser("");
    vi.mocked(storage.getItem).mockImplementation(() => {
      throw new Error("private window");
    });
    expect(takeToken(location, history, storage)).toBeNull();
  });

  test("still uses and removes a hash token when storing it throws", () => {
    const { location, history, storage } = browser("#token=abc");
    vi.mocked(storage.setItem).mockImplementation(() => {
      throw new Error("private window");
    });
    expect(takeToken(location, history, storage)).toBe("abc");
    expect(history.replaceState).toHaveBeenCalledWith(null, "", "/war room?plan=one");
  });
});
