export type Page = 'overview' | 'accounts' | 'nodes' | 'debug' | 'logs' | 'settings';
export function readRoute() {
  const [path, query = ''] = location.hash.slice(1).split('?');
  const page = path === 'connections' ? 'nodes' : path;
  return { page: (['overview', 'accounts', 'nodes', 'debug', 'logs', 'settings'].includes(page) ? page : 'overview') as Page, account: new URLSearchParams(query).get('account') ?? '' };
}
export function pageLink(page: Page, account = '') { return `#${page}${account ? `?${new URLSearchParams({ account })}` : ''}`; }
