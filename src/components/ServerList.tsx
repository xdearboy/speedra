import { Box, Text } from 'ink';
import type React from 'react';
import { serverKey } from '../config/servers.js';
import type { EnrichedServer } from '../types.js';
import { ServerItem } from './ServerItem.js';

interface Props {
  servers: ReadonlyArray<EnrichedServer>;
  selected: ReadonlySet<string>;
  focusedIndex: number;
  compact?: boolean;
  pageSize?: number;
}

export function ServerList({
  servers,
  selected,
  focusedIndex,
  compact = false,
  pageSize = 5,
}: Props): React.JSX.Element {
  const totalPages = Math.max(1, Math.ceil(servers.length / pageSize));
  const currentPage = Math.max(0, Math.min(totalPages - 1, Math.floor(focusedIndex / pageSize)));
  const pageStart = currentPage * pageSize;
  const pageEnd = Math.min(pageStart + pageSize, servers.length);
  const visibleServers = servers.slice(pageStart, pageEnd);
  const focused = servers[focusedIndex];

  return (
    <Box flexDirection="column" marginY={compact ? 0 : 1}>
      {compact ? (
        <Text bold color="#b4befe" wrap="truncate-end">
          Servers {currentPage + 1}/{totalPages}
        </Text>
      ) : (
        <Box flexDirection="row" justifyContent="space-between">
          <Text bold color="#b4befe">
            Available Servers
          </Text>
          {totalPages > 1 && (
            <Text color="#45475a">
              {currentPage + 1}/{totalPages} ↑↓ to scroll
            </Text>
          )}
        </Box>
      )}
      {!compact && <Text color="#45475a">{'─'.repeat(48)}</Text>}
      {visibleServers.map((server, idx) => {
        const globalIndex = pageStart + idx;
        return (
          <ServerItem
            key={serverKey(server)}
            server={server}
            selected={selected.has(serverKey(server))}
            focused={globalIndex === focusedIndex}
            compact={compact}
          />
        );
      })}
      {compact && focused && (
        <Text color="#a6adc8" wrap="truncate-middle">
          {focused.ip.includes(':') ? `[${focused.ip}]` : focused.ip}:{focused.port}
        </Text>
      )}
      {!compact && totalPages > 1 && (
        <Box marginTop={0}>
          <Text color="#585b70">
            {pageStart + 1}–{pageEnd} of {servers.length} servers
            {currentPage > 0 ? '  ↑ prev' : ''}
            {currentPage < totalPages - 1 ? '  ↓ next' : ''}
          </Text>
        </Box>
      )}
    </Box>
  );
}

export default ServerList;
