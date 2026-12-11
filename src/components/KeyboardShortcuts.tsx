import { Text } from 'ink';
import type { AppView } from '../types.js';

export function KeyboardShortcuts({
  view,
  compact,
  hasMultipleResults = false,
}: {
  view: AppView;
  compact: boolean;
  hasMultipleResults?: boolean;
}): React.JSX.Element | null {
  switch (view) {
    case 'add-server':
      return null;
    case 'selection':
      return compact ? (
        <Text color="#bac2de" wrap="truncate-end">
          ↑↓ Space ↵ n Near a Add q Quit
        </Text>
      ) : (
        <Text color="#bac2de" wrap="truncate-end">
          ↑↓ Move · Space Select · Enter Test · n Nearest · a Add · r Reset · q Quit
        </Text>
      );
    case 'testing':
      return (
        <Text color="#bac2de" wrap="truncate-end">
          Esc Cancel · r Reset · q Quit
        </Text>
      );
    case 'results':
      return (
        <Text color="#bac2de" wrap="truncate-end">
          {hasMultipleResults ? '←→ Results · ' : ''}Esc Back · r Reset · q Quit
        </Text>
      );
  }
}

export default KeyboardShortcuts;
