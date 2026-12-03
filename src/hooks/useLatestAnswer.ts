import { useEffect, useRef, useState } from 'react';

/** How long an answer may take before a loading state is shown. */
const SLOW_AFTER_MS = 300;

export interface LatestAnswer<T> {
  /** The newest answer that was applied, kept while a newer one is pending. */
  data: T | null;
  /** The request key `data` answers. */
  dataKey: string | null;
  /** The failure for the current key, as thrown by the fetcher. */
  error: unknown;
  /** Whether the current key's answer has not arrived yet. */
  pending: boolean;
  /** Whether the current key's answer is taking longer than a moment. */
  slow: boolean;
}

/**
 * Fetch an answer for `key` after a short debounce, keeping only answers for
 * the key that is current when they arrive. Typing is fast, so an answer for
 * an older key is dropped rather than shown under newer input. The previous
 * answer stays visible until the new one arrives, so lists do not flicker.
 * A null key clears everything and requests nothing.
 */
export function useLatestAnswer<T>(
  key: string | null,
  fetcher: (key: string) => Promise<T>,
  debounceMs: number,
): LatestAnswer<T> {
  const [data, setData] = useState<T | null>(null);
  const [dataKey, setDataKey] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [slow, setSlow] = useState(false);
  const currentKey = useRef<string | null>(key);
  // The fetcher is read when the timer fires, so callers need not memoise it.
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;

  useEffect(() => {
    currentKey.current = key;
    setSlow(false);
    if (key === null) {
      setData(null);
      setDataKey(null);
      setError(null);
      return;
    }
    const slowTimer = setTimeout(() => {
      if (currentKey.current === key) setSlow(true);
    }, SLOW_AFTER_MS);
    const fetchTimer = setTimeout(() => {
      fetcherRef
        .current(key)
        .then(answer => {
          if (currentKey.current !== key) return;
          setData(answer);
          setDataKey(key);
          setError(null);
          setSlow(false);
        })
        .catch(e => {
          if (currentKey.current !== key) return;
          setDataKey(key);
          setError(e ?? 'unknown error');
          setSlow(false);
        });
    }, debounceMs);
    return () => {
      clearTimeout(slowTimer);
      clearTimeout(fetchTimer);
    };
  }, [key, debounceMs]);

  const current = key !== null && dataKey === key;
  return {
    data,
    dataKey,
    error: current ? error : null,
    pending: key !== null && !current,
    slow: slow && key !== null && !current,
  };
}
