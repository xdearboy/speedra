import { describe, expect, it, vi } from 'vitest';
import { DEFAULT_SERVERS } from '../../../src/config/servers.js';
import {
  Iperf3Executor,
  type ExecutorResult,
  type ProgressUpdate,
} from '../../../src/services/network/executor.js';
import { TestQueue } from '../../../src/services/network/queue.js';

describe('queue cancellation', () => {
  it('does not report progress, completion or a second test after cancellation', async () => {
    let finish!: (value: ExecutorResult) => void;
    let emit!: (update: ProgressUpdate) => void;
    const run = vi.spyOn(Iperf3Executor.prototype, 'executeWithProgress').mockImplementation(
      (_server, _opts, onProgress) =>
        new Promise(resolve => {
          emit = onProgress;
          finish = resolve;
        })
    );
    try {
      const queue = new TestQueue();
      queue.enqueue({ server: DEFAULT_SERVERS[0], direction: 'download' });
      queue.enqueue({ server: DEFAULT_SERVERS[0], direction: 'upload' });
      const onProgress = vi.fn();
      const onComplete = vi.fn();
      const pending = queue.processQueue(onProgress, onComplete);
      queue.cancel();
      emit({ intervalBandwidthMbps: 10, elapsed: 1 });
      finish({ stdout: '', stderr: '', duration: 1, exitCode: 1 });
      await pending;
      expect(run).toHaveBeenCalledTimes(1);
      expect(onProgress).not.toHaveBeenCalled();
      expect(onComplete).not.toHaveBeenCalled();
      expect(queue.isRunning).toBe(false);
    } finally {
      run.mockRestore();
    }
  });

  it('announces each leg before execution without waiting for a progress sample', async () => {
    const events: string[] = [];
    const run = vi
      .spyOn(Iperf3Executor.prototype, 'executeWithProgress')
      .mockImplementation(async (_server, opts) => {
        events.push(opts.reverse ? 'execute download' : 'execute upload');
        return { stdout: '', stderr: '', duration: 1, exitCode: 0 };
      });
    try {
      const queue = new TestQueue();
      queue.enqueue({
        server: DEFAULT_SERVERS[0],
        options: { reverse: true },
        direction: 'download',
      });
      queue.enqueue({ server: DEFAULT_SERVERS[0], direction: 'upload' });
      await queue.processQueue(vi.fn(), vi.fn(), leg => {
        events.push(`start ${leg.direction} ${leg.testIndex + 1}/${leg.totalTests}`);
      });
      expect(events).toEqual([
        'start download 1/2',
        'execute download',
        'start upload 2/2',
        'execute upload',
      ]);
    } finally {
      run.mockRestore();
    }
  });
});
