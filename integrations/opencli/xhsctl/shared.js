// Shared helper for the xhsctl OpenCLI adapter.
// The adapter shells out to the local xhsctl binary and maps its JSON envelope
// into OpenCLI rows/errors; it never opens a browser page itself.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import {
  CliError,
  CommandExecutionError,
  EmptyResultError,
  EXIT_CODES,
} from '@jackwener/opencli/errors';

const run = promisify(execFile);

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

export async function runXhsctl(args) {
  const bin = process.env.XHSCTL_BIN || 'xhsctl';
  let stdout;
  try {
    ({ stdout } = await run(bin, ['--format', 'json', ...args], {
      maxBuffer: 32 * 1024 * 1024,
    }));
  } catch (error) {
    if (error?.code === 'ENOENT') {
      throw new CliError(
        'XHSCTL_NOT_FOUND',
        `xhsctl executable not found: ${bin}`,
        'Install xhsctl and ensure it is on PATH, or set XHSCTL_BIN to its absolute path.',
      );
    }
    const text = String(error?.stdout ?? '').trim();
    if (text) {
      try {
        const envelope = JSON.parse(text);
        if (envelope?.ok === false && envelope?.error) {
          throw mapEnvelopeError(envelope.error);
        }
      } catch (inner) {
        if (inner instanceof CliError) throw inner;
      }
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
