// Built UI with strict API fixtures. No signing contexts or QQ traffic.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const assert = require('node:assert/strict');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const profiles = ['linux-x64-3.2.35-54395', 'macos-x64-7.0.3-54395'];
async function run() {
  const reservation = http.createServer(); await new Promise(resolve => reservation.listen(0, '127.0.0.1', resolve));
  const port = reservation.address().port; await new Promise(resolve => reservation.close(resolve)); const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(resolve => setTimeout(resolve, 100)); }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ reducedMotion: 'reduce' }); const errors = []; page.on('pageerror', error => errors.push(error.message));
    let mac = false; const accounts = []; const mutations = [];
    await page.route('**/admin/api/**', async route => {
      const request = route.request(); const p = new URL(request.url()).pathname.slice('/admin/api'.length);
      if (p === '/events') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p === '/session') return route.fulfill({ json: { authenticated: true, initialized: true, username: 'fixture', csrf: 'fixture' } });
      if (p === '/sign/status') return route.fulfill({ json: { configured: true, healthy: true, state: 'healthy', profiles: profiles.map((profile, i) => ({ profile, available: !i || mac })) } });
      if (p === '/instances' && request.method() === 'GET') return route.fulfill({ json: accounts });
      if (p === '/onebot/connections') return route.fulfill({ json: [] });
      if (p === '/instances' && request.method() === 'POST') {
        const body = request.postDataJSON(); assert.deepEqual(Object.keys(body).sort(), body.deviceName ? ['deviceName', 'displayName', 'profile'] : ['displayName', 'profile']); assert.ok(profiles.includes(body.profile)); assert.ok(body.profile !== profiles[1] || mac); mutations.push(body);
        const item = { id: `fixture-${accounts.length}`, displayName: body.displayName, profile: body.profile, device: { name: body.deviceName || 'Synthetic', model: 'Synthetic', bound: false }, uin: 0, nickname: '', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: false }; accounts.push(item); return route.fulfill({ json: item });
      }
      throw new Error(`Unexpected API request ${request.method()} ${p}`);
    });
    await page.goto(base + '/admin/#accounts'); await page.getByRole('button', { name: '创建实例', exact: true }).click(); const dialog = page.getByRole('dialog');
    assert.equal(await dialog.getByRole('option', { name: /Mac QQ.*不可用/ }).isDisabled(), true);
    await dialog.getByText(/Mac SDK 要求 Tong.sign 运行于 Linux x64/).waitFor(); await dialog.getByRole('button', { name: '取消' }).click();
    mac = true; await page.reload();
    for (const [i, profile] of profiles.entries()) {
      await page.getByRole('button', { name: '创建实例', exact: true }).click();
      await dialog.getByLabel('实例名称').fill(`Synthetic ${i}`); await dialog.getByLabel('协议版本').selectOption(profile);
      assert.equal(mutations.length, i, 'selection must not submit');
      await dialog.getByText(/与 Bot 所在电脑的操作系统无关/).waitFor(); await dialog.getByRole('button', { name: '创建实例', exact: true }).click(); await dialog.waitFor({ state: 'hidden' });
      await page.getByText(`Synthetic ${i}`, { exact: true }).waitFor();
    }
    await page.reload(); await page.getByRole('row').filter({ hasText: 'Synthetic 1' }).getByRole('button', { name: '配置', exact: true }).click();
    assert.equal(await dialog.getByLabel('协议版本').inputValue(), profiles[1]); assert.equal(await dialog.getByLabel('协议版本').isDisabled(), true);
    await dialog.getByRole('button', { name: '取消' }).click(); assert.deepEqual(mutations.map(m => m.profile), profiles); assert.deepEqual(errors, []);
    console.log('PASS built browser: unavailable Mac, Linux/Mac selection, explicit save, reload, immutable saved profile; API fixtures only');
  } finally { if (browser) await browser.close(); child.kill(); }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
