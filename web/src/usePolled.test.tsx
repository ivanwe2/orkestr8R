import { act, renderHook } from "@testing-library/react";
import { RequestError } from "./api";
import { usePolled } from "./usePolled";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function settle<T>(pending: ReturnType<typeof deferred<T>>, value: T) {
  await act(async () => {
    pending.resolve(value);
    await pending.promise;
  });
}

describe("usePolled", () => {
  let hidden = false;

  beforeEach(() => {
    vi.useFakeTimers();
    hidden = false;
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  function visibility() {
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
  }

  test("loads at once, then ms after each answer, without overlapping requests", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const third = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise)
      .mockImplementationOnce(() => third.promise);
    const { result } = renderHook(() => usePolled(load, 1000, "key"));

    expect(load).toHaveBeenCalledTimes(1);
    expect(result.current.value).toBeUndefined();
    await settle(first, "one");
    expect(result.current.value).toBe("one");

    act(() => vi.advanceTimersByTime(999));
    expect(load).toHaveBeenCalledTimes(1);
    act(() => vi.advanceTimersByTime(1));
    expect(load).toHaveBeenCalledTimes(2);

    act(() => vi.advanceTimersByTime(5000));
    expect(load).toHaveBeenCalledTimes(2);
    await settle(second, "two");
    act(() => vi.advanceTimersByTime(999));
    expect(load).toHaveBeenCalledTimes(2);
    act(() => vi.advanceTimersByTime(1));
    expect(load).toHaveBeenCalledTimes(3);
  });

  test("an error keeps the last value and the next good answer clears it", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const third = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise)
      .mockImplementationOnce(() => third.promise);
    const { result } = renderHook(() => usePolled(load, 100, "key"));

    await settle(first, "kept");
    act(() => vi.advanceTimersByTime(100));
    const failure = new RequestError("offline", 0);
    await act(async () => {
      second.reject(failure);
      try {
        await second.promise;
      } catch {
        // The hook handles the rejection.
      }
    });
    expect(result.current.value).toBe("kept");
    expect(result.current.error).toBe(failure);

    act(() => vi.advanceTimersByTime(100));
    await settle(third, "fresh");
    expect(result.current.value).toBe("fresh");
    expect(result.current.error).toBeUndefined();
  });

  test("pauses while hidden and loads at once when visibility returns", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const { result } = renderHook(() => usePolled(load, 100, "key"));

    await settle(first, "one");
    hidden = true;
    visibility();
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(1);

    hidden = false;
    visibility();
    expect(load).toHaveBeenCalledTimes(2);
    await settle(second, "two");
    expect(result.current.value).toBe("two");
  });

  test("does not start the initial load while hidden", () => {
    hidden = true;
    const load = vi.fn(() => new Promise<string>(() => {}));
    renderHook(() => usePolled(load, 100, "key"));
    expect(load).not.toHaveBeenCalled();

    hidden = false;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(load).toHaveBeenCalledTimes(1);
  });

  test("reload asks now and cancels the old schedule", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const { result } = renderHook(() => usePolled(load, 1000, "key"));

    await settle(first, "one");
    act(() => result.current.reload());
    expect(load).toHaveBeenCalledTimes(2);
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(2);
    await settle(second, "two");
    expect(result.current.value).toBe("two");
  });

  test("a key change clears the value, aborts the old request and ignores its late answer", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const { result, rerender } = renderHook(({ key }) => usePolled(load, 1000, key), {
      initialProps: { key: "old" },
    });
    const oldSignal = load.mock.calls[0]?.[0] as AbortSignal;

    rerender({ key: "new" });
    expect(result.current.value).toBeUndefined();
    expect(result.current.error).toBeUndefined();
    expect(oldSignal.aborted).toBe(true);
    expect(load).toHaveBeenCalledTimes(2);

    await settle(first, "late old value");
    expect(result.current.value).toBeUndefined();
    await settle(second, "new value");
    expect(result.current.value).toBe("new value");
  });

  test("keeps the latest load in a ref without restarting for a new function", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const initialLoad = vi.fn((_signal: AbortSignal) => first.promise);
    const latestLoad = vi.fn((_signal: AbortSignal) => second.promise);
    const { result, rerender } = renderHook(({ load }) => usePolled(load, 100, "key"), {
      initialProps: { load: initialLoad },
    });
    const firstSignal = initialLoad.mock.calls[0]?.[0] as AbortSignal;

    rerender({ load: latestLoad });
    expect(initialLoad).toHaveBeenCalledTimes(1);
    expect(latestLoad).not.toHaveBeenCalled();
    expect(firstSignal.aborted).toBe(false);

    await settle(first, "one");
    act(() => vi.advanceTimersByTime(100));
    expect(initialLoad).toHaveBeenCalledTimes(1);
    expect(latestLoad).toHaveBeenCalledTimes(1);
    await settle(second, "two");
    expect(result.current.value).toBe("two");
  });

  test("changing ms restarts the loop and aborts the old request", () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const { rerender } = renderHook(({ ms }) => usePolled(load, ms, "key"), {
      initialProps: { ms: 100 },
    });
    const oldSignal = load.mock.calls[0]?.[0] as AbortSignal;

    rerender({ ms: 200 });
    expect(oldSignal.aborted).toBe(true);
    expect(load).toHaveBeenCalledTimes(2);
  });

  test("unmount aborts the request and stops timers, visibility and reload", async () => {
    const first = deferred<string>();
    const load = vi.fn((_signal: AbortSignal) => first.promise);
    const { result, unmount } = renderHook(() => usePolled(load, 100, "key"));
    const signal = load.mock.calls[0]?.[0] as AbortSignal;

    unmount();
    expect(signal.aborted).toBe(true);
    await settle(first, "too late");
    act(() => vi.advanceTimersByTime(1000));
    act(() => result.current.reload());
    hidden = false;
    visibility();
    expect(load).toHaveBeenCalledTimes(1);
  });

  test("unmount clears a scheduled poll", async () => {
    const first = deferred<string>();
    const load = vi.fn(() => first.promise);
    const { unmount } = renderHook(() => usePolled(load, 100, "key"));
    await settle(first, "one");

    unmount();
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(1);
  });
});
