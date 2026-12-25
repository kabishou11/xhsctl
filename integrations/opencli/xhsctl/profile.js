import { cli, Strategy } from '@jackwener/opencli/registry';
import { runXhsctl, stringifyValue } from './shared.js';

cli({
  site: 'xhsctl',
  name: 'profile',
  access: 'read',
  description: 'Creator account profile (followers / following / likes / level) via xhsctl',
  domain: 'xiaohongshu.com',
  strategy: Strategy.PUBLIC,
  browser: false,
  args: [],
  columns: ['field', 'value'],
  func: async () => {
    const data = await runXhsctl(['creator', 'profile']);
    return Object.entries(data ?? {})
      .filter(([key]) => key !== 'raw')
      .map(([field, value]) => ({ field, value: stringifyValue(value) }));
  },
});
