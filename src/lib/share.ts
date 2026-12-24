/**
 * Asking again while the first answer is still on its way waits for that
 * answer. A drive can take until the user has dealt with a macOS pop-up, and
 * the window asks every few seconds: the questions must not pile up.
 */
export function shareUnfinished<T>(ask: () => Promise<T>): () => Promise<T> {
  let open: Promise<T> | null = null;
  return () => (open ??= ask().finally(() => { open = null; }));
}
