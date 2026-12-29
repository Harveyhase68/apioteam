/** Writes run one after another, so that an older state never replaces a newer one. */
let queue: Promise<unknown> = Promise.resolve();

export function enqueue<T>(work: () => Promise<T>): Promise<T> {
  const result = queue.then(work);
  queue = result.catch(() => undefined);
  return result;
}

export const queueIdle = () => queue;
