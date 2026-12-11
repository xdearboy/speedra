import { createRequire } from 'node:module';

declare const APP_BUILD_VERSION: string | undefined;

export function getAppVersion(): string {
  if (typeof APP_BUILD_VERSION === 'string' && APP_BUILD_VERSION.length > 0) {
    return APP_BUILD_VERSION;
  }
  try {
    const require = createRequire(import.meta.url);
    const pkg: unknown = require('../package.json');
    if (pkg && typeof pkg === 'object' && 'version' in pkg && typeof pkg.version === 'string') {
      return pkg.version;
    }
  } catch {
    // Standalone builds use the version injected at compile time.
  }
  return 'unknown';
}
