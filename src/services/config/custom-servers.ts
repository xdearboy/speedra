import fs from 'node:fs/promises';
import { isIP } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { type ServerConfig, serverKey } from '../../config/servers.js';
import { parseServerHost, parseServerPort } from './endpoint.js';

function getConfigDir(): string {
  const home = os.homedir();
  const platform = process.platform;

  if (platform === 'darwin') {
    return path.join(home, 'Library', 'Application Support', 'speedra');
  }
  if (platform === 'win32') {
    const appData = process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local');
    return path.join(appData, 'speedra');
  }
  const xdgConfig = process.env.XDG_CONFIG_HOME || path.join(home, '.config');
  return path.join(xdgConfig, 'speedra');
}

const CONFIG_DIR = getConfigDir();
const CONFIG_PATH = path.join(CONFIG_DIR, 'servers.json');

interface StoredServer extends ServerConfig {
  isCustom: true;
}

interface ConfigFile {
  servers: StoredServer[];
}

async function ensureConfigDir(): Promise<void> {
  try {
    await fs.mkdir(CONFIG_DIR, { recursive: true });
  } catch {}
}

export async function loadCustomServers(): Promise<ServerConfig[]> {
  try {
    const content = await fs.readFile(CONFIG_PATH, 'utf-8');
    const data: unknown = JSON.parse(content);
    if (!data || typeof data !== 'object' || !('servers' in data) || !Array.isArray(data.servers)) {
      return [];
    }
    const servers: ServerConfig[] = [];
    for (const entry of data.servers as unknown[]) {
      if (
        !entry ||
        typeof entry !== 'object' ||
        !('ip' in entry) ||
        typeof entry.ip !== 'string' ||
        !('port' in entry) ||
        typeof entry.port !== 'number'
      )
        continue;
      try {
        const name = 'name' in entry && typeof entry.name === 'string' ? entry.name : undefined;
        servers.push(
          makeCustomServerConfig(
            parseServerHost(entry.ip),
            parseServerPort(String(entry.port)),
            name
          )
        );
      } catch {
        // Ignore invalid entries without preventing valid ones from loading.
      }
    }
    return servers;
  } catch {
    return [];
  }
}

export function makeCustomServerConfig(ip: string, port: number, name?: string): ServerConfig {
  const displayName = name?.trim() || (isIP(ip) === 6 ? `[${ip}]:${port}` : `${ip}:${port}`);
  const id = `custom-${ip.replace(/\./g, '-')}-${port}`;

  return {
    id,
    ip,
    port,
    name: displayName,
    location: {
      city: 'Custom',
      country: 'Custom',
      countryCode: 'XX',
      latitude: 0,
      longitude: 0,
    },
    asn: {
      number: 'N/A',
      organization: 'Custom',
    },
    distance: null,
    isNearest: false,
  };
}

export async function saveCustomServer(config: ServerConfig): Promise<void> {
  await ensureConfigDir();

  const servers = (await loadCustomServers()).map(
    (server): StoredServer => ({ ...server, isCustom: true })
  );
  const existing = servers.findIndex(s => serverKey(s) === serverKey(config));
  if (existing !== -1) {
    servers[existing] = { ...config, isCustom: true };
  } else {
    servers.push({ ...config, isCustom: true });
  }
  const data: ConfigFile = { servers };

  await fs.writeFile(CONFIG_PATH, JSON.stringify(data, null, 2), 'utf-8');
}

export async function removeCustomServer(id: string): Promise<void> {
  try {
    const content = await fs.readFile(CONFIG_PATH, 'utf-8');
    const data = JSON.parse(content) as ConfigFile;

    data.servers = data.servers.filter(s => s.id !== id);

    await fs.writeFile(CONFIG_PATH, JSON.stringify(data, null, 2), 'utf-8');
  } catch {}
}
