import { cli, Strategy } from '@jackwener/opencli/registry';
import { ArgumentError } from '@jackwener/opencli/errors';
import { runXhsctl, stringifyValue } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'creator-note-detail',
  access: 'read',
  description: 'Creator single-note analytics detail (base stats / audience / trends) via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'note-id', positional: true, required: true, help: 'Note ID or Creator note-detail URL' },
  ],
  columns: ['section', 'metric', 'value'],
  func: async (args) => {
    const noteId = String(args['note-id'] ?? '').trim();
    if (!noteId) throw new ArgumentError('note-id is required');
    const data = await runXhsctl(['creator', 'note-detail', noteId]);
    const rows = [];
    for (const [key, value] of Object.entries(data?.note ?? {})) {
      rows.push({ section: 'note', metric: key, value: stringifyValue(value) });
    }
    for (const [key, value] of Object.entries(data?.stats ?? {})) {
      rows.push({ section: 'stats', metric: key, value: stringifyValue(value) });
    }
    for (const source of data?.audience?.sources ?? []) {
      rows.push({
        section: 'audience_source',
        metric: source.title ?? '',
        value: `share=${stringifyValue(source.share)} impressions=${stringifyValue(source.impressions)} views=${stringifyValue(source.views)} interactions=${stringifyValue(source.interactions)}`,
      });
    }
    for (const group of ['gender', 'age', 'city', 'interest']) {
      for (const item of data?.audience?.[group] ?? []) {
        rows.push({ section: `audience_${group}`, metric: item.title ?? '', value: stringifyValue(item.value) });
      }
    }
    return rows;
  },
});
