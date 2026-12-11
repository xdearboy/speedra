import { parseServerEndpoint } from './services/config/endpoint.js';
import type { AutoStartMode } from './types.js';

export const CLI_HELP = `Usage: speedra [options]

  -h, --help                         Show this help
  -v, --version                      Print version
  --nearest                          Start the closest online server
  --nearest-asn [ASN]                 Start the closest online server in an ASN
  --server HOST[:PORT] [NAME]         Add a server for this session (repeatable)

Examples:
  speedra --nearest-asn AS207567
  speedra --server 192.168.1.10:5201 "Home Lab"
  speedra --server '[::1]:5201'
`;

interface CliServer {
  host: string;
  port: number;
  name?: string;
}

interface CliOptions {
  action: 'run' | 'help' | 'version';
  autoStartMode: AutoStartMode | null;
  targetAsn: string | null;
  servers: CliServer[];
}

export function parseCliArgs(args: readonly string[]): CliOptions {
  const options: CliOptions = {
    action: 'run',
    autoStartMode: null,
    targetAsn: null,
    servers: [],
  };

  const optValue = (index: number): string | undefined => {
    const value = args[index];
    return value !== undefined && !value.startsWith('-') ? value : undefined;
  };

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === '--help' || arg === '-h') {
      options.action = 'help';
    } else if (arg === '--version' || arg === '-v') {
      if (options.action !== 'help') options.action = 'version';
    } else if (arg === '--nearest' || arg === '--nearest-asn' || arg.startsWith('--nearest-asn=')) {
      if (options.autoStartMode) throw new Error('Choose only one nearest-server mode.');
      options.autoStartMode = arg === '--nearest' ? 'nearest' : 'nearest-asn';
      if (options.autoStartMode === 'nearest-asn') {
        const inline = arg.includes('=');
        const raw = inline ? arg.slice('--nearest-asn='.length) : optValue(i + 1);
        if (raw !== undefined) {
          const parsed = /^(?:AS\s*)?(\d{1,10})$/i.exec(raw.trim());
          const asn = parsed ? Number(parsed[1]) : NaN;
          if (!Number.isInteger(asn) || asn < 1 || asn > 4294967295) {
            throw new Error(`Invalid ASN: ${raw}. Example: --nearest-asn AS207567`);
          }
          options.targetAsn = `AS${asn}`;
          if (!inline) i++;
        }
      }
    } else if (arg === '--server' || arg.startsWith('--server=')) {
      const inline = arg.includes('=');
      const endpoint = inline ? arg.slice('--server='.length) : optValue(i + 1);
      if (!endpoint) throw new Error('--server requires a host or HOST:PORT.');
      if (!inline) i++;
      const name = optValue(i + 1);
      if (name !== undefined) i++;
      options.servers.push({ ...parseServerEndpoint(endpoint), name });
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}
