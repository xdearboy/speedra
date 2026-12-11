import { describe, expect, it } from 'vitest';
import { parseCliArgs } from '../../src/cli.js';
import { makeCustomServerConfig } from '../../src/services/config/custom-servers.js';
import { mergeServerConfigs } from '../../src/services/config/endpoint.js';

describe('speedra CLI', () => {
  it('accepts repeatable custom endpoints, optional names and IPv6', () => {
    const result = parseCliArgs([
      '--server',
      'localhost:5202',
      'Home Lab',
      '--server=[::1]:5203',
      '--nearest-asn',
      'as207567',
    ]);
    expect(result).toEqual({
      action: 'run',
      autoStartMode: 'nearest-asn',
      targetAsn: 'AS207567',
      servers: [
        { host: 'localhost', port: 5202, name: 'Home Lab' },
        { host: '::1', port: 5203, name: undefined },
      ],
    });
  });
  it('does not consume another option as an optional ASN or name', () => {
    const result = parseCliArgs(['--nearest-asn', '--server', 'localhost', '--help']);
    expect(result.action).toBe('help');
    expect(result.targetAsn).toBeNull();
    expect(result.servers).toEqual([{ host: 'localhost', port: 5201, name: undefined }]);
    expect(parseCliArgs(['-v']).action).toBe('version');
  });
  it.each([
    { args: ['--server'] },
    { args: ['--server', 'localhost:'] },
    { args: ['--server', 'localhost:5201x'] },
    { args: ['--server', 'localhost:65536'] },
    { args: ['--server', '999.999.999.999'] },
    { args: ['--server', '[localhost]:5201'] },
    { args: ['--nearest-asn', 'network207567'] },
    { args: ['--nearest-asn', '4294967296'] },
    { args: ['--nearest', '--nearest-asn'] },
    { args: ['--unknown'] },
  ])('rejects invalid arguments %#', ({ args }) => {
    expect(() => parseCliArgs(args)).toThrow();
  });
  it('dedupes only matching endpoints and gives explicit CLI options precedence', () => {
    const first = makeCustomServerConfig('localhost', 5201, 'Default');
    const second = makeCustomServerConfig('localhost', 5202, 'Alternate port');
    const persisted = makeCustomServerConfig('LOCALHOST', 5201, 'Saved name');
    const explicit = makeCustomServerConfig('localhost', 5201, 'CLI name');
    expect(mergeServerConfigs([first, second], [persisted], [explicit])).toEqual([
      explicit,
      second,
    ]);
  });
});
