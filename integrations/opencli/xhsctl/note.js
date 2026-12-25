import { cli, Strategy } from '@jackwener/opencli/registry';
import { CommandExecutionError } from '@jackwener/opencli/errors';
import { positional, runXhsctl } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'note',
  access: 'read',
  description: 'Read a Xiaohongshu note (summary + tags/images) via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [
    { name: 'url', positional: true, required: true, help: 'Note URL, share text, note_id or short index' },
    { name: 'xsec-token', help: 'Optional explicit xsec_token' },
    { name: 'xsec-source', help: 'Optional explicit xsec_source' },
  ],
  columns: ['id', 'title', 'author', 'likes', 'collects', 'comments', 'type', 'has_video', 'published_at', 'url'],
  func: async (args) => {
    const url = positional(args.url, 'url');
    const command = ['note', url];
    // `=` forms accept values that happen to start with '-'.
    if (args['xsec-token']) command.push(`--xsec-token=${String(args['xsec-token'])}`);
    if (args['xsec-source']) command.push(`--xsec-source=${String(args['xsec-source'])}`);
    const data = await runXhsctl(command);
    const summary = data?.summary;
    if (!summary || typeof summary !== 'object') {
      throw new CommandExecutionError('xhsctl note returned no summary object');
    }
    return [summary];
  },
});
