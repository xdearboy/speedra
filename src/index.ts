import { createInterface } from 'node:readline';
import { CLI_HELP, parseCliArgs } from './cli.js';
import { DEFAULT_SERVERS } from './config/servers.js';
import { loadCustomServers, makeCustomServerConfig } from './services/config/custom-servers.js';
import { mergeServerConfigs } from './services/config/endpoint.js';
import { autoInstallIperf3 } from './services/network/installer.js';
import { validateIperf3 } from './services/network/validator.js';
import { getAppVersion } from './version.js';

function ask(question: string): Promise<string | null> {
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  return new Promise(resolve => {
    rl.once('close', () => resolve(null));
    rl.question(question, answer => {
      resolve(answer.trim().toLowerCase());
      rl.close();
    });
  });
}

async function main(): Promise<void> {
  let options: ReturnType<typeof parseCliArgs>;
  try {
    options = parseCliArgs(process.argv.slice(2));
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`speedra: ${message}\nRun speedra --help for usage.\n`);
    process.exitCode = 2;
    return;
  }

  if (options.action === 'help') {
    process.stdout.write(CLI_HELP);
    return;
  }
  if (options.action === 'version') {
    process.stdout.write(`speedra v${getAppVersion()}\n`);
    return;
  }
  if (!process.stdin.isTTY || !process.stdout.isTTY) {
    process.stderr.write('speedra: An interactive terminal is required for speed tests.\n');
    process.exitCode = 1;
    return;
  }

  let validation = await validateIperf3();
  if (!validation.available) {
    process.stdout.write('\n  iperf3 is not installed or not found in PATH.\n\n');
    const answer = await ask('  Install iperf3 automatically? [Y/n] ');
    if (answer !== '' && answer !== 'y' && answer !== 'yes') {
      throw new Error('Please install iperf3 manually and try again.');
    }
    process.stdout.write('\n');
    const result = await autoInstallIperf3(msg => process.stdout.write(`  ${msg}\n`));
    if (!result.success) {
      throw new Error(
        `Installation failed: ${result.error ?? 'unknown error'}. Please install iperf3 manually.`
      );
    }
    validation = await validateIperf3();
    if (!validation.available) {
      throw new Error('iperf3 is still not in PATH. Try restarting your terminal and running speedra again.');
    }
  }

  const servers = mergeServerConfigs(
    DEFAULT_SERVERS,
    await loadCustomServers(),
    options.servers.map(({ host, port, name }) => makeCustomServerConfig(host, port, name))
  );
  const { Application } = await import('./app.js');
  const app = new Application({
    servers,
    autoStartMode: options.autoStartMode,
    targetAsn: options.targetAsn,
  });
  try {
    await app.initialize();
    await app.run();
  } catch (error) {
    await app.shutdown().catch(() => undefined);
    throw error;
  }
}

void main().catch(error => {
  const message = error instanceof Error ? error.message : String(error);
  process.stderr.write(`speedra: ${message}\n`);
  process.exitCode = 1;
});
