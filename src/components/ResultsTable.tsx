import { stripVTControlCharacters } from 'node:util';
import { Box, Text } from 'ink';
import type { CombinedResult, DirectionResult } from '../types.js';
import { formatBandwidth, formatLatency } from '../utils/format.js';

interface Props {
  results: ReadonlyMap<string, CombinedResult>;
  compact?: boolean;
  index?: number;
}

function clean(value: string): string {
  return stripVTControlCharacters(value)
    .replace(/[\p{Cc}\s]+/gu, ' ')
    .trim();
}

function describeDirection(result: DirectionResult | undefined): string {
  if (!result) return 'Not completed';
  if (!result.success || !result.metrics) {
    return `Failed: ${clean(result.error ?? '') || 'No measurement'}`;
  }
  return formatBandwidth(result.metrics.bandwidth.normalized);
}

export function ResultsTable({ results, compact = false, index = 0 }: Props): React.JSX.Element {
  const size = results.size;
  if (size === 0) return <Text>No results yet</Text>;
  const page = Math.max(0, Math.min(index, size - 1));
  const result = Array.from(results.values())[page];
  const server = result.server;
  const endpoint = `${server.ip.includes(':') ? `[${server.ip}]` : server.ip}:${server.port}`;
  const rtt =
    result.upload?.metrics?.latency?.normalized ?? result.download?.metrics?.latency?.normalized;
  const tcp = 'ping' in server && typeof server.ping === 'number' ? server.ping : null;

  return (
    <Box
      flexDirection="column"
      paddingX={compact ? 0 : 1}
      borderStyle={compact ? undefined : 'round'}
      borderColor="#45475a"
    >
      <Text bold color="#cba6f7">
        Result {page + 1}/{size}
      </Text>
      <Text bold wrap="truncate-end">
        {clean(server.name ?? server.ip)}
      </Text>
      <Text color="#a6adc8" wrap="truncate-middle">
        {endpoint}
      </Text>
      <Text wrap="truncate-end">
        {rtt !== undefined
          ? `RTT: ${formatLatency(rtt)}`
          : tcp !== null
            ? `TCP connect: ${formatLatency(tcp)}`
            : 'Latency: —'}
      </Text>
      {(['download', 'upload'] as const).map(direction => {
        const measurement = result[direction];
        const label = direction === 'download' ? '↓ Download' : '↑ Upload';
        return (
          <Text
            key={direction}
            wrap="truncate-end"
            color={measurement ? (measurement.success ? '#a6e3a1' : '#f38ba8') : '#a6adc8'}
          >
            {label}: {describeDirection(measurement)}
          </Text>
        );
      })}
    </Box>
  );
}

export default ResultsTable;
