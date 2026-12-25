// Shared helper for the xhsctl OpenCLI adapter.
// The adapter shells out to the local xhsctl binary and maps its JSON envelope
// into OpenCLI rows/errors; it never opens a browser page itself.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import {
  ArgumentError,
  CliError,
  CommandExecutionError,
  EmptyResultError,
  EXIT_CODES,
} from '@jackwener/opencli/errors';

const run = promisify(execFile);
const SUBPROCESS_TIMEOUT_MS = 120_000;

function mapEnvelopeError(error) {
  const kind = String(error?.kind ?? 'failure').toUpperCase().replace(/-/g, '_');
  const mapping = {
    NOT_LOGGED_IN: ['AUTH_REQUIRED', EXIT_CODES.NOPERM],
    USAGE: ['ARGUMENT', EXIT_CODES.USAGE_ERROR],
    RATE_LIMITED: ['RATE_LIMITED', EXIT_CODES.TEMPFAIL],
    NOT_FOUND: ['EMPTY_RESULT', EXIT_CODES.EMPTY_RESULT],
    RISK_VERIFY: ['SECURITY_BLOCK', EXIT_CODES.TEMPFAIL],
  };
  const [code, exitCode] = mapping[kind] ?? [kind, EXIT_CODES.GENERIC_ERROR];
  return new CliError(code, error?.message ?? 'xhsctl command failed', error?.hint, exitCode);
}

// Positional values must not look like flags: clap would parse a leading "-"
// as an option (e.g. a crafted "--md=<path>" would trigger an unrelated
// file-writing flag on `comments`), so reject them before assembling argv.
export function positional(value, label) {
  const text = String(value ?? '').trim();
  if (!text) throw new ArgumentError(`${label} is required`);
  if (text.startsWith('-')) {
    throw new ArgumentError(
      `${label} must not start with '-' (got: ${text.slice(0, 32)})`,
    );
  }
  return text;
}

export async function runXhsctl(args) {
  const bin = process.env.XHSCTL_BIN || 'xhsctl';
  let stdout;
  try {
    ({ stdout } = await run(bin, ['--format', 'json', ...args], {
      maxBuffer: 32 * 1024 * 1024,
      timeout: SUBPROCESS_TIMEOUT_MS,
    }));
  } catch (error) {
    if (error?.code === 'ENOENT') {
      throw new CliError(
        'XHSCTL_NOT_FOUND',
        `xhsctl executable not found: ${bin}`,
        'Install xhsctl and ensure it is on PATH, or set XHSCTL_BIN to its absolute path.',
        EXIT_CODES.SERVICE_UNAVAIL,
      );
    }
    // Parse the envelope before throwing the mapped error so error identity
    // never depends on `instanceof` across possibly duplicated opencli copies.
    const text = String(error?.stdout ?? '').trim();
    let envelope = null;
    if (text) {
      try {
        envelope = JSON.parse(text);
      } catch {
        envelope = null;
      }
    }
    if (envelope?.ok === false && envelope?.error) {
      throw mapEnvelopeError(envelope.error);
    }
    if (error?.status === 2) {
      // clap-level argument error: usage text goes to stderr, no JSON envelope.
      const firstLine = String(error?.stderr ?? '').trim().split('\n')[0] ?? '';
      throw new ArgumentError(`xhsctl rejected the arguments: ${firstLine}`);
    }
    if (error?.killed || error?.signal) {
      throw new CliError(
        'TIMEOUT',
        `xhsctl ${args[0]} timed out after ${SUBPROCESS_TIMEOUT_MS / 1000}s`,
        'Retry with a smaller --limit, or run xhsctl directly to inspect progress.',
        EXIT_CODES.TEMPFAIL,
      );
    }
    throw new CommandExecutionError(
      `xhsctl ${args.join(' ')} failed: ${String(error?.stderr ?? error?.message ?? 'unknown error').trim()}`,
    );
  }
  let envelope;
  try {
    envelope = JSON.parse(stdout);
  } catch {
    throw new CommandExecutionError('xhsctl returned non-JSON output');
  }
  if (!envelope?.ok) throw mapEnvelopeError(envelope?.error ?? {});
  return envelope.data;
}

export function nonEmptyRows(rows, label) {
  if (!Array.isArray(rows) || rows.length === 0) {
    throw new EmptyResultError(label, 'Run the same command with the xhsctl CLI to inspect the full result.');
  }
  return rows;
}

export function stringifyValue(value) {
  if (value === null || value === undefined) return '';
  if (typeof value === 'object') return JSON.stringify(value);
  return String(value);
}
