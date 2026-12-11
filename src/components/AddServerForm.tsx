import { Box, Text, useInput } from 'ink';
import type React from 'react';
import { useCallback, useState } from 'react';
import { parseServerHost, parseServerPort } from '../services/config/endpoint.js';

const CAT = {
  lavender: '#b4befe',
  blue: '#89b4fa',
  sapphire: '#74c7ec',
  green: '#a6e3a1',
  red: '#f38ba8',
  subtext1: '#bac2de',
  surface1: '#45475a',
} as const;

type FormField = 'host' | 'port' | 'name' | 'save';
const FIELDS: readonly FormField[] = ['host', 'port', 'name', 'save'];

interface AddServerFormProps {
  onSubmit: (ip: string, port: number, name: string, persist: boolean) => Promise<void>;
  onCancel: () => void;
  compact?: boolean;
}

export function AddServerForm({
  onSubmit,
  onCancel,
  compact = false,
}: AddServerFormProps): React.JSX.Element {
  const [host, setHost] = useState('');
  const [port, setPort] = useState('');
  const [name, setName] = useState('');
  const [savePermanently, setSavePermanently] = useState(true);
  const [focused, setFocused] = useState<FormField>('host');
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const handleSubmit = useCallback(async (): Promise<void> => {
    setError(null);

    let parsedHost: string;
    let parsedPort: number;
    try {
      parsedHost = parseServerHost(host);
    } catch (error) {
      setFocused('host');
      setError(error instanceof Error ? error.message : 'Invalid host');
      return;
    }
    try {
      parsedPort = parseServerPort(port || '5201');
    } catch (error) {
      setFocused('port');
      setError(error instanceof Error ? error.message : 'Invalid port');
      return;
    }

    setSubmitting(true);
    try {
      await onSubmit(parsedHost, parsedPort, name.trim(), savePermanently);
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Unknown error';
      setError(message);
    } finally {
      setSubmitting(false);
    }
  }, [host, port, name, savePermanently, onSubmit]);

  useInput((input, key) => {
    if (submitting) return;

    if (key.escape) {
      onCancel();
      return;
    }

    if (key.tab || key.return) {
      setError(null);
      if (key.return && focused === 'save') {
        void handleSubmit();
      } else {
        const step = key.tab && key.shift ? -1 : 1;
        setFocused(
          current => FIELDS[(FIELDS.indexOf(current) + step + FIELDS.length) % FIELDS.length]
        );
      }
      return;
    }

    if (focused === 'save') {
      if (input === 'y' || input === 'Y') setSavePermanently(true);
      if (input === 'n' || input === 'N') setSavePermanently(false);
      return;
    }

    const printable =
      input.length > 0 &&
      !key.ctrl &&
      !key.meta &&
      [...input].every(char => char >= ' ' && char !== '\x7f');
    if (printable || key.backspace || key.delete) setError(null);
    if (focused === 'host') {
      if (key.backspace || key.delete) {
        setHost(h => h.slice(0, -1));
      } else if (printable) {
        setHost(h => h + input);
      }
    } else if (focused === 'port') {
      if (key.backspace || key.delete) {
        setPort(p => p.slice(0, -1));
      } else if (printable && /^\d+$/.test(input)) {
        setPort(p => (p.length + input.length <= 5 ? p + input : p));
      }
    } else if (focused === 'name') {
      if (key.backspace || key.delete) {
        setName(n => n.slice(0, -1));
      } else if (printable) {
        setName(n => n + input);
      }
    }
  });

  const hostColor = focused === 'host' ? CAT.lavender : CAT.subtext1;
  const portColor = focused === 'port' ? CAT.lavender : CAT.subtext1;
  const nameColor = focused === 'name' ? CAT.lavender : CAT.subtext1;
  const saveColor = focused === 'save' ? CAT.lavender : CAT.subtext1;

  const hostBg = focused === 'host' ? '#1e1e2e' : undefined;
  const portBg = focused === 'port' ? '#1e1e2e' : undefined;
  const nameBg = focused === 'name' ? '#1e1e2e' : undefined;
  const saveBg = focused === 'save' ? '#1e1e2e' : undefined;

  return (
    <Box flexDirection="column" marginY={compact ? 0 : 1} paddingX={compact ? 0 : 2}>
      <Box marginBottom={compact ? 0 : 1}>
        <Text bold color={CAT.sapphire}>
          ┌─ Add Custom iperf3 Server
        </Text>
      </Box>

      <Box marginBottom={compact ? 0 : 1} flexDirection="row" gap={1}>
        <Box width={compact ? 8 : 18}>
          <Text color={hostColor} bold>
            {focused === 'host' ? '> ' : '  '}
            {'Host'}
          </Text>
        </Box>
        <Box flexGrow={1}>
          <Text wrap="truncate-end" backgroundColor={hostBg}>
            {host}
            {focused === 'host' ? '_' : ''}
          </Text>
        </Box>
      </Box>

      <Box marginBottom={compact ? 0 : 1} flexDirection="row" gap={1}>
        <Box width={compact ? 8 : 18}>
          <Text color={portColor} bold>
            {focused === 'port' ? '> ' : '  '}
            {'Port'}
          </Text>
        </Box>
        <Box flexGrow={1}>
          <Text wrap="truncate-end" backgroundColor={portBg}>
            {port || '5201'}
            {focused === 'port' ? '_' : ''}
          </Text>
        </Box>
      </Box>

      <Box marginBottom={compact ? 0 : 1} flexDirection="row" gap={1}>
        <Box width={compact ? 8 : 18}>
          <Text color={nameColor} bold>
            {focused === 'name' ? '> ' : '  '}
            {'Name'}
          </Text>
        </Box>
        <Box flexGrow={1}>
          <Text
            wrap="truncate-end"
            backgroundColor={nameBg}
            color={name ? undefined : CAT.surface1}
          >
            {name || '(optional)'}
            {focused === 'name' ? '_' : ''}
          </Text>
        </Box>
      </Box>

      <Box marginBottom={compact ? 0 : 1} flexDirection="row" gap={1}>
        <Box width={compact ? 8 : 18}>
          <Text color={saveColor} bold>
            {focused === 'save' ? '> ' : '  '}
            {compact ? 'Save?' : 'Save permanently'}
          </Text>
        </Box>
        <Box flexGrow={1}>
          <Text wrap="truncate-end" backgroundColor={saveBg}>
            {savePermanently ? '[Y]' : '[n]'}
          </Text>
        </Box>
      </Box>

      {error && (
        <Box marginBottom={compact ? 0 : 1}>
          <Text color={CAT.red} wrap="truncate-end">
            ✗ {error}
          </Text>
        </Box>
      )}

      <Box marginBottom={0}>
        <Text color={CAT.subtext1} wrap="truncate-end">
          {submitting
            ? 'Saving…'
            : compact
              ? 'Tab/⇧Tab · ↵ Next/Save · Esc'
              : 'Tab/Shift+Tab field · Enter next/save · Esc cancel'}
        </Text>
      </Box>
    </Box>
  );
}

export default AddServerForm;
