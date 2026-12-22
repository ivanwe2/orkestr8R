import { useCallback, useEffect, useRef, useState } from "react";
import type { RequestError } from "./api";

type PollState<T> = {
  key: string;
  value: T | undefined;
  error: RequestError | undefined;
};

function isAbortError(cause: unknown): boolean {
  return (
    typeof cause === "object" &&
    cause !== null &&
    "name" in cause &&
    cause.name === "AbortError"
  );
}

export function usePolled<T>(
  load: (signal: AbortSignal) => Promise<T>,
  ms: number,
  key: string,
): { value: T | undefined; error: RequestError | undefined; reload: () => void } {
  const loadRef = useRef(load);
  loadRef.current = load;

  const reloadRef = useRef<() => void>(() => {});
  const reload = useCallback(() => reloadRef.current(), []);
  const previousKey = useRef(key);
  const [state, setState] = useState<PollState<T>>({ key, value: undefined, error: undefined });

  useEffect(() => {
    if (previousKey.current === key) return;
    previousKey.current = key;
    setState({ key, value: undefined, error: undefined });
  }, [key]);

  useEffect(() => {
    let stopped = false;
    let generation = 0;
    let controller: AbortController | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const clearTimer = () => {
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
    };

    const ask = async () => {
      if (stopped || document.hidden) return;
      clearTimer();
      const mine = ++generation;
      controller?.abort();
      const current = new AbortController();
      controller = current;

      const isCurrent = () =>
        !stopped && generation === mine && controller === current && !current.signal.aborted;

      try {
        const value = await loadRef.current(current.signal);
        if (!isCurrent()) return;
        setState({ key, value, error: undefined });
      } catch (cause) {
        if (!isCurrent() || isAbortError(cause)) return;
        setState((previous) => ({
          key,
          value: previous.key === key ? previous.value : undefined,
          error: cause as RequestError,
        }));
      } finally {
        if (!stopped && generation === mine && controller === current) {
          controller = undefined;
          if (!document.hidden) {
            timer = setTimeout(() => void ask(), ms);
          }
        }
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        generation += 1;
        clearTimer();
        controller?.abort();
        controller = undefined;
      } else {
        void ask();
      }
    };

    reloadRef.current = () => void ask();
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (!document.hidden) void ask();

    return () => {
      stopped = true;
      generation += 1;
      clearTimer();
      controller?.abort();
      controller = undefined;
      document.removeEventListener("visibilitychange", onVisibilityChange);
      reloadRef.current = () => {};
    };
  }, [key, ms]);

  const current = state.key === key ? state : undefined;
  return { value: current?.value, error: current?.error, reload };
}
