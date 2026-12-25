import { cli, Strategy } from '@jackwener/opencli/registry';
import { nonEmptyRows, runXhsctl } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'creator-notes',
  access: 'read',
  description: 'Creator per-note analytics list (views/likes/collects/comments/shares/cover) via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'limit', type: 'int', default: 20, help: 'Maximum notes (1-500)' },
  ],
  columns: ['rank', 'id', 'title', 'date', 'views', 'likes', 'collects', 'comments', 'shares', 'cover_ctr', 'url'],
  func: async (args) => {
    const limit = Math.max(1, Math.min(Number(args.limit ?? 20) || 20, 500));
    const data = await runXhsctl(['creator', 'notes', '--with-metrics', '--limit', String(limit)]);
    return nonEmptyRows(data?.items, 'xhsctl creator-notes');
  },
});
