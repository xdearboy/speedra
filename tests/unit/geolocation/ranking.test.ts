import { describe, expect, it } from 'vitest';
import { DEFAULT_SERVERS, serverKey } from '../../../src/config/servers.js';
import { computeDistances } from '../../../src/hooks/useGeolocation.js';

const first = { ...DEFAULT_SERVERS[0], ip: '127.0.0.1', port: 5200 };
const second = { ...first, port: 5201, location: DEFAULT_SERVERS[1].location };

describe('ranking servers by endpoint', () => {
  it('distinguishes ports and skips a closer offline server for nearest', () => {
    const pings = new Map([
      [serverKey(first), null],
      [serverKey(second), 12],
    ]);
    const ranked = computeDistances([first, second], first.location, pings);
    expect(ranked.find(s => s.port === first.port)).toMatchObject({
      status: 'offline',
      isNearest: false,
    });
    expect(ranked.find(s => s.isNearest)).toMatchObject({
      port: second.port,
      ping: 12,
      status: 'online',
    });
  });

  it('does not recommend an unreachable server', () => {
    expect(
      computeDistances([first], first.location, new Map([[serverKey(first), null]]))[0].isNearest
    ).toBe(false);
  });

  it('handles zero-distance and sub-millisecond loopback timing', () => {
    expect(
      computeDistances([first], first.location, new Map([[serverKey(first), 0]]))[0]
    ).toMatchObject({
      score: 0,
      status: 'online',
      isNearest: true,
    });
  });
});
