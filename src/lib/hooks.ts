import { useCallback, useEffect, useRef, useState } from "react";
import { message } from "./format";

/** Call `fn` now and then every `ms`, but only while active and visible. */
export function usePolling(fn: () => Promise<void>, ms: number, active: boolean) {
  const latest = useRef(fn);
  latest.current = fn;
  useEffect(() => {
    if (!active) return;
    let timer: number | undefined;
    let stopped = false;
    // Chained timeouts: a slow reply delays the next poll instead of piling up.
    const tick = async () => {
      if (!document.hidden) await latest.current();
      if (!stopped) timer = window.setTimeout(tick, ms);
    };
    void tick();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [ms, active]);
}

/** Tracks one running action at a time and the error of the last one. */
export function useTask() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async (name: string, fn: () => Promise<void>) => {
    setBusy(name);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(null);
    }
  }, []);
  return { busy, error, setError, run };
}

/** A set of selected keys. */
export function useSelection() {
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const toggle = useCallback((keys: string[], on: boolean) => {
    setSelected((current) => {
      const next = new Set(current);
      for (const k of keys) on ? next.add(k) : next.delete(k);
      return next;
    });
  }, []);
  const replace = useCallback((keys: string[]) => setSelected(new Set(keys)), []);
  return { selected, toggle, replace };
}
