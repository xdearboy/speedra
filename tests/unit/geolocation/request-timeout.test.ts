import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { lookupASN } from '../../../src/services/geolocation/asn-lookup.js';
import { GeolocationService } from '../../../src/services/geolocation/index.js';
import {
  getUserASN,
  getUserLocation,
  getUserPublicIP,
  lookupIP,
} from '../../../src/services/geolocation/ip-lookup.js';

describe('geolocation request deadlines', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const requests = [
    { name: 'IP location', request: () => lookupIP('192.0.2.1'), timeout: 5000 },
    { name: 'public IP', request: getUserPublicIP, timeout: 5000 },
    { name: 'user location', request: getUserLocation, timeout: 5000 },
    { name: 'user ASN', request: getUserASN, timeout: 5000 },
    { name: 'server ASN', request: () => lookupASN('192.0.2.1'), timeout: 5000 },
    {
      name: 'batch lookup',
      request: async () => {
        const service = new GeolocationService();
        await service.prefetch(['192.0.2.1']);
        return service.getServerLocation('192.0.2.1');
      },
      timeout: 8000,
    },
  ];

  it.each(requests)('aborts a stalled $name response body', async ({ request, timeout }) => {
    let signal: AbortSignal | undefined;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (_url: string, init: RequestInit) => {
        signal = init.signal ?? undefined;
        const readBody = () =>
          new Promise<never>((_resolve, reject) => {
            signal?.addEventListener('abort', () => reject(signal?.reason), { once: true });
          });
        return { ok: true, json: readBody, text: readBody };
      })
    );

    const pending = request();
    await vi.advanceTimersByTimeAsync(timeout - 1);
    expect(signal?.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(signal?.aborted).toBe(true);
    await expect(pending).resolves.toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each(requests)('clears the $name timer on fetch rejection', async ({ request }) => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')));
    await expect(request()).resolves.toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('still returns a successful response and releases its timer', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: true,
        json: async () => ({ status: 'success', lat: 50, lon: 20 }),
      })
    );
    await expect(lookupIP('192.0.2.1')).resolves.toMatchObject({ latitude: 50, longitude: 20 });
    expect(vi.getTimerCount()).toBe(0);
  });
});
