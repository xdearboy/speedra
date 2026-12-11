import { execa } from 'execa';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_SERVERS } from '../../../src/config/servers.js';
import { Iperf3Executor } from '../../../src/services/network/executor.js';

vi.mock('execa', () => ({ execa: vi.fn(async () => ({ stdout: '', stderr: '', exitCode: 0 })) }));
const server = { ...DEFAULT_SERVERS[0], ip: '127.0.0.1', port: 3333 };

describe.each(['standard', 'progress'] as const)('iperf3 %s port selection', mode => {
  beforeEach(() => vi.clearAllMocks());
  it.each([
    [false, undefined, '3333'],
    [true, undefined, '3333'],
    [true, 5002, '5002'],
  ] as const)('reverse=%s port=%s passes -p %s', async (reverse, port, expected) => {
    const runner = new Iperf3Executor();
    const opts = port === undefined ? { reverse } : { reverse, port };
    if (mode === 'standard') await runner.execute(server, opts);
    else await runner.executeWithProgress(server, opts, () => {});
    const args = ['-c', '127.0.0.1', '-p', expected, '-P', '8', '-t', '10', '-J'];
    if (reverse) args.push('-R');
    expect(execa).toHaveBeenCalledWith('iperf3', args);
  });
});
