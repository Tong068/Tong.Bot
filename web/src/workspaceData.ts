import { useCallback, useEffect, useRef, useState } from 'react';
import { errorText } from './api';

/** One owner per resource. Polling never overlaps or overwrites a completed mutation. */
export function useResource<T>(load: () => Promise<T>, enabled = true, pollMs = 5000) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const active = useRef(false);
  const version = useRef(0);
  const pending = useRef<Promise<void> | null>(null);
  const suspended = useRef(0);
  const refresh = useCallback((invalidate = false): Promise<void> => {
    if (!active.current || suspended.current) return Promise.resolve();
    // An account event may arrive after the current request took its snapshot.
    // Discard that response and coalesce events into one fresh read afterwards.
    if (invalidate) version.current++;
    if (pending.current) {
      const invalidatedVersion = version.current;
      return invalidate ? pending.current.then(() => {
        if (version.current === invalidatedVersion) return refresh();
      }) : pending.current;
    }
    const requestVersion = version.current;
    setLoading(true);
    const request: Promise<void> = Promise.resolve().then(load).then(value => {
        if (active.current && requestVersion === version.current) { setData(value); setError(''); }
      }).catch(cause => {
        if (active.current && requestVersion === version.current) setError(errorText(cause));
      }).finally(() => {
        if (active.current && requestVersion === version.current) setLoading(false);
        if (pending.current === request) pending.current = null;
      });
    pending.current = request;
    return request;
  }, [load]);
  useEffect(() => {
    if (!enabled) return;
    active.current = true;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      if (pollMs === 0 || document.visibilityState !== 'hidden') await refresh();
      if (!disposed && pollMs > 0) timer = setTimeout(poll, pollMs);
    }
    const visible = () => { if (pollMs > 0 && document.visibilityState !== 'hidden') void refresh(); };
    void poll();
    document.addEventListener('visibilitychange', visible);
    return () => { disposed = true; active.current = false; version.current++; pending.current = null; clearTimeout(timer); document.removeEventListener('visibilitychange', visible); };
  }, [enabled, refresh, pollMs]);
  const replace = useCallback((update: (current: T | null) => T) => {
    version.current++;
    setData(update); setError(''); setLoading(false);
  }, []);
  const suspend = useCallback(() => {
    suspended.current++; version.current++;
    setLoading(false);
    let released = false;
    return () => { if (!released) { released = true; suspended.current--; } };
  }, []);
  return { data, error, loading, refresh, replace, suspend };
}
export type Resource<T> = ReturnType<typeof useResource<T>>;
