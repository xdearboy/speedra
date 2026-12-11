import { useCallback, useEffect, useRef, useState } from 'react';
import type { ServerConfig } from '../config/servers.js';
import { serverKey } from '../config/servers.js';
import type { TestComplete } from '../services/network/queue.js';
import { TestQueue } from '../services/network/queue.js';
import { Parser } from '../services/parser/index.js';
import type { CombinedResult, CurrentTest, DirectionResult, TestMetrics } from '../types.js';

function buildTestResult(completion: TestComplete): DirectionResult {
  const { server, result } = completion;
  const parser = new Parser();

  const success = result.exitCode === 0;
  let metrics: TestMetrics | null = null;
  let error: string | null = null;

  if (success && result.stdout) {
    const parsed = parser.parse(result.stdout);
    if (parsed.success) {
      metrics = {
        bandwidth: { normalized: parsed.data.bandwidth.normalized },
        latency: parsed.data.latency ? { normalized: parsed.data.latency.normalized } : undefined,
      };
    } else {
      error = parsed.error;
    }
  } else if (!success) {
    error = result.stderr || `iperf3 exited with code ${result.exitCode}`;
  }

  return {
    server,
    metrics,
    success: success && metrics !== null,
    error,
    duration: result.duration,
    timestamp: new Date().toISOString(),
  };
}

interface TestRunnerState {
  running: boolean;
  currentTest: CurrentTest | null;
  results: Map<string, CombinedResult>;
}

export interface UseTestRunnerReturn {
  running: boolean;
  currentTest: CurrentTest | null;
  results: Map<string, CombinedResult>;
  runTests: (servers: ReadonlyArray<ServerConfig>) => Promise<boolean>;
  cancelTests: () => void;
  resetTests: () => void;
}

export function useTestRunner(): UseTestRunnerReturn {
  const [state, setState] = useState<TestRunnerState>({
    running: false,
    currentTest: null,
    results: new Map<string, CombinedResult>(),
  });

  const queueRef = useRef<TestQueue | null>(null);

  useEffect(
    () => () => {
      queueRef.current?.cancel();
      queueRef.current = null;
    },
    []
  );

  const runTests = useCallback(async (servers: ReadonlyArray<ServerConfig>): Promise<boolean> => {
    if (queueRef.current !== null || servers.length === 0) return false;

    const queue = new TestQueue();
    queueRef.current = queue;

    for (const server of servers) {
      queue.enqueue({ server, options: { reverse: true }, direction: 'download' });
      queue.enqueue({ server, direction: 'upload' });
    }

    // Results belong to the current run. All selected endpoints still appear together.
    setState({ running: true, currentTest: null, results: new Map() });

    const TEST_DURATION = 10;

    try {
      await queue.processQueue(
        progress => {
          if (queueRef.current !== queue) return;
          const { server, update, testIndex, totalTests, direction } = progress;
          const { intervalBandwidthMbps, elapsed } = update;
          const pct = Math.min(100, Math.round((elapsed / TEST_DURATION) * 100));

          setState(s => {
            const prevIntervalData =
              s.currentTest &&
              serverKey(s.currentTest.server) === serverKey(server) &&
              s.currentTest.direction === direction
                ? s.currentTest.intervalData
                : [];

            return {
              ...s,
              currentTest: {
                server,
                progress: pct,
                currentBandwidth: intervalBandwidthMbps,
                elapsed,
                intervalData: [...prevIntervalData, intervalBandwidthMbps],
                testIndex,
                totalTests,
                direction,
              },
            };
          });
        },

        completion => {
          if (queueRef.current !== queue) return;
          const testResult = buildTestResult(completion);

          setState(s => {
            const key = serverKey(completion.server);
            const prev = s.results.get(key) ?? {
              server: completion.server,
              success: false,
            };
            const updated: CombinedResult = {
              ...prev,
              server: completion.server,
              [completion.direction]: testResult,
              success:
                completion.direction === 'download'
                  ? (prev.upload?.success ?? false) && testResult.success
                  : (prev.download?.success ?? false) && testResult.success,
            };
            return {
              ...s,
              results: new Map(s.results).set(key, updated),
            };
          });
        },
        leg => {
          if (queueRef.current !== queue) return;
          setState(s => ({
            ...s,
            currentTest: {
              ...leg,
              progress: 0,
              currentBandwidth: null,
              elapsed: 0,
              intervalData: [],
            },
          }));
        }
      );
      return queueRef.current === queue;
    } catch (error) {
      if (queueRef.current === queue) throw error;
      return false;
    } finally {
      if (queueRef.current === queue) {
        queueRef.current = null;
        setState(s => ({ ...s, running: false, currentTest: null }));
      }
    }
  }, []);

  const cancelTests = useCallback((): void => {
    if (queueRef.current) {
      queueRef.current.cancel();
      queueRef.current = null;
    }
    setState(s => ({ ...s, running: false, currentTest: null }));
  }, []);

  const resetTests = useCallback((): void => {
    cancelTests();
    setState(s => ({ ...s, results: new Map() }));
  }, [cancelTests]);

  return {
    running: state.running,
    currentTest: state.currentTest,
    results: state.results,
    runTests,
    cancelTests,
    resetTests,
  };
}
