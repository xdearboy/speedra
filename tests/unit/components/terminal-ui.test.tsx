import { renderToString } from 'ink';
import { describe, expect, it } from 'vitest';
import { KeyboardShortcuts } from '../../../src/components/KeyboardShortcuts.js';
import { ProgressView } from '../../../src/components/ProgressView.js';
import { ResultsTable } from '../../../src/components/ResultsTable.js';
import { ServerList } from '../../../src/components/ServerList.js';
import { DEFAULT_SERVERS, serverKey } from '../../../src/config/servers.js';
import { makeCustomServerConfig } from '../../../src/services/config/custom-servers.js';
import type { CombinedResult, EnrichedServer } from '../../../src/types.js';

describe('terminal UI', () => {
  it('distinguishes endpoints and reports the failed and missing directions', () => {
    const a = makeCustomServerConfig('127.0.0.1', 5201, 'Home');
    const b = makeCustomServerConfig('::1', 5202, 'Office');
    const results = new Map<string, CombinedResult>([
      [serverKey(a), { server: a, success: false }],
      [
        serverKey(b),
        {
          server: b,
          success: false,
          upload: {
            server: b,
            metrics: null,
            error: 'Server is busy',
            success: false,
            duration: 1,
            timestamp: '',
          },
        },
      ],
    ]);
    const render = (index: number) =>
      renderToString(<ResultsTable results={results} compact index={index} />, { columns: 60 });
    expect(render(0)).toContain('127.0.0.1:5201');
    expect(render(1)).toContain('Office');
    expect(render(1)).toContain('[::1]:5202');
    expect(render(1)).toContain('Download: Not completed');
    expect(render(1)).toContain('Upload: Failed: Server is busy');
  });

  it('keeps focus visible in compact mode even without color', () => {
    const servers: EnrichedServer[] = DEFAULT_SERVERS.slice(0, 7).map(server => ({
      ...server,
      status: 'online',
      ping: 8,
      score: 0,
    }));
    const render = (focusedIndex: number) =>
      renderToString(
        <ServerList
          servers={servers}
          selected={new Set()}
          focusedIndex={focusedIndex}
          compact
          pageSize={4}
        />,
        { columns: 38 }
      );
    const focus = (index: number) =>
      render(index)
        .split('\n')
        .find(line => line.startsWith('>'));
    expect(focus(0)).toContain(servers[0].name);
    expect(focus(1)).toContain(servers[1].name);
    expect(render(1)).toContain(`${servers[1].ip}:${servers[1].port}`);
    expect(render(4)).toContain('Servers 2/2');
  });

  it('shows first leg and no fabricated speed before a sample', () => {
    const output = renderToString(
      <ProgressView
        compact
        test={{
          server: DEFAULT_SERVERS[0],
          direction: 'download',
          testIndex: 0,
          totalTests: 2,
          progress: 0,
          elapsed: 0,
          currentBandwidth: null,
          intervalData: [],
        }}
      />,
      { columns: 38 }
    );
    expect(output).toContain('Download (1/2)');
    expect(output).toContain('Waiting for first sample');
    expect(output).not.toContain('0.0 Mbits/s');
  });

  it('shows shortcuts for the active view only', () => {
    const selection = renderToString(<KeyboardShortcuts view="selection" compact />, {
      columns: 38,
    });
    const results = renderToString(
      <KeyboardShortcuts view="results" compact hasMultipleResults />,
      { columns: 38 }
    );
    const form = renderToString(<KeyboardShortcuts view="add-server" compact />, { columns: 38 });
    expect(selection).toContain('a Add');
    expect(results).toContain('Esc Back');
    expect(results).not.toContain('a Add');
    expect(form.trim()).toBe('');
  });
});
