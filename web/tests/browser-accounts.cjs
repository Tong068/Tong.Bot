// Exercise the built login/delete UI with disposable API fixtures; no QQ traffic.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const assert = require('node:assert/strict');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');

async function run() {
  const reservation = http.createServer();
  await new Promise(resolve => reservation.listen(0, '127.0.0.1', resolve));
  const port = reservation.address().port;
  await new Promise(resolve => reservation.close(resolve));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) {
      try { if ((await fetch(base + '/admin/')).ok) break; } catch {}
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    // Feed the real LiveStore through EventSource callbacks, without QQ traffic.
    await page.addInitScript(() => {
      window.EventSource = class extends EventTarget {
        constructor() {
          super(); window.loginEvents = this;
          queueMicrotask(() => this.onopen?.());
        }
        close() { if (window.loginEvents === this) window.loginEvents = null; }
      };
      window.loginSequence = 0;
      window.accountChanged = () => {
        window.loginEvents.onmessage?.(new MessageEvent('message', { data: JSON.stringify({
          sequence: ++window.loginSequence, time: new Date().toISOString(), kind: 'account',
          instanceId: 'fixture', data: {},
        }) }));
      };
    });
    let account = { id: 'fixture', displayName: '扫码回归实例', profile: 'linux', device: { name: 'Tong-Linux', model: 'Linux', bound: false }, uin: 0, nickname: '', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: false };
    let qrReads = 0; let starts = 0; let deletes = 0;
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    await page.route('**/admin/api/**', async route => {
      const p = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (p === '/events') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p === '/instances/fixture/start') {
        starts++; account = { ...account, state: 'fetching-qr', connected: true };
        return route.fulfill({ json: account });
      }
      if (p === '/instances/fixture/qr') {
        qrReads++;
        if (account.online) return route.fulfill({ status: 204 });
        if (qrReads === 1) return route.fulfill({ status: 202, json: { code: 'QR_NOT_READY' } });
        return route.fulfill({ contentType: 'image/png', body: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j4t0AAAAASUVORK5CYII=', 'base64') });
      }
      if (p === '/instances/fixture' && route.request().method() === 'DELETE') {
        deletes++; account = null; return route.fulfill({ json: { ok: true } });
      }
      const json = p === '/session' ? { authenticated: true, initialized: true, username: 'fixture', csrf: 'fixture' }
        : p === '/sign/status' ? { configured: true, healthy: true, profiles: [] }
        : p === '/instances' ? (account ? [account] : []) : [];
      return route.fulfill({ json });
    });
    await page.goto(base + '/admin/#accounts');
    await page.getByRole('button', { name: '启动 / 登录' }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByText('正在等待二维码，生成后会自动显示。').waitFor();
    assert.equal(await dialog.getByRole('alert').count(), 0);
    account = { ...account, state: 'waiting-for-scan' };
    const qrReadyAt = performance.now();
    await page.evaluate(() => window.accountChanged());
    const image = dialog.getByRole('img', { name: '扫码回归实例 的 QQ 登录二维码' });
    await image.waitFor({ timeout: 1500 });
    await page.waitForFunction(() => document.querySelector('dialog img')?.naturalWidth > 0);
    const qrReadyMs = Math.round(performance.now() - qrReadyAt);
    assert.equal(starts, 1);
    account = { ...account, state: 'online-verified', online: true, hasTickets: true };
    const onlineAt = performance.now();
    await page.evaluate(() => window.accountChanged());
    await dialog.getByRole('heading', { name: 'QQ 已登录' }).waitFor({ timeout: 1500 });
    const onlineMs = Math.round(performance.now() - onlineAt);
    assert.equal(await image.count(), 0);
    await dialog.getByRole('button', { name: '完成', exact: true }).click();
    assert.equal(await page.getByRole('button', { name: '退出 QQ', exact: true }).count(), 0);
    await page.getByRole('button', { name: '删除', exact: true }).click();
    assert.equal(await dialog.getByRole('button', { name: '取消' }).evaluate(button => button === document.activeElement), true,
      JSON.stringify(await dialog.evaluate(element => ({ active: document.activeElement?.outerHTML, autofocus: element.querySelector('[autofocus]')?.outerHTML }))));
    await dialog.getByRole('button', { name: '取消' }).click(); assert.equal(deletes, 0);
    await page.getByRole('button', { name: '删除', exact: true }).click();
    await dialog.getByRole('button', { name: '确认删除' }).click();
    await page.getByRole('heading', { name: '创建你的第一个实例' }).waitFor();
    assert.equal(deletes, 1); assert.deepEqual(errors, []);
    console.log(JSON.stringify({ passed: true, checks: ['pending QR', 'QR_READY event to PNG', 'online event without manual refresh', 'delete confirmation and cancel', 'DELETE and list refresh'], qrReadyMs, onlineMs, qrReads, starts, deletes }));
  } finally {
    if (browser) await browser.close();
    child.kill();
  }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
