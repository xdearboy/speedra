import { isIP } from 'node:net';
import { type ServerConfig, serverKey } from '../../config/servers.js';

const HOST_LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i;
const DEFAULT_PORT = 5201;

export function parseServerHost(input: string): string {
  const value = input.trim();
  const host = value.startsWith('[') && value.endsWith(']') ? value.slice(1, -1) : value;
  if (isIP(host)) return host;
  const dns = host.endsWith('.') ? host.slice(0, -1) : host;
  if (
    value === host &&
    dns.length > 0 &&
    dns.length <= 253 &&
    !(/^[\d.]+$/.test(dns) && dns.includes('.')) &&
    dns.split('.').every(label => HOST_LABEL.test(label))
  ) {
    return host;
  }
  throw new Error('Invalid host. Use an IP address or hostname.');
}

export function parseServerPort(input: string): number {
  const value = input.trim();
  const port = /^\d{1,5}$/.test(value) ? Number(value) : NaN;
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('Invalid port. Use 1–65535.');
  }
  return port;
}

export function parseServerEndpoint(input: string): { host: string; port: number } {
  const value = input.trim();
  if (isIP(value) === 6) return { host: value, port: DEFAULT_PORT };
  if (value.startsWith('[')) {
    const match = /^\[([^\]]+)\](?::(.*))?$/.exec(value);
    if (!match || isIP(match[1]) !== 6) throw new Error('Use [IPv6]:PORT for IPv6 with a port.');
    return {
      host: match[1],
      port: match[2] === undefined ? DEFAULT_PORT : parseServerPort(match[2]),
    };
  }
  const [host, rawPort, ...remaining] = value.split(':');
  if (remaining.length) throw new Error('Use [IPv6]:PORT for IPv6 with a port.');
  return {
    host: parseServerHost(host),
    port: rawPort === undefined ? DEFAULT_PORT : parseServerPort(rawPort),
  };
}

export function mergeServerConfigs(
  ...groups: ReadonlyArray<readonly ServerConfig[]>
): ServerConfig[] {
  const merged = new Map<string, ServerConfig>();
  for (const group of groups) {
    for (const server of group) {
      merged.set(serverKey(server), server);
    }
  }
  return [...merged.values()];
}
