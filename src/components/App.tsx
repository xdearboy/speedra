import { Box, Text, useApp, useInput, useStdout } from 'ink';
import type React from 'react';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { ServerConfig } from '../config/servers.js';
import { DEFAULT_SERVERS, serverKey } from '../config/servers.js';
import { computeDistances, useGeolocation } from '../hooks/useGeolocation.js';
import { useTestRunner } from '../hooks/useTestRunner.js';
import { makeCustomServerConfig, saveCustomServer } from '../services/config/custom-servers.js';
import { tcpPing } from '../services/geolocation/ping.js';
import type { AppView, AutoStartMode, EnrichedServer } from '../types.js';
import { AddServerForm } from './AddServerForm.js';
import { ErrorDisplay } from './ErrorDisplay.js';
import { KeyboardShortcuts } from './KeyboardShortcuts.js';
import { ProgressView } from './ProgressView.js';
import { ResultsTable } from './ResultsTable.js';
import { ServerList } from './ServerList.js';
import { StatusBar } from './StatusBar.js';
import { TitleBar } from './TitleBar.js';

interface AppState {
  servers: EnrichedServer[];
  selectedServers: Set<string>;
  userLocation: import('../types.js').Location | null;
  focusedIndex: number;
  view: AppView;
  error: string | null;
  status: string;
}

interface AppProps {
  autoStartMode?: AutoStartMode | null;
  targetAsn?: string | null;
  initialServers?: ServerConfig[];
}

function buildInitialState(servers: ServerConfig[] = DEFAULT_SERVERS): AppState {
  return {
    servers: servers.map(s => ({
      ...s,
      ping: null,
      score: null,
      status: 'checking' as const,
    })),
    selectedServers: new Set<string>(),
    userLocation: null,
    focusedIndex: 0,
    view: 'selection',
    error: null,
    status: 'Ready',
  };
}

export function App({
  autoStartMode = null,
  targetAsn = null,
  initialServers = DEFAULT_SERVERS,
}: AppProps): React.JSX.Element {
  const { exit } = useApp();
  const { stdout } = useStdout();

  const [resultIndex, setResultIndex] = useState(0);
  const [state, setState] = useState<AppState>(() => buildInitialState(initialServers));

  const {
    running,
    currentTest,
    results: testResults,
    runTests,
    cancelTests: cancelTestRunner,
    resetTests,
  } = useTestRunner();

  const stableServers = useRef(initialServers).current;
  const {
    userLocation,
    userASN,
    enrichedServers,
    loading: geoLoading,
  } = useGeolocation(stableServers);

  useEffect(() => {
    if (!geoLoading && enrichedServers.length > 0) {
      setState(s => ({ ...s, servers: enrichedServers, userLocation, status: 'Ready' }));
    }
  }, [geoLoading, enrichedServers, userLocation]);

  const [terminalSize, setTerminalSize] = useState(() => ({
    columns: stdout?.columns ?? 80,
    rows: stdout?.rows ?? 24,
  }));

  useEffect(() => {
    if (!stdout) return;
    function handleResize(): void {
      setTerminalSize({ columns: stdout.columns ?? 80, rows: stdout.rows ?? 24 });
    }
    stdout.on('resize', handleResize);
    return () => {
      stdout.off('resize', handleResize);
    };
  }, [stdout]);

  const setError = useCallback((error: string | null): void => {
    setState(s => ({ ...s, error }));
  }, []);

  const handleServerSelect = useCallback((ip: string): void => {
    setState(s => {
      const next = new Set(s.selectedServers);
      if (next.has(ip)) {
        next.delete(ip);
      } else {
        next.add(ip);
      }
      return { ...s, selectedServers: next };
    });
  }, []);

  const moveFocusUp = useCallback((): void => {
    setState(s => ({ ...s, focusedIndex: Math.max(0, s.focusedIndex - 1) }));
  }, []);

  const moveFocusDown = useCallback((): void => {
    setState(s => ({
      ...s,
      focusedIndex: Math.min(s.servers.length - 1, s.focusedIndex + 1),
    }));
  }, []);

  const finishTests = useCallback((completed: boolean): void => {
    if (completed) {
      setResultIndex(0);
      setState(s => ({ ...s, view: 'results', status: 'Tests complete' }));
    }
  }, []);

  const failTests = useCallback((error: unknown): void => {
    setState(s => ({
      ...s,
      view: 'selection',
      status: 'Test failed',
      error: error instanceof Error ? error.message : String(error),
    }));
  }, []);

  const startTests = useCallback((): void => {
    setState(s => {
      if (running || s.selectedServers.size === 0) return s;
      return {
        ...s,
        view: 'testing',
        error: null,
        status: `Testing ${s.selectedServers.size} server(s)...`,
      };
    });

    const selectedEndpoints = state.selectedServers;
    if (running || selectedEndpoints.size === 0) return;

    const serversToTest = state.servers.filter(
      srv => selectedEndpoints.has(serverKey(srv)) && srv.status === 'online'
    );
    if (serversToTest.length === 0) {
      setState(s => ({
        ...s,
        view: 'selection',
        status: 'Ready',
        error: 'No selected servers are online.',
      }));
      return;
    }
    void runTests(serversToTest).then(finishTests, failTests);
  }, [running, state.selectedServers, state.servers, runTests, finishTests, failTests]);

  const cancelTests = useCallback((): void => {
    cancelTestRunner();
    setResultIndex(0);
    setState(s => ({
      ...s,
      view: testResults.size > 0 ? 'results' : 'selection',
      status: 'Cancelled',
    }));
  }, [cancelTestRunner, testResults.size]);

  const resetResults = useCallback((): void => {
    resetTests();
    setResultIndex(0);
    setState(prev => ({
      ...prev,
      selectedServers: new Set<string>(),
      userLocation: !geoLoading ? userLocation : null,
      focusedIndex: 0,
      view: 'selection',
      error: null,
      status: 'Ready',
    }));
  }, [resetTests, geoLoading, userLocation]);

  const startSingleServerTest = useCallback(
    (server: EnrichedServer, statusLabel: string): void => {
      if (running) return;

      setState(s => ({
        ...s,
        selectedServers: new Set([serverKey(server)]),
        view: 'testing',
        error: null,
        status: statusLabel,
      }));

      void runTests([server]).then(finishTests, failTests);
    },
    [running, runTests, finishTests, failTests]
  );

  const selectNearestAndStart = useCallback((): void => {
    if (running) return;
    const nearest =
      state.servers.find(srv => srv.isNearest && srv.status === 'online') ??
      state.servers.find(srv => srv.status === 'online');
    if (!nearest) {
      setError(geoLoading ? 'Waiting for server checks…' : 'No online servers found.');
      return;
    }
    startSingleServerTest(nearest, `Testing nearest server ${nearest.ip}...`);
  }, [geoLoading, running, setError, state.servers, startSingleServerTest]);

  const handleAddServer = useCallback(
    async (ip: string, port: number, name: string, persist: boolean): Promise<void> => {
      const config = makeCustomServerConfig(ip, port, name);

      if (persist) {
        try {
          await saveCustomServer(config);
        } catch (err) {
          const message = err instanceof Error ? err.message : 'Unknown error';
          setError(`Failed to save server: ${message}`);
          return;
        }
      }

      const newEnrichedServer: EnrichedServer = {
        ...config,
        ping: null,
        score: null,
        status: 'checking',
      };

      setState(s => ({
        ...s,
        servers: [
          ...s.servers.filter(server => serverKey(server) !== serverKey(config)),
          newEnrichedServer,
        ],
        view: 'selection',
      }));

      void (async () => {
        try {
          const ping = await tcpPing(ip, port);
          const pingMap = new Map([[serverKey(config), ping]]);
          const enriched = computeDistances([config], userLocation, pingMap);
          if (enriched.length > 0) {
            setState(s => ({
              ...s,
              servers: s.servers.map(srv =>
                srv.ip === ip && srv.port === port ? { ...enriched[0], isNearest: false } : srv
              ),
            }));
          }
        } catch {
          setState(s => ({
            ...s,
            servers: s.servers.map(srv =>
              srv.ip === ip && srv.port === port ? { ...srv, status: 'offline' } : srv
            ),
          }));
        }
      })();
    },
    [userLocation, setError]
  );

  const autoStartedRef = useRef(false);
  useEffect(() => {
    if (autoStartedRef.current) return;
    if (!autoStartMode || geoLoading || running) return;
    if (!state.servers.length) return;
    const stillAllChecking = state.servers.every(s => s.status === 'checking');
    if (stillAllChecking) return;

    if (autoStartMode === 'nearest') {
      const nearest =
        state.servers.find(srv => srv.isNearest && srv.status === 'online') ??
        state.servers.find(srv => srv.status === 'online');
      if (!nearest) {
        autoStartedRef.current = true;
        setError('No online servers found.');
        return;
      }
      autoStartedRef.current = true;
      startSingleServerTest(nearest, `Auto mode: nearest (${nearest.ip})`);
      return;
    }

    const nearest =
      state.servers.find(srv => srv.isNearest && srv.status === 'online') ??
      state.servers.find(srv => srv.status === 'online');
    const asnToMatch = targetAsn ?? (userASN?.number !== 'AS?' ? userASN?.number : null);
    const matchedByAsn = asnToMatch
      ? state.servers.find(srv => srv.asn.number === asnToMatch && srv.status === 'online')
      : undefined;
    const target = matchedByAsn ?? nearest;
    if (!target) {
      autoStartedRef.current = true;
      setError('No online servers found.');
      return;
    }

    autoStartedRef.current = true;
    if (matchedByAsn) {
      startSingleServerTest(target, `Auto mode: nearest in ${asnToMatch} (${target.ip})`);
    } else {
      startSingleServerTest(
        target,
        `Auto mode: ${asnToMatch} not found, fallback nearest (${target.ip})`
      );
    }
  }, [
    autoStartMode,
    geoLoading,
    running,
    startSingleServerTest,
    state.servers,
    targetAsn,
    userASN,
    setError,
  ]);

  useInput((input, key) => {
    if (state.view === 'add-server') return;
    if (input === 'q') {
      exit();
      return;
    }

    if (state.view === 'selection') {
      if (key.upArrow) {
        moveFocusUp();
        return;
      }
      if (key.downArrow) {
        moveFocusDown();
        return;
      }
      if (input === ' ') {
        const focused = state.servers[state.focusedIndex];
        if (focused && focused.status === 'online') handleServerSelect(serverKey(focused));
        return;
      }
      if (key.return) {
        if (state.selectedServers.size > 0) {
          startTests();
        } else {
          setError('Please select at least one server before starting.');
        }
        return;
      }
      if (input === 'n') {
        selectNearestAndStart();
        return;
      }
      if (input === 'a' && !geoLoading) {
        setState(s => ({ ...s, view: 'add-server' }));
        return;
      }
    }

    if (state.view === 'results') {
      if (key.leftArrow || key.upArrow) {
        setResultIndex(index => Math.max(0, index - 1));
        return;
      }
      if (key.rightArrow || key.downArrow) {
        setResultIndex(index => Math.min(Math.max(0, testResults.size - 1), index + 1));
        return;
      }
    }

    if (key.escape) {
      if (running) {
        cancelTests();
      } else if (state.view === 'results') {
        setState(s => ({ ...s, view: 'selection', selectedServers: new Set(), status: 'Ready' }));
      }
      return;
    }

    if (input === 'r') {
      resetResults();
      return;
    }
  });

  const { servers, selectedServers, focusedIndex, view, error, status } = state;
  const compact = terminalSize.columns < 90 || terminalSize.rows < 40;
  const pageSize = compact
    ? Math.max(1, Math.min(7, terminalSize.rows - 6))
    : Math.max(1, Math.min(5, Math.floor((terminalSize.rows - 21) / 3)));

  return (
    <Box
      flexDirection="column"
      paddingX={compact ? 0 : 1}
      paddingY={compact ? 0 : 1}
      width={terminalSize.columns}
    >
      <TitleBar compact={compact} />
      <StatusBar userLocation={userLocation} status={status} compact={compact} />
      {error &&
        (compact ? (
          <Text color="#f38ba8" wrap="truncate-end">
            ✗ {error}
          </Text>
        ) : (
          <ErrorDisplay type="Error" message={error} />
        ))}

      {view === 'selection' && (
        <ServerList
          servers={servers}
          selected={selectedServers}
          focusedIndex={focusedIndex}
          compact={compact}
          pageSize={pageSize}
        />
      )}

      {view === 'testing' && currentTest && (
        <ProgressView key={currentTest.testIndex} test={currentTest} compact={compact} />
      )}
      {view === 'testing' && !currentTest && (
        <Box marginY={1}>
          <Text color="cyan">Preparing tests...</Text>
        </Box>
      )}

      {view === 'results' && (
        <ResultsTable results={testResults} compact={compact} index={resultIndex} />
      )}

      {view === 'add-server' && (
        <AddServerForm
          compact={compact}
          onSubmit={handleAddServer}
          onCancel={() => setState(s => ({ ...s, view: 'selection' }))}
        />
      )}

      <KeyboardShortcuts view={view} compact={compact} hasMultipleResults={testResults.size > 1} />
    </Box>
  );
}

export default App;
