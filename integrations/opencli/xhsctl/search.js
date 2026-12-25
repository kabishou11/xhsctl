import { cli, Strategy } from '@jackwener/opencli/registry';
import { ArgumentError } from '@jackwener/opencli/errors';
import { nonEmptyRows, runXhsctl } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'search',
  access: 'read',
  description: 'Search Xiaohongshu notes via xhsctl native signed API (no browser)',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'query', positional: true, required: true, help: 'Search keyword' },
    { name: 'limit', type: 'int', default: 20, help: 'Maximum note rows (1-500)' },
    { name: 'sort', type: 'int', default: 0, help: '0 general, 1 latest, 2 most liked, 3 most commented, 4 most collected' },
    { name: 'note-time', type: 'int', default: 0, help: '0 any, 1 day, 2 week, 3 half-year' },
    { name: 'note-type', type: 'int', default: 0, help: '0 any, 1 video, 2 normal' },
  ],
  columns: ['rank', 'id', 'title', 'author', 'likes', 'collects', 'comments', 'published_at', 'url'],
  func: async (args) => {
    const query = String(args.query ?? '').trim();
    if (!query) throw new ArgumentError('query is required');
    const limit = Math.max(1, Math.min(Number(args.limit ?? 20) || 20, 500));
    const command = [
      'search', query, '--limit', String(limit),
      '--sort', String(Number(args.sort ?? 0) || 0),
      '--note-time', String(Number(args['note-time'] ?? 0) || 0),
      '--note-type', String(Number(args['note-type'] ?? 0) || 0),
    ];
    const data = await runXhsctl(command);
    return nonEmptyRows(data?.rows ?? data?.items, 'xhsctl search');
  },
});
