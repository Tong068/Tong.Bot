// Built UI with isolated settings fixtures; never sends a QQ message.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync } = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const output = path.join(root, 'artifacts/music-settings');
const defaultUrl = 'https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong';

(async () => {
  const listener = http.createServer(); await new Promise(r => listener.listen(0, '127.0.0.1', r));
  const port = listener.address().port; await new Promise(r => listener.close(r));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(r => setTimeout(r, 100)); }
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    let saved = { musicSignUrl: '', defaultUrl, revision: 0 }; let saves = 0;
    await page.route('**/admin/api/**', async route => {
      const request = route.request(); const p = new URL(request.url()).pathname.slice('/admin/api'.length);
      if (p === '/events' || p === '/debug/activity') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p === '/settings/music') {
        if (request.method() === 'PUT') { const value = request.postDataJSON(); if (value.revision !== saved.revision) throw new Error('stale revision'); saved = { ...saved, ...value, revision: saved.revision + 1 }; saves++; }
        return route.fulfill({ json: saved });
      }
      const json = p === '/session' ? { initialized: true, authenticated: true, username: 'operator', csrf: 'fixture' }
        : p === '/settings/sign' ? { url: '', configured: false, hasToken: false, revision: 0 }
        : p === '/sign/status' ? { configured: false, healthy: false, state: 'unconfigured', profiles: [] } : [];
      return route.fulfill({ json });
    });
    mkdirSync(output, { recursive: true });
    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(base + '/admin/#settings');
      await page.getByRole('button', { name: '音乐卡片', exact: true }).click();
      const input = page.getByLabel('音卡 API 地址'); await input.waitFor();
      if (await input.getAttribute('placeholder') !== defaultUrl) throw new Error('default endpoint missing');
      await input.fill('ftp://example.invalid/card'); await input.press('Tab');
      await page.getByRole('button', { name: '保存音卡配置' }).click();
      if (saves !== 0) throw new Error('invalid endpoint saved');
      await page.getByRole('button', { name: '恢复默认地址' }).click();
      if (await input.inputValue() !== '') throw new Error('reset failed');
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1);
      if (overflow) throw new Error(`horizontal overflow at ${width}`);
      await page.screenshot({ path: path.join(output, `${width}.png`), fullPage: true });
    }
    const input = page.getByLabel('音卡 API 地址');
    const custom = 'https://custom.example:442/music_card/card?key=a%2Bb';
    await input.fill(custom); await page.getByRole('button', { name: '保存音卡配置' }).click();
    await page.getByText('音卡配置已保存并应用，重启后会自动恢复。', { exact: true }).waitFor();
    await page.reload(); await page.getByRole('button', { name: '音乐卡片', exact: true }).click(); await input.waitFor();
    if (await input.inputValue() !== custom || saves !== 1) throw new Error('saved endpoint not restored');
    await page.getByRole('button', { name: '恢复默认地址' }).click(); await page.getByRole('button', { name: '保存音卡配置' }).click();
    await page.getByText('音卡配置已保存并应用，重启后会自动恢复。', { exact: true }).waitFor();
    if (saved.musicSignUrl !== '' || saves !== 2) throw new Error('default endpoint not saved');
    if (errors.length) throw new Error(errors.join('\n'));
    console.log('Music settings passed: native validation, save/reload/reset, 1440/390/320px, no page errors.');
  } finally { await browser?.close(); child.kill(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
