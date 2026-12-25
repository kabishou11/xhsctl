import { cli, Strategy } from '@jackwener/opencli/registry';
import { ArgumentError } from '@jackwener/opencli/errors';
import { nonEmptyRows, runXhsctl } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'comments',
  access: 'read',
  description: 'Read comments (top-level + nested replies) via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'url', positional: true, required: true, help: 'Note URL, share text, note_id or short index' },
    { name: 'limit', type: 'int', default: 100, help: 'Maximum top-level comments to fetch (1-500)' },
    { name: 'xsec-token', help: 'Optional explicit xsec_token' },
  ],
  columns: ['rank', 'author', 'text', 'likes', 'time', 'is_reply', 'reply_to'],
  func: async (args) => {
    const url = String(args.url ?? '').trim();
    if (!url) throw new ArgumentError('url is required');
    const limit = Math.max(1, Math.min(Number(args.limit ?? 100) || 100, 500));
    const command = ['comments', url, '--limit', String(limit)];
    if (args['xsec-token']) command.push('--xsec-token', String(args['xsec-token']));
    const data = await runXhsctl(command);
    return nonEmptyRows(data?.rows, 'xhsctl comments');
  },
});
