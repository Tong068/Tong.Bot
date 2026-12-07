// Production-bundle log viewer regression with disposable API fixtures only.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync, writeFileSync } = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname, '../..');
const output = path.join(root, 'artifacts/logging-ui');
const account = { id: 'one', displayName: '测试主账号', uin: 123456, nickname: '测试主账号', profile: 'linux-x64-3.2.35-54395', state: 'online', online: true, connected: true, tokenReady: true, signHealthy: true, error: null, hasTickets: true, device: { name: 'fixture', bound: true } };
const baseLog = { streamId: 'fixture', time: '2026-12-07T08:00:00Z', instanceId: 'one', account: 123456, accountName: '测试主账号', kind: 'lifecycle', direction: 'system', category: 'account', level: 'INFO', chatType: '', chatId: 0, chatName: '', senderId: 0, senderName: '' };
const logs = [
  { ...baseLog, eventId: '1', summary: '账号已上线', code: 'D2_AUTHENTICATED' },
  { ...baseLog, eventId: '2', kind: 'message', direction: 'in', category: 'message', chatType: 'group', chatId: 987654, chatName: '图片测试群', senderId: 456789, senderName: '张三', summary: '看看这张图[图片][表情:14]', content: '看看这张图{image:07070707070707070707070707070707}{face:14}', code: 'MESSAGE_RECEIVED' },
  { ...baseLog, eventId: '3', category: 'signing', level: 'WARN', summary: '无法连接签名服务', requestId: 'message-one', code: 'SIGNING_SERVER_DISCONNECTED', hint: '检查签名服务是否运行以及网络是否可达。' },
  { ...baseLog, eventId: '4', kind: 'message', direction: 'out', category: 'message', level: 'WARN', summary: '消息发送结果未知，请先核实，避免重复发送：[图片]', requestId: 'message-one', parentRequestId: 'http-one', durationMs: 20000, code: 'REQUEST_TIMEOUT' },
];
(async () => {
  mkdirSync(output, { recursive: true });
  const probe = http.createServer(); await new Promise(r => probe.listen(0, '127.0.0.1', r));
  const port = probe.address().port; await new Promise(r => probe.close(r));
  const origin = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let n = 0; n < 100; n++) { try { if ((await fetch(origin + '/admin/')).ok) break; } catch {} await new Promise(r => setTimeout(r, 100)); }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ viewport: { width: 1440, height: 1000 }, reducedMotion: 'reduce' });
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    await page.route('**/admin/api/**', async route => {
      const endpoint = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (endpoint === '/events') return route.fulfill({ contentType: 'text/event-stream', body: 'data: {"kind":"stream_ready","streamId":"fixture","data":{"baseline":0}}\n\n' });
      const value = endpoint === '/session' ? { authenticated: true, initialized: true, username: '日志验收', csrf: 'fixture' }
        : endpoint === '/instances' ? [account] : endpoint === '/logs' ? logs
          : endpoint === '/sign/status' ? { configured: true, healthy: true, state: 'healthy', profiles: [] } : [];
      return route.fulfill({ json: value });
    });
    await page.goto(origin + '/admin/#logs');
    await page.getByText('看看这张图[图片][表情:14]', { exact: false }).waitFor();
    assert.equal(await page.getByRole('listitem').count(), 4);
    await page.screenshot({ path: path.join(output, 'desktop.png'), fullPage: true });
    const imageRow = page.getByRole('listitem').filter({ hasText: '看看这张图' });
    await imageRow.getByRole('button', { name: '详情', exact: true }).click();
    await page.getByRole('dialog').locator('.log-protocol-content').waitFor();
    assert.ok((await page.getByRole('dialog').locator('.log-protocol-content').textContent()).includes('image:070707'));
    await page.keyboard.press('Escape');
    const presets = page.getByRole('group', { name: '日志视图', exact: true });
    await presets.locator('.log-preset-options').screenshot({ path: path.join(output, 'log-presets.png') });
    await presets.locator('label').filter({ hasText: '异常' }).click();
    assert.ok(await page.getByRole('radio', { name: '异常', exact: true }).isChecked());
    assert.equal(await page.getByRole('listitem').count(), 2);
    await page.getByLabel('分类', { exact: true }).selectOption('signing');
    assert.equal(await page.getByRole('listitem').count(), 1);
    await page.getByRole('button', { name: '重置筛选' }).click();
    await page.getByLabel('搜索日志', { exact: true }).fill('message-one');
    assert.equal(await page.getByRole('listitem').count(), 2);
    await page.getByRole('button', { name: '重置筛选' }).click();
    await page.getByRole('radio', { name: '全部活动', exact: true }).focus();
    await page.keyboard.press('ArrowRight');
    assert.ok(await page.getByRole('radio', { name: '消息收发', exact: true }).isChecked());
    assert.equal(await page.getByRole('listitem').count(), 2);
    await page.getByRole('button', { name: '深色', exact: true }).click();
    await presets.locator('.log-preset-options').screenshot({ path: path.join(output, 'log-presets-dark.png') });
    await page.screenshot({ path: path.join(output, 'desktop-dark.png'), fullPage: true });
    await page.getByRole('button', { name: '浅色', exact: true }).click();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: path.join(output, 'mobile.png'), fullPage: true });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), 'mobile page must not overflow');
    await page.getByRole('listitem').filter({ hasText: '看看这张图' }).getByRole('button', { name: '详情', exact: true }).click();
    const dialog = page.getByRole('dialog'); await dialog.waitFor();
    assert.ok(await dialog.evaluate(d => d.scrollWidth <= d.clientWidth + 1), 'details must wrap long identifiers');
    await page.screenshot({ path: path.join(output, 'mobile-detail.png'), fullPage: true });
    assert.deepEqual(errors, []);
    writeFileSync(path.join(output, 'result.json'), JSON.stringify({ passed: true, checks: ['image brief', 'ICQQ media marker', 'presets', 'keyboard selection', 'category', 'request correlation', 'dark appearance', 'mobile layout', 'mobile details'], errors }, null, 2));
    console.log('Log viewer: 9 browser checks passed.');
  } finally { if (browser) await browser.close(); child.kill(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
