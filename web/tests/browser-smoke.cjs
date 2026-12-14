// Isolated browser check: never opens or logs in to a real QQ account.
// PLAYWRIGHT_MODULE may point to an existing Playwright installation.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdtempSync, mkdirSync, copyFileSync, writeFileSync, readFileSync, readdirSync } = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const http = require('node:http');
const { randomBytes } = require('node:crypto');
const root = path.resolve(__dirname, '../..');
const skipSigning = process.env.TONG_TEST_SKIP_SIGN === '1';
const output = path.join(root, 'artifacts/webui', skipSigning ? 'skip-sign' : '');
mkdirSync(output, { recursive: true });
const temp = mkdtempSync(path.join(os.tmpdir(), 'tong-webui-'));
const password = randomBytes(24).toString('hex');
const signToken = randomBytes(24).toString('hex');
const profile = 'linux-x64-3.2.35-54395';
const fixture = http.createServer((req, res) => {
  res.setHeader('content-type', 'application/json');
  if (req.headers.authorization !== `Bearer ${signToken}`) { res.writeHead(401); return res.end('{}'); }
  if (req.method === 'GET' && req.url === '/api/tong/v1/account/quota') {
    return res.end(JSON.stringify({ code: 0, value: { kind: 'personal', quota: 3, used: 1, remaining: 2, any_account: false } }));
  }
  if (req.method !== 'GET' || req.url !== '/api/tong/v1/capabilities') { res.writeHead(404); return res.end('{}'); }
  res.end(JSON.stringify({ code: 0, value: { profiles: [{ profile, cold_signing: true, full_lifecycle: true, transport: '/api/tong/v1/contexts' }] } }));
});
async function unusedPort() {
  const server = http.createServer(); await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port; await new Promise(resolve => server.close(resolve)); return port;
}
(async () => {
  await new Promise(resolve => fixture.listen(0, '127.0.0.1', resolve));
  const signUrl = `http://127.0.0.1:${fixture.address().port}`;
  const port = await unusedPort(); const base = `http://127.0.0.1:${port}`;
  const binary = path.join(temp, process.platform === 'win32' ? 'tong-server.exe' : 'tong-server');
  copyFileSync(process.env.TONG_TEST_BINARY || path.join(root, 'target/debug', path.basename(binary)), binary);
  const env = { ...process.env }; for (const key of Object.keys(env)) if (key.startsWith('TONG_BOT_')) delete env[key];
  const child = spawn(binary, ['--port', String(port), '--data-dir', temp, '--ui-dir', path.join(root, 'web/dist')], { cwd: root, env, windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) {
      if (child.exitCode !== null) throw new Error(`Backend exited ${child.exitCode}`);
      try { if ((await fetch(`${base}/healthz`)).ok) break; } catch {}
      await new Promise(resolve => setTimeout(resolve, 250));
    }
    // Verify the real HTTP server negotiates precompressed build output and does
    // not apply immutable caching to HTML, APIs or missing chunks.
    const asset = readdirSync(path.join(root, 'web/dist/assets')).find(name => /^index-.*\.js$/.test(name));
    const original = readFileSync(path.join(root, 'web/dist/assets', asset));
    for (const encoding of ['br', 'gzip', 'identity']) {
      const response = await fetch(`${base}/admin/assets/${asset}`, { headers: { 'accept-encoding': encoding } });
      if (!response.ok || response.headers.get('content-encoding') !== (encoding === 'identity' ? null : encoding)) throw new Error(`Static encoding failed: ${encoding}`);
      if (response.headers.get('cache-control') !== 'public, max-age=31536000, immutable' || response.headers.get('vary') !== 'Accept-Encoding') throw new Error('Static cache headers missing');
      if (!Buffer.from(await response.arrayBuffer()).equals(original)) throw new Error('Compressed file differs from original');
    }
    const assetResponse = await fetch(`${base}/admin/assets/${asset}`, { headers: { 'accept-encoding': 'identity' } });
    await assetResponse.arrayBuffer();
    const conditional = await fetch(`${base}/admin/assets/${asset}`, { headers: { 'if-modified-since': assetResponse.headers.get('last-modified'), 'accept-encoding': 'identity' } });
    if (conditional.status !== 304 || !conditional.headers.get('cache-control')?.includes('immutable')) throw new Error('Static revalidation failed');
    for (const uri of ['/admin/', '/admin/route']) {
      const response = await fetch(base + uri);
      if (!response.ok || response.headers.get('cache-control') !== 'no-cache') throw new Error('HTML must revalidate');
      await response.arrayBuffer();
    }
    const missing = await fetch(`${base}/admin/assets/missing-AbCd1234.js`);
    if (missing.status !== 404 || missing.headers.get('cache-control')?.includes('immutable')) throw new Error('Missing chunk returned or cached SPA HTML');
    const session = await fetch(base + '/admin/api/session');
    if (session.headers.get('cache-control') !== 'no-store') throw new Error('API cache policy changed');
    await session.arrayBuffer();
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'msedge' });
    const page = await browser.newPage({ viewport: { width: 1440, height: 1000 }, reducedMotion: 'reduce' });
    const errors = []; page.on('pageerror', e => errors.push(e.message));
    const shot = name => page.screenshot({ path: path.join(output, `${name}.png`), fullPage: true });
    const assertFit = async () => { if (await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1)) throw new Error('Horizontal overflow'); };
    await page.goto(`${base}/admin/`);
    await page.getByRole('heading', { name: '初始化控制台' }).waitFor(); await shot('setup-desktop'); await assertFit();
    await page.setViewportSize({ width: 390, height: 844 }); await shot('setup-mobile'); await assertFit();
    await page.setViewportSize({ width: 1440, height: 1000 });
    await page.getByLabel('管理员账号', { exact: true }).fill('operator'); await page.getByLabel('密码', { exact: true }).fill(password);
    if (skipSigning) await page.getByLabel('稍后配置签名').check();
    else {
      await page.getByLabel('签名 API 地址', { exact: true }).fill(signUrl);
      await page.getByLabel('签名 API 密钥', { exact: true }).fill(signToken);
    }
    const requests = []; page.on('request', request => { if (request.url().includes('/admin/api/')) requests.push(new URL(request.url()).pathname); });
    const setupStarted = performance.now();
    await page.getByRole('button', { name: '完成设置并进入控制台', exact: true }).click();
    await page.getByRole('heading', { name: '运行概览' }).waitFor();
    const setupMs = Math.round(performance.now() - setupStarted);
    if (requests.includes('/admin/api/auth/login')) throw new Error('First-run setup performed a second password login');
    if (requests.filter(p => p === '/admin/api/setup').length !== 1) throw new Error('Repeated setup request');
    if (skipSigning) {
      if (requests.includes('/admin/api/settings/sign')) throw new Error('Skipping signing read or saved configuration');
      await page.getByText('尚未配置签名服务。', { exact: false }).waitFor();
      await page.reload(); await page.getByRole('heading', { name: '运行概览', exact: true }).waitFor();
      await page.getByRole('button', { name: '退出管理登录' }).click();
      await page.getByRole('dialog').getByRole('button', { name: '退出登录', exact: true }).click();
      await page.getByLabel('管理员账号', { exact: true }).fill('operator'); await page.getByLabel('密码', { exact: true }).fill(password);
      await page.getByRole('button', { name: '登录', exact: true }).click();
      await page.getByRole('heading', { name: '运行概览', exact: true }).waitFor();
      await page.getByRole('link', { name: '前往系统设置', exact: true }).click();
      await page.getByLabel('签名 API 地址', { exact: true }).fill(signUrl); await page.getByLabel('签名 API 密钥', { exact: true }).fill(signToken);
      await page.getByRole('button', { name: '保存签名配置', exact: true }).click();
      await page.getByText('签名配置已保存并应用，重启后会自动恢复。').waitFor();
      await page.getByRole('link', { name: '运行概览', exact: true }).click();
    }
    await page.getByRole('heading', { name: '运行概览' }).waitFor(); await page.getByText('服务健康', { exact: true }).waitFor();
    const quotaSummary = '个人 Key：已用 1 / 总额度 3，剩余 2';
    await page.getByText(quotaSummary).waitFor();
    await shot('overview-desktop'); await assertFit();
    await page.getByRole('link', { name: '账号与实例', exact: true }).click();
    await page.getByRole('button', { name: '创建实例', exact: true }).click();
    const dialog = page.getByRole('dialog');
    const rect = await dialog.boundingBox();
    if (Math.abs(rect.x + rect.width / 2 - 720) > 2 || Math.abs(rect.y + rect.height / 2 - 500) > 2) throw new Error('Create dialog is not centered');
    await shot('create-centered');
    await page.getByLabel('实例名称', { exact: true }).fill('浏览器验证账号');
    await page.getByRole('dialog').getByRole('button', { name: '创建实例', exact: true }).click();
    await page.getByRole('dialog').waitFor({ state: 'hidden' });
    await page.getByText('浏览器验证账号', { exact: true }).waitFor(); await shot('accounts-desktop');
    for (const [name, heading] of [['OneBot 连接','OneBot 连接'],['QQ 日志','QQ 日志'],['调试工作台','开发者工具'],['系统设置','系统设置']]) {
      await page.getByRole('link', { name, exact: true }).click(); await page.getByRole('heading', { name: heading, exact: true }).waitFor(); await assertFit();
    }
    await page.getByLabel('签名 API 地址', { exact: true }).waitFor();
    if (await page.getByLabel('签名 API 密钥', { exact: true }).inputValue()) throw new Error('Stored secret reflected');
    await page.getByRole('button', { name: '测试连接', exact: true }).click();
    await page.getByText('连接测试通过，当前签名服务可用。').waitFor();
    await page.getByText(quotaSummary).waitFor();
    if (requests.filter(path => path === '/admin/api/settings/sign/quota').length !== 1) throw new Error('Quota request was not shared');
    await shot('settings-desktop');
    await page.getByRole('button', { name: '深色', exact: true }).click(); await shot('settings-dark');
    await page.reload(); await page.getByLabel('签名 API 地址', { exact: true }).waitFor();
    if (await page.getByLabel('签名 API 地址', { exact: true }).inputValue() !== signUrl) throw new Error('Saved URL lost');
    await page.setViewportSize({ width: 390, height: 844 }); await assertFit(); await shot('settings-mobile');
    await page.getByRole('button', { name: '打开导航菜单' }).click(); await page.getByRole('dialog').waitFor(); await shot('navigation-mobile');
    await page.getByRole('dialog').getByRole('link', { name: '运行概览', exact: true }).click(); await assertFit(); await shot('overview-mobile');
    await page.getByRole('button', { name: '退出管理登录' }).click(); await page.getByRole('dialog').getByRole('button', { name: '退出登录', exact: true }).click();
    await page.getByRole('heading', { name: '登录管理控制台' }).waitFor(); await assertFit();
    await page.getByLabel('管理员账号', { exact: true }).fill('operator'); await page.getByLabel('密码', { exact: true }).fill(password);
    await page.getByRole('button', { name: '登录', exact: true }).click();
    await page.getByRole('heading', { name: '运行概览', exact: true }).waitFor();
    if (errors.length) throw new Error(errors.join('\n'));
    writeFileSync(path.join(output, 'result.json'), JSON.stringify({ passed: true, skipSigning, checks: ['first-run setup without login', ...(skipSigning ? ['skip signing, reload and re-login without wizard'] : []), 'login', 'sign test and save', 'create offline account', 'all routes', 'secret redaction', 'reload persistence', 'desktop/mobile layout', 'theme', 'mobile navigation', 'logout'], pageErrors: errors, setupMs }, null, 2));
    console.log(JSON.stringify({ passed: true, skipSigning, setupMs, screenshots: output }));
  } finally { if (browser) await browser.close(); child.kill(); fixture.close(); }
})().catch(error => { console.error(error.message); process.exitCode = 1; fixture.close(); });
