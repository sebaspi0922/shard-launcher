// The workers, and who does what.

/** Jobs that a worker has at once: the one it is doing and the next one. */
const JOBS_AT_ONCE = 2;

/** ms without work after which they are closed: it is the only way to get their memory back. */
const REST_AFTER = 8000;

export class Workers {
  /** `onAnswer` gets what they make; `onFailure` hears that they could not even start. */
  constructor(count, onAnswer, onFailure) {
    this.onAnswer = onAnswer;
    this.onFailure = onFailure;
    /** A thread is opened with its first job. */
    this.workers = Array.from({ length: count }, () => ({ thread: null, jobs: 0 }));
    this.resting = 0;
  }

  open(worker) {
    const thread = new Worker('worker.mjs', { type: 'module' });
    thread.onmessage = ({ data }) => {
      worker.jobs--;
      if (!this.pending) this.resting = setTimeout(() => this.close(), REST_AFTER);
      this.onAnswer(data);
    };
    thread.onerror = this.onFailure;
    return thread;
  }

  close() {
    for (const worker of this.workers) {
      worker.thread?.terminate();
      worker.thread = null;
    }
  }

  /** How many jobs have no answer yet. */
  get pending() { return this.workers.reduce((sum, worker) => sum + worker.jobs, 0); }

  get full() { return this.workers.every((worker) => worker.jobs >= JOBS_AT_ONCE); }

  /** The worker that most likely has the files of a tile in memory already: the maps go by
   * regions, and the blocks, that need the chunks around them, by groups of 2x2 tiles. */
  preferred({ task, tile: { tx, tz } }) {
    const zone = task === 'map'
      ? (tx >> 3) * 7 + (tz >> 3) * 13
      : (tx >> 1) * 7 + (tz >> 1) * 13;
    return this.workers[Math.abs(zone) % this.workers.length];
  }

  /** Hands out `jobs`, from the first, while there is room. `asked(job)` hears of each one. */
  assign(jobs, asked) {
    const waiting = [];
    for (const job of jobs) {
      if (this.full) return;
      const worker = this.preferred(job);
      if (worker.jobs < JOBS_AT_ONCE) this.send(worker, job, asked);
      else waiting.push(job);
    }
    // The ones with nothing to do help the others.
    for (const worker of this.workers) {
      if (!worker.jobs && waiting.length) this.send(worker, waiting.shift(), asked);
    }
  }

  send(worker, job, asked) {
    const { task, fresh, tile: { tx, tz } } = job;
    clearTimeout(this.resting);
    worker.thread ??= this.open(worker);
    worker.jobs++;
    worker.thread.postMessage({ task, tx, tz, fresh });
    asked(job);
  }
}
