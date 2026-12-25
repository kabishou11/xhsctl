import { cli, Strategy } from '@jackwener/opencli/registry';
import { ArgumentError } from '@jackwener/opencli/errors';
import { runXhsctl } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'creator-stats',
  access: 'read',
  description: 'Creator Center 7/30-day overview with daily trend via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'period', default: 'seven', choices: ['seven', 'thirty'], help: 'seven (7 days) or thirty (30 days)' },
  ],
  columns: ['key', 'label', 'total', 'trend'],
  func: async (args) => {
    const period = String(args.period ?? 'seven');
    if (!['seven', 'thirty'].includes(period)) throw new ArgumentError('period must be seven or thirty');
    const data = await runXhsctl(['creator', 'stats', '--period', period]);
    return (data?.metrics ?? []).map((metric) => ({
      key: metric.key,
      label: metric.label,
      total: metric.total ?? null,
      trend: Array.isArray(metric.series) ? metric.series.join(' → ') : '',
    }));
  },
});
