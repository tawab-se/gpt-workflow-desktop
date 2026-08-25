import type { ChangesetDiff } from "@/lib/ipc";

/**
 * Hardcoded three-file sample for the `?diffPreview` dev flag (W7). Never
 * imported from production code paths — see the `import.meta.env.PROD` guard
 * in `DiffPanel.tsx`, which is what actually keeps this out of a release
 * build, not this module's own innocence.
 */
export const SAMPLE_CHANGESET_DIFF: ChangesetDiff = {
  changesetId: 0,
  summary: "Add a rate limiter, tighten config validation, drop the old logger",
  files: [
    {
      path: "src/server/rateLimiter.ts",
      op: "create",
      language: "ts",
      oldText: "",
      newText: `interface Bucket {
  tokens: number;
  updatedAt: number;
}

export class RateLimiter {
  private buckets = new Map<string, Bucket>();

  constructor(
    private readonly capacity: number,
    private readonly refillPerSecond: number,
  ) {}

  tryAcquire(key: string, now = Date.now()): boolean {
    const bucket = this.buckets.get(key) ?? {
      tokens: this.capacity,
      updatedAt: now,
    };

    const elapsedSeconds = (now - bucket.updatedAt) / 1000;
    const refilled = Math.min(
      this.capacity,
      bucket.tokens + elapsedSeconds * this.refillPerSecond,
    );

    if (refilled < 1) {
      this.buckets.set(key, { tokens: refilled, updatedAt: now });
      return false;
    }

    this.buckets.set(key, { tokens: refilled - 1, updatedAt: now });
    return true;
  }
}
`,
      additions: 30,
      deletions: 0,
    },
    {
      path: "src/server/config.ts",
      op: "replace",
      language: "ts",
      oldText: `export interface ServerConfig {
  port: number;
  host: string;
}

export function loadConfig(): ServerConfig {
  const port = Number(process.env.PORT ?? 3000);
  const host = process.env.HOST ?? "0.0.0.0";
  return { port, host };
}
`,
      newText: `export interface ServerConfig {
  port: number;
  host: string;
  rateLimit: {
    capacity: number;
    refillPerSecond: number;
  };
}

function parsePort(raw: string | undefined): number {
  const port = Number(raw ?? 3000);
  if (!Number.isInteger(port) || port <= 0 || port > 65535) {
    throw new Error(\`invalid PORT: \${raw}\`);
  }
  return port;
}

export function loadConfig(): ServerConfig {
  const port = parsePort(process.env.PORT);
  const host = process.env.HOST ?? "0.0.0.0";
  const capacity = Number(process.env.RATE_LIMIT_CAPACITY ?? 20);
  const refillPerSecond = Number(process.env.RATE_LIMIT_REFILL ?? 5);
  return { port, host, rateLimit: { capacity, refillPerSecond } };
}
`,
      additions: 17,
      deletions: 2,
    },
    {
      path: "src/server/legacy/logger.js",
      op: "delete",
      language: "js",
      oldText: `function timestamp() {
  return new Date().toISOString();
}

module.exports = {
  info(message) {
    console.log(\`[\${timestamp()}] INFO \${message}\`);
  },
  error(message) {
    console.error(\`[\${timestamp()}] ERROR \${message}\`);
  },
};
`,
      newText: "",
      additions: 0,
      deletions: 11,
    },
  ],
};
