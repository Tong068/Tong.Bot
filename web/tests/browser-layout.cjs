// Built CSS and real native dialogs; all API responses are isolated fixtures.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync, writeFileSync } = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const output = path.join(root, 'artifacts/webui-layout');
const account = { id: 'fixture', displayName: '测试账号', profile: 'linux-x64-3.2.35-54395', device: { name: 'Tong-Linux', model: 'Linux', guidHex: 'fixture', bound: false }, uin: 0, nickname: '', state: 'connected', connected: true, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: false };
async function run() {
  const server = http.createServer(); await new Promise(r => server.listen(0, '127.0.0.1', r));
  const port = server.address().port; await new Promise(r => server.close(r));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(r => setTimeout(r, 100)); }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    let scenario = 'normal'; const errors = []; const checks = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.route('**/admin/api/**', async route => {
      const p = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (p === '/events' || p === '/debug/activity') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p.endsWith('/qr')) return route.fulfill({ status: 409, json: { error: { code: 'QR_NOT_READY' } } });
      if (scenario === 'error' && ['/instances', '/onebot/connections', '/catalog', '/logs'].includes(p)) return route.fulfill({ status: 503, json: { error: 'fixture unavailable' } });
      const row = scenario === 'long' ? { ...account, displayName: 'LongAccountName'.repeat(9), device: { ...account.device, name: '设备名称'.repeat(16) } } : account;
      const connection = { id: 'connection', name: scenario === 'long' ? '长连接名称'.repeat(12) : '测试连接', instanceId: row.id, kind: 'reverse_ws', enabled: false, url: 'ws://localhost/' + 'long-path'.repeat(scenario === 'long' ? 35 : 1), heartbeatSeconds: 15, reconnectSeconds: 3, requestTimeoutSeconds: 15, reportSelfMessage: true, hasAccessToken: true, revision: 1, status: { id: 'connection', transport: 'reverse_ws', state: 'disabled' } };
      const json = p === '/session' ? { authenticated: scenario !== 'setup', initialized: scenario !== 'setup', username: 'UI 验收', csrf: 'fixture' }
        : p === '/settings/sign' ? { url: 'http://localhost:8081', hasToken: true, configured: true, revision: 1 }
        : p === '/sign/status' ? { configured: true, healthy: false, state: 'checking', error: null, profiles: [{ profile: account.profile, available: false, transport: '' }] }
        : p === '/instances' ? (scenario === 'empty' ? [] : [row])
        : p === '/onebot/connections' ? (scenario === 'empty' ? [] : [connection]) : [];
      return route.fulfill({ json });
    });
    mkdirSync(output, { recursive: true });
    const assertFit = async label => {
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1);
      if (overflow) {
        await page.screenshot({ path: path.join(output, 'overflow.png'), fullPage: true });
        const elements = await page.evaluate(() => [...document.querySelectorAll('main *')].filter(e => e.getBoundingClientRect().right > innerWidth + 1).slice(0, 10).map(e => ({ tag: e.tagName, class: e.className, right: e.getBoundingClientRect().right, width: e.getBoundingClientRect().width })));
        throw new Error(`${label} at ${JSON.stringify(page.viewportSize())}: horizontal overflow ${JSON.stringify(elements)}`);
      }
    };
    let visitId = 0;
    const visit = async (hash, heading) => { await page.goto(`${base}/admin/?fixture=${++visitId}#${hash}`); await page.getByRole('heading', { name: heading, exact: true }).waitFor(); await assertFit(hash); };
    const checkDialog = async (trigger, name, drawer = false) => {
      await trigger.click(); const dialog = page.getByRole('dialog'); await dialog.waitFor();
      const rect = await dialog.boundingBox(); const view = page.viewportSize();
      if (drawer ? Math.abs(rect.x) > 1 : Math.abs(rect.x + rect.width / 2 - view.width / 2) > 2 || Math.abs(rect.y + rect.height / 2 - view.height / 2) > 2) throw new Error(`${name}: incorrect position ${JSON.stringify(rect)}`);
      if (rect.x < -1 || rect.y < -1 || rect.x + rect.width > view.width + 1 || rect.y + rect.height > view.height + 1) throw new Error(`${name}: outside viewport`);
      if (await dialog.evaluate(d => d.scrollWidth > d.clientWidth + 1)) throw new Error(`${name}: content overflows horizontally`);
      for (let i = 0; i < 3; i++) {
        await page.keyboard.press('Tab');
        const focus = await dialog.evaluate(d => ({ inside: d.contains(document.activeElement), chrome: !document.hasFocus(), active: document.activeElement?.outerHTML.slice(0, 180) }));
        if (!focus.inside && !focus.chrome) throw new Error(`${name}: background received focus ${JSON.stringify(focus)}`);
      }
      if (name === 'create') await page.screenshot({ path: path.join(output, `${view.width}-${view.height}-create.png`), fullPage: true });
      await page.keyboard.press('Escape'); await dialog.waitFor({ state: 'hidden' });
      if (!await trigger.evaluate(el => el === document.activeElement)) throw new Error(`${name}: focus did not return to trigger`);
      checks.push({ width: view.width, height: view.height, dialog: name });
    };
    for (const [width, height] of [[1440, 1000], [768, 900], [390, 844], [320, 568], [390, 400]]) {
      await page.setViewportSize({ width, height });
      scenario = 'setup'; await page.goto(base + '/admin/'); await page.getByRole('heading', { name: '初始化控制台' }).waitFor(); await assertFit('setup');
      await page.screenshot({ path: path.join(output, `${width}-${height}-setup.png`), fullPage: true });
      scenario = 'normal'; await visit('accounts', '账号与实例');
      await checkDialog(page.getByRole('button', { name: '创建实例', exact: true }), 'create');
      await checkDialog(page.getByRole('button', { name: '导入登录态', exact: true }), 'import');
      await checkDialog(page.getByRole('button', { name: '配置', exact: true }), 'edit');
      await checkDialog(page.getByRole('button', { name: '二维码', exact: true }), 'qr');
      await checkDialog(page.getByRole('button', { name: '导出', exact: true }), 'export');
      await checkDialog(page.getByRole('button', { name: '停止', exact: true }), 'stop');
      await checkDialog(page.getByRole('button', { name: '删除', exact: true }), 'delete-account');
      await checkDialog(page.getByRole('button', { name: '退出管理登录' }), 'logout-admin');
      await visit('nodes', 'OneBot 连接');
      await checkDialog(page.getByRole('button', { name: '新增连接', exact: true }), 'connection-create');
      await checkDialog(page.getByRole('button', { name: '编辑 测试连接' }), 'connection-edit');
      await checkDialog(page.getByRole('button', { name: '删除 测试连接' }), 'connection-delete');
      if (width <= 760) await checkDialog(page.getByRole('button', { name: '打开导航菜单' }), 'navigation', true);
      else {
        await page.mouse.move(width - 5, 5); const before = await page.locator('.workspace').boundingBox();
        await page.locator('.tong-desktop-sidebar').hover(); const after = await page.locator('.workspace').boundingBox();
        if (before.x !== after.x) throw new Error('Sidebar hover shifted workspace');
      }
      for (const state of ['normal', 'empty', 'error', 'long']) {
        scenario = state;
        for (const [hash, heading] of [['overview', '运行概览'], ['accounts', '账号与实例'], ['nodes', 'OneBot 连接'], ['logs', 'QQ 日志'], ['debug', '开发者工具'], ['settings', '系统设置']]) {
          await visit(hash, heading);
          if (state === 'long' && hash === 'accounts') await page.getByText('LongAccountName'.repeat(9), { exact: true }).waitFor();
          if (state === 'long' && hash === 'nodes') await page.getByRole('heading', { name: '长连接名称'.repeat(12) }).waitFor();
          await assertFit(`${state}/${hash}`);
        }
      }
      scenario = 'normal'; await visit('settings', '系统设置');
      await page.getByRole('button', { name: '界面外观' }).click();
      await page.locator('section').getByRole('button', { name: '深色', exact: true }).click();
      await page.getByRole('button', { name: '签名服务', exact: true }).click();
      await page.screenshot({ path: path.join(output, `${width}-${height}-dark.png`), fullPage: true }); await assertFit('dark');
      await page.getByRole('button', { name: '界面外观' }).click(); await page.locator('section').getByRole('button', { name: '浅色', exact: true }).click();
    }
    if (errors.length) throw new Error(errors.join('\n'));
    writeFileSync(path.join(output, 'result.json'), JSON.stringify({ passed: true, checks, errors }, null, 2));
    console.log(JSON.stringify({ passed: true, dialogChecks: checks.length, viewports: 5, screenshots: output }));
  } finally { if (browser) await browser.close(); child.kill(); }
}
run().catch(error => { console.error(error.stack); process.exitCode = 1; });
