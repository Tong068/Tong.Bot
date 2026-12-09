// Real built UI with disposable API fixtures; never connects to QQ or OneBot peers.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync } = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const output = path.join(root, 'artifacts/default-nodes');

(async () => {
  const listener = http.createServer(); await new Promise(resolve => listener.listen(0, '127.0.0.1', resolve));
  const port = listener.address().port; await new Promise(resolve => listener.close(resolve));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(resolve => setTimeout(resolve, 100)); }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    let saved = { revision: 0, connections: [] }; let saves = 0;
    await page.route('**/admin/api/**', async route => {
      const request = route.request(); const p = new URL(request.url()).pathname.slice('/admin/api'.length);
      if (p === '/events') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p === '/onebot/defaults') {
        if (request.method() === 'PUT') {
          const value = request.postDataJSON();
          if (value.revision !== saved.revision) throw new Error('stale revision');
          saved = { revision: saved.revision + 1, connections: value.connections.map(({ accessToken, httpSecret, ...fields }) => ({ ...fields, hasAccessToken: !!accessToken, hasHttpSecret: !!httpSecret, status: null, revision: 1 })) }; saves++;
        }
        return route.fulfill({ json: saved });
      }
      if (p === '/onebot/connections' && request.method() !== 'GET') throw new Error('template changed running connections');
      const json = p === '/session' ? { initialized: true, authenticated: true, username: 'operator', csrf: 'fixture' }
        : p === '/settings/sign' ? { url: '', configured: false, hasToken: false, revision: 0 }
        : p === '/sign/status' ? { configured: true, healthy: true, profiles: [] } : [];
      return route.fulfill({ json });
    });
    const fits = async label => {
      if (await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1)) throw new Error(`horizontal overflow: ${label}`);
    };
    mkdirSync(output, { recursive: true });
    await page.setViewportSize({ width: 1440, height: 1000 });
    await page.goto(base + '/admin/#nodes');
    await page.getByRole('link', { name: '默认节点配置' }).click();
    await page.getByRole('heading', { name: '默认节点配置', exact: true }).waitFor();
    for (const [title, url] of [['HTTP API', null], ['HTTP 上报', 'https://example.test/events'], ['正向 WS', null], ['反向 WS', 'wss://example.test/onebot']]) {
      await page.getByRole('button', { name: `添加${title}`, exact: true }).click();
      const dialog = page.getByRole('dialog'); await dialog.waitFor();
      if (url) await dialog.getByLabel('目标 URL（必填）').fill(url);
      await dialog.getByLabel('访问令牌', { exact: true }).fill('fixture-token');
      await fits(`dialog ${title}`);
      await dialog.getByRole('button', { name: '添加到模板' }).click();
      await dialog.waitFor({ state: 'hidden' });
    }
    if (saves !== 0) throw new Error('draft was autosaved');
    await page.getByRole('button', { name: '保存默认节点', exact: true }).click();
    await page.getByText('默认节点已保存。首次生成账号配置时使用，已有账号配置不变。', { exact: true }).waitFor();
    if (saves !== 1 || saved.connections.length !== 4) throw new Error('all groups not saved together');
    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto(base + '/admin/#settings?tab=defaults');
      await page.getByRole('article', { name: '反向 WS 1', exact: true }).waitFor();
      await fits(`page ${width}`);
      await page.screenshot({ path: path.join(output, `${width}.png`), fullPage: true });
      await page.getByRole('button', { name: '编辑 反向 WS 1', exact: true }).click();
      const dialog = page.getByRole('dialog'); await dialog.waitFor();
      if (await dialog.getByLabel('访问令牌', { exact: true }).inputValue() !== '') throw new Error('saved token leaked into editor');
      await fits(`edit dialog ${width}`);
      await page.screenshot({ path: path.join(output, `edit-${width}.png`), fullPage: true });
      await dialog.press('Escape'); await dialog.waitFor({ state: 'hidden' });
      if (!await page.getByRole('button', { name: '编辑 反向 WS 1', exact: true }).evaluate(element => element === document.activeElement)) throw new Error('dialog did not restore focus');
    }
    await page.getByRole('checkbox', { name: '启用 反向 WS 1', exact: true }).check();
    await page.getByRole('button', { name: '撤销未保存修改' }).click();
    if (await page.getByRole('checkbox', { name: '启用 反向 WS 1', exact: true }).isChecked()) throw new Error('undo failed');
    if (errors.length) throw new Error(errors.join('\n'));
    console.log('Default nodes passed: four types, explicit batch save, reload, undo, no token echo, native dialog focus, 1440/390/320px, no page errors.');
  } finally { await browser?.close(); child.kill(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
