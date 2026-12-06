// Isolated acceptance of the imported sidebar and appearance logic; no QQ traffic.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync, writeFileSync } = require('node:fs');
const path = require('node:path'); const http = require('node:http');
const root = path.resolve(__dirname, '../..'); const output = path.join(root, 'artifacts/sidebar-theme');
async function run() {
  mkdirSync(output, { recursive: true });
  const listener = http.createServer(); await new Promise(r => listener.listen(0, '127.0.0.1', r)); const port = listener.address().port; await new Promise(r => listener.close(r));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(r => setTimeout(r, 100)); }
    browser = await chromium.launch({ channel: 'msedge', headless: true });
    const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, reducedMotion: 'reduce', colorScheme: 'light' });
    const errors = []; const pages = [];
    const watch = page => { pages.push(page); page.on('pageerror', e => errors.push(e.message)); };
    await context.route('**/admin/api/**', route => {
      const p = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (p === '/events' || p === '/debug/activity') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      const json = p === '/session' ? { authenticated: true, initialized: true, username: 'operator', csrf: 'fixture' }
        : p === '/sign/status' ? { configured: true, healthy: true, state: 'healthy', profiles: [] }
        : p === '/settings/sign' ? { url: 'http://localhost:8081', configured: true, hasToken: true, revision: 1 } : [];
      return route.fulfill({ json });
    });
    const page = await context.newPage(); watch(page);
    const fit = async (p = page) => {
      const value = await p.evaluate(() => ({ width: innerWidth, actual: document.documentElement.scrollWidth }));
      if (value.actual > value.width + 1) throw new Error(`Page overflow: ${JSON.stringify(value)}`);
    };
    const shot = async (name, p = page) => { await fit(p); await p.screenshot({ path: path.join(output, `${name}.png`) }); };
    const scheme = async (p, wanted) => {
      await p.waitForFunction(wanted => document.documentElement.dataset.resolvedTheme === wanted, wanted);
      const native = await p.evaluate(() => getComputedStyle(document.documentElement).colorScheme);
      if (!native.includes(wanted)) throw new Error(`Native controls did not follow ${wanted}: ${native}`);
    };
    await page.goto(base + '/admin/'); await page.getByRole('heading', { name: '运行概览', exact: true }).waitFor();
    await page.getByRole('link', { name: '系统设置', exact: true }).focus();
    await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: '系统设置', exact: true }).waitFor();
    await page.waitForFunction(() => document.getElementById('page-title') === document.activeElement, null, { timeout: 3000 });
    await page.getByRole('link', { name: '运行概览', exact: true }).click();
    const sidebar = page.locator('.tong-desktop-sidebar'); const canvas = page.locator('.tong-canvas');
    await page.mouse.move(800, 400); await page.waitForFunction(() => Math.abs(document.querySelector('.tong-desktop-sidebar').getBoundingClientRect().width - 64) < 1);
    await shot('1440-light-rail'); const before = await canvas.boundingBox();
    await sidebar.hover(); await page.waitForFunction(() => Math.abs(document.querySelector('.tong-desktop-sidebar').getBoundingClientRect().width - 248) < 1);
    if ((await canvas.boundingBox()).x !== before.x) throw new Error('Hover pushed page content');
    await shot('1440-light-expanded');
    await page.getByRole('button', { name: '钉住侧栏', exact: true }).click(); await page.mouse.move(800, 400);
    if ((await canvas.boundingBox()).x !== 248) throw new Error('Pinned sidebar did not reserve space');
    await page.reload(); await page.getByRole('heading', { name: '运行概览', exact: true }).waitFor();
    if ((await canvas.boundingBox()).x !== 248) throw new Error('Pin preference lost after reload');
    await page.getByRole('button', { name: '取消钉住侧栏', exact: true }).click(); await page.mouse.move(800, 400);
    await page.keyboard.press('Tab');
    for (let index = 0; index < 20 && !await page.getByRole('link', { name: '系统设置', exact: true }).evaluate(el => el === document.activeElement); index++) await page.keyboard.press('Tab');
    await page.waitForFunction(() => Math.abs(document.querySelector('.tong-desktop-sidebar').getBoundingClientRect().width - 248) < 1);
    await page.keyboard.press('Enter'); await page.getByRole('heading', { name: '系统设置', exact: true }).waitFor();
    await page.getByRole('button', { name: '界面外观' }).click();
    await page.getByRole('button', { name: '编辑导航', exact: true }).click();
    await page.getByRole('button', { name: '隐藏 QQ 日志', exact: true }).click();
    const reorder = page.getByRole('button', { name: '拖动排序 调试工作台', exact: true }); await reorder.focus(); await page.keyboard.press('ArrowUp');
    const editOrder = () => sidebar.getByRole('button', { name: /^拖动排序 / }).evaluateAll(buttons => buttons.map(button => button.getAttribute('aria-label').replace('拖动排序 ', '')));
    const expectedEditOrder = ['运行概览', '账号与实例', 'OneBot 连接', '调试工作台', 'QQ 日志', '系统设置'];
    if (JSON.stringify(await editOrder()) !== JSON.stringify(expectedEditOrder)) throw new Error('Keyboard reorder did not move navigation');
    await page.getByRole('button', { name: '完成', exact: true }).click();
    if (await page.getByRole('link', { name: 'QQ 日志', exact: true }).count()) throw new Error('Hidden navigation remained visible');
    const expectedOrder = ['运行概览', '账号与实例', 'OneBot 连接', '调试工作台', '系统设置'];
    const navigationOrder = () => sidebar.getByRole('link').evaluateAll(links => links.map(link => link.getAttribute('aria-label')));
    if (JSON.stringify(await navigationOrder()) !== JSON.stringify(expectedOrder)) throw new Error('Keyboard reorder did not move navigation');
    await page.reload(); await page.getByRole('heading', { name: '系统设置', exact: true }).waitFor();
    if (await page.getByRole('link', { name: 'QQ 日志', exact: true }).count()) throw new Error('Navigation visibility was not restored');
    if (JSON.stringify(await navigationOrder()) !== JSON.stringify(expectedOrder)) throw new Error('Navigation order was not restored');
    await page.getByRole('button', { name: '界面外观' }).click(); await page.getByRole('button', { name: '编辑导航', exact: true }).click();
    if (JSON.stringify(await editOrder()) !== JSON.stringify(expectedEditOrder)) throw new Error('Full navigation order was not restored');
    await page.getByRole('button', { name: '完成', exact: true }).click(); await page.getByRole('button', { name: '恢复默认导航' }).click();
    await page.getByRole('link', { name: 'QQ 日志', exact: true }).waitFor();
    const top = page.locator('.tong-topbar');
    await top.getByRole('button', { name: '深色', exact: true }).click(); await scheme(page, 'dark');
    await page.emulateMedia({ colorScheme: 'dark' }); await page.emulateMedia({ colorScheme: 'light' }); await scheme(page, 'dark');
    await shot('1440-dark');
    const peer = await context.newPage(); watch(peer); await peer.goto(base + '/admin/'); await peer.getByRole('heading', { name: '运行概览', exact: true }).waitFor(); await scheme(peer, 'dark');
    await top.getByRole('button', { name: '浅色', exact: true }).click(); await scheme(peer, 'light');
    await top.getByRole('button', { name: '跟随系统', exact: true }).click();
    if (await page.evaluate(() => localStorage.getItem('tong.theme')) !== null) throw new Error('System mode retained explicit override');
    await page.emulateMedia({ colorScheme: 'dark' }); await scheme(page, 'dark');
    await page.emulateMedia({ colorScheme: 'light' }); await scheme(page, 'light');
    // Bootstrap executes while the application module is blocked.
    await top.getByRole('button', { name: '深色', exact: true }).click();
    const cold = await context.newPage(); watch(cold); await cold.route('**/assets/*.js', route => route.abort());
    await cold.goto(base + '/admin/'); await scheme(cold, 'dark');
    if (await cold.locator('#root').innerHTML()) throw new Error('Bootstrap check unexpectedly mounted the app');
    await cold.close();
    for (const [width, height] of [[768, 900], [390, 844], [320, 568], [390, 400]]) {
      await page.setViewportSize({ width, height }); await shot(`${width}-${height}-page`);
      if (width >= 768) continue;
      const trigger = page.getByRole('button', { name: '打开导航菜单' }); await trigger.click();
      const drawer = page.getByRole('dialog', { name: '导航菜单' }); await drawer.waitFor(); const rect = await drawer.boundingBox();
      if (rect.x !== 0 || rect.y !== 0 || rect.width > width * .8 + 1 || rect.height > height + 1) throw new Error(`Drawer bounds ${JSON.stringify(rect)}`);
      if (!await drawer.evaluate(el => el.contains(document.activeElement))) throw new Error('Drawer did not take focus');
      await shot(`${width}-${height}-drawer`); await page.keyboard.press('Escape'); await drawer.waitFor({ state: 'hidden' });
      if (!await trigger.evaluate(el => el === document.activeElement)) throw new Error('Drawer focus not restored');
      await trigger.click(); await drawer.getByRole('link', { name: '运行概览', exact: true }).click(); await drawer.waitFor({ state: 'hidden' });
    }
    // A wide touchscreen uses the same drawer instead of an unusable hover rail.
    const touchContext = await browser.newContext({ viewport: { width: 1024, height: 768 }, hasTouch: true, reducedMotion: 'reduce' });
    await touchContext.route('**/admin/api/**', async route => {
      const p = new URL(route.request().url()).pathname;
      if (p.endsWith('/events')) return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      return route.fulfill({ json: p.endsWith('/session') ? { authenticated: true, initialized: true, username: 'operator', csrf: 'fixture' } : p.endsWith('/sign/status') ? { configured: true, healthy: true, state: 'healthy', profiles: [] } : [] });
    });
    const touch = await touchContext.newPage(); watch(touch);
    await touch.goto(base + '/admin/'); await touch.getByRole('button', { name: '打开导航菜单' }).waitFor();
    await touch.getByRole('button', { name: '打开导航菜单' }).click(); await shot('1024-touch-drawer', touch);
    await touch.mouse.click(900, 300); await touch.getByRole('dialog').waitFor({ state: 'hidden' });
    // Exercise the real View Transition path, then keyboard instant switching.
    await page.setViewportSize({ width: 1440, height: 1000 }); await page.emulateMedia({ reducedMotion: 'no-preference', colorScheme: 'light' });
    await page.evaluate(() => { window.themeTransitions = 0; const original = document.startViewTransition?.bind(document); if (original) document.startViewTransition = callback => { window.themeTransitions++; return original(callback); }; });
    await top.getByRole('button', { name: '浅色', exact: true }).click(); await scheme(page, 'light');
    await top.getByRole('button', { name: '深色', exact: true }).click(); await scheme(page, 'dark');
    const transitions = await page.evaluate(() => window.themeTransitions);
    if (!transitions) throw new Error('Supported circular theme transition was not used');
    await top.getByRole('button', { name: '浅色', exact: true }).focus(); await page.keyboard.press('Enter'); await scheme(page, 'light');
    if (await page.evaluate(() => window.themeTransitions) !== transitions) throw new Error('Keyboard theme change animated');
    // Keyboard drawer actions must stay immediate even when motion is enabled.
    await page.setViewportSize({ width: 390, height: 844 });
    const menu = page.getByRole('button', { name: '打开导航菜单' });
    const keyboardDrawer = page.getByRole('dialog', { name: '导航菜单' });
    await menu.focus(); await page.keyboard.press('Enter'); await keyboardDrawer.waitFor();
    if (await keyboardDrawer.evaluate(el => el.getAnimations().some(animation => animation.playState === 'running' || animation.pending))) throw new Error('Keyboard drawer opening animated');
    await page.keyboard.press('Escape');
    if (await keyboardDrawer.count()) throw new Error('Escape waited for drawer animation');
    if (!await menu.evaluate(el => el === document.activeElement)) throw new Error('Keyboard drawer focus not restored');
    await page.keyboard.press('Enter'); await keyboardDrawer.waitFor();
    await keyboardDrawer.getByRole('button', { name: '关闭导航菜单' }).focus(); await page.keyboard.press('Enter');
    if (await keyboardDrawer.count()) throw new Error('Keyboard close button waited for drawer animation');
    await page.keyboard.press('Enter'); await keyboardDrawer.waitFor();
    await keyboardDrawer.getByRole('link', { name: '系统设置', exact: true }).focus(); await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: '系统设置', exact: true }).waitFor();
    if (await keyboardDrawer.count()) throw new Error('Keyboard navigation left drawer open');
    if (!await page.locator('#page-title').evaluate(el => el === document.activeElement)) throw new Error('Keyboard navigation did not focus the destination');
    if (errors.length) throw new Error(errors.join('\n'));
    writeFileSync(path.join(output, 'result.json'), JSON.stringify({ passed: true, errors, checks: ['64/248 sidebar', 'hover overlay', 'pin persistence', 'keyboard navigation', 'reorder/hide/reset persistence', 'light/dark/system', 'OS updates', 'cross-tab sync', 'pre-mount bootstrap', 'mobile drawer/focus/backdrop', 'wide touchscreen', 'circular transition and keyboard fallback', 'instant keyboard drawer and destination focus'] }, null, 2));
    console.log(JSON.stringify({ passed: true, screenshots: output }));
  } finally { if (browser) await browser.close(); child.kill(); }
}
run().catch(error => { console.error(error.stack); process.exitCode = 1; });
