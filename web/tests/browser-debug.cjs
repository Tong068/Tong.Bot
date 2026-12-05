// Isolated UI acceptance of the imported SnowLuma workbench. No QQ traffic.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { spawn } = require('node:child_process');
const { mkdirSync, readFileSync, writeFileSync } = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const output = path.join(root, 'artifacts/debug-workbench');
const account = { id: 'one', displayName: '测试账号', uin: 123456, online: true, connected: true, state: 'online', device: { name: 'Linux', bound: true }, nickname: '测试昵称' };
const catalog = JSON.parse(readFileSync(path.join(root, 'docs/onebot-actions.json'), 'utf8'));
const extensions = JSON.parse(readFileSync(path.join(root, 'docs/onebot-local-extensions.json'), 'utf8'));
for (const doc of catalog) {
  const extension = extensions[doc.name]; if (!extension) continue;
  if (extension.params) {
    if (extension.replaceParameters) doc.params = extension.params;
    else for (const param of extension.params) {
      const index = doc.params.findIndex(old => old.name === param.name);
      if (index < 0) doc.params.push(param); else doc.params[index] = param;
    }
  }
  for (const key of ['summary', 'returns', 'returnsSchema', 'examples']) if (extension[key]) doc[key] = extension[key];
}
async function run() {
  mkdirSync(output, { recursive: true });
  const server = http.createServer(); await new Promise(r => server.listen(0, '127.0.0.1', r)); const port = server.address().port; await new Promise(r => server.close(r));
  const base = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { if ((await fetch(base + '/admin/')).ok) break; } catch {} await new Promise(r => setTimeout(r, 100)); }
    browser = await chromium.launch({ headless: true, channel: 'msedge' });
    const page = await browser.newPage({ viewport: { width: 1440, height: 1000 }, reducedMotion: 'reduce' });
    const errors = []; const calls = []; page.on('pageerror', e => errors.push(e.message));
    await page.addInitScript(() => {
      window.fixtureSources = [];
      window.EventSource = class {
        static OPEN = 1; static CLOSED = 2; readyState = 1; onopen; onerror; onmessage;
        constructor(url) { this.url = url; window.fixtureSources.push(this); setTimeout(() => this.onopen?.({}), 10); }
        addEventListener() {}
        removeEventListener() {}
        close() { this.readyState = 2; }
        emit(data) { if (this.readyState === 1) this.onmessage?.({ data: JSON.stringify(data) }); }
      };
    });
    await page.route('https://**', route => route.fulfill({ status: 404, body: '' }));
    await page.route('**/admin/api/**', async route => {
      const p = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (p === '/debug/call' || p === '/debug/call-stream') {
        const input = route.request().postDataJSON(); calls.push(input);
        if (p.endsWith('-stream')) return route.fulfill({ contentType: 'application/x-ndjson', body: '{"status":"ok","data":{"type":"stream","progress":50}}\n{"status":"ok","data":{"type":"response"}}\n' });
        const data = input.action === 'get_group_list' ? [{ group_id: '987654', group_name: '测试群' }]
          : input.action === 'get_friend_list' ? [{ user_id: '654321', nickname: '测试好友' }]
          : input.action === 'get_group_member_list' ? [{ user_id: '654321', card: '群成员' }]
          : input.action === 'fetch_sys_faces' ? { packs: [{ pack_name: '系统表情', emojis: [{ q_sid: '14', q_des: '/微笑' }] }] }
          : input.action === 'upload_file_stream' ? { file_path: 'upload://fixture', type: input.params.is_complete ? 'response' : 'stream' }
          : { message_id: '9007199254740993', user_id: 123456, nickname: '测试昵称' };
        return route.fulfill({ json: { status: 'ok', retcode: 0, data } });
      }
      const json = p === '/session' ? { authenticated: true, initialized: true, username: 'operator', csrf: 'fixture' }
        : p === '/catalog' ? catalog : p === '/instances' ? [account]
        : p === '/sign/status' ? { configured: true, healthy: true, state: 'healthy', profiles: [] }
        : p === '/settings/sign' ? { url: 'http://localhost:8081', configured: true, hasToken: true, revision: 1 } : [];
      return route.fulfill({ json });
    });
    const fit = async label => {
      const overflow = await page.evaluate(() => ({ width: innerWidth, actual: document.documentElement.scrollWidth, offenders: [...document.querySelectorAll('.tong-debug *')].filter(e => e.getBoundingClientRect().right > innerWidth + 1 && e.getBoundingClientRect().width > 0).slice(0, 6).map(e => ({ class: e.className, tag: e.tagName, width: e.getBoundingClientRect().width })) }));
      if (overflow.actual > overflow.width + 1) throw new Error(`${label}: overflow ${JSON.stringify(overflow)}`);
    };
    const shot = async name => { await fit(name); await page.screenshot({ path: path.join(output, `${name}.png`), fullPage: true }); };
    await page.goto(base + '/admin/#debug'); await page.getByRole('heading', { name: '开发者工具' }).waitFor().catch(async error => { console.error(errors, await page.locator('body').innerText()); throw error; });
    await page.getByRole('button', { name: '选择 action', exact: true }).click();
    await page.getByPlaceholder('搜索名称 / 号码…').fill('send_private_msg');
    await page.getByRole('option').filter({ hasText: 'send_private_msg' }).first().click();
    await page.getByText('有副作用', { exact: true }).waitFor();
    await shot('1440-tester');
    await page.getByRole('button', { name: '填入示例', exact: true }).click();
    await page.getByRole('textbox', { name: '参数 JSON' }).fill('{"user_id":"654321","message":"测试消息"}');
    if (calls.some(c => c.action.startsWith('send_'))) throw new Error('Editing triggered send');
    await page.getByRole('button', { name: '执行', exact: true }).click();
    await page.getByText('9007199254740993', { exact: false }).first().waitFor();
    if (calls.filter(c => c.action === 'send_private_msg').length !== 1) throw new Error('Invocation repeated');
    await page.getByRole('tab', { name: /API 浏览器/ }).click();
    await page.getByPlaceholder('搜索 action 名 / 摘要 / 别名…').fill('send_private_msg');
    await page.getByRole('button', { name: /^send_private_msg/ }).click();
    await page.getByRole('columnheader', { name: '说明', exact: true }).waitFor();
    await shot('1440-docs');
    await page.getByRole('button', { name: '试一下' }).click();
    await page.getByRole('tab', { name: '消息构建', exact: true }).click();
    await page.getByRole('button', { name: '选择群', exact: true }).click(); await page.getByRole('option').filter({ hasText: '测试群' }).click();
    await page.getByRole('button', { name: '添加段' }).click(); await page.getByRole('button', { name: '文本', exact: true }).click();
    await page.getByPlaceholder('文本内容').fill('你好，来自 Tong.Bot 的消息构建器');
    await page.getByRole('button', { name: '添加段' }).click(); await page.getByRole('button', { name: '图片', exact: true }).click();
    await page.getByPlaceholder('https://…').fill('https://example.invalid/fixture.png');
    await page.getByRole('button', { name: '添加段' }).click(); await page.getByText('进阶段', { exact: true }).click();
    await shot('1440-segments');
    await page.getByRole('button', { name: '添加段' }).click();
    await page.getByRole('tab', { name: '实时活动', exact: true }).click();
    await page.evaluate(() => {
      const source = window.fixtureSources.filter(s => s.url.endsWith('/debug/activity') && s.readyState === 1).at(-1);
      source.emit({ kind: 'event', uin: '123456', event: { post_type: 'message', message_type: 'group', group_id: '987654', message: [{ type: 'text', data: { text: '收到测试群消息' } }] } });
      source.emit({ kind: 'action', uin: '123456', action: 'send_private_msg', params: { user_id: '654321' }, response: { status: 'ok', data: { message_id: '9007199254740993' } }, ms: 21 });
    });
    await page.getByRole('button', { name: /message.group/ }).click(); await shot('1440-activity');
    const tree = await page.getByRole('button', { name: '{', exact: true }).first().evaluate(el => ({ justify: getComputedStyle(el).justifyContent }));
    if (tree.justify === 'center') throw new Error('Legacy button styles centered JSON nodes');
    await page.getByRole('button', { name: '暂停', exact: true }).click();
    if (await page.evaluate(() => window.fixtureSources.some(s => s.url.endsWith('/debug/activity') && s.readyState === 1))) throw new Error('Pause did not close activity stream');
    await page.getByRole('button', { name: '继续', exact: true }).click();
    for (const width of [768, 390, 320]) {
      await page.setViewportSize({ width, height: 844 });
      for (const [tab, name] of [['测试台', 'tester'], ['消息构建', 'segments'], ['实时活动', 'activity'], ['API 浏览器', 'docs']]) {
        await page.getByRole('tab', { name: new RegExp(tab) }).click();
        if (name === 'docs') { await page.getByPlaceholder('搜索 action 名 / 摘要 / 别名…').fill('send_private_msg'); await page.getByRole('button', { name: /^send_private_msg/ }).click(); }
        await shot(`${width}-${name}`);
      }
    }
    await page.setViewportSize({ width: 1440, height: 1000 }); await page.evaluate(() => { document.documentElement.dataset.theme = 'dark'; document.documentElement.classList.add('dark'); });
    await page.getByRole('tab', { name: '测试台', exact: true }).click(); await shot('1440-dark');
    await page.getByRole('tab', { name: '测试台', exact: true }).focus(); await page.keyboard.press('End');
    if (await page.getByRole('tab', { name: /API 浏览器/ }).getAttribute('aria-selected') !== 'true') throw new Error('End key did not select last tab');
    await page.keyboard.press('Home');
    if (await page.getByRole('tab', { name: '测试台', exact: true }).getAttribute('aria-selected') !== 'true') throw new Error('Home key did not select first tab');
    await page.getByRole('button', { name: '选择 action', exact: true }).click();
    await page.getByPlaceholder('搜索名称 / 号码…').waitFor({ timeout: 3000 }).catch(async error => { await page.screenshot({ path: path.join(output, 'picker-failure.png'), fullPage: true }); console.error(await page.getByRole('button', { name: '选择 action', exact: true }).evaluate(el => el.outerHTML)); throw error; });
    await page.getByPlaceholder('搜索名称 / 号码…').fill('delete_msg'); await page.getByRole('option').filter({ hasText: 'delete_msg' }).first().click();
    await page.getByRole('radio', { name: 'JSON', exact: true }).click(); await page.getByLabel('参数 JSON').fill('{"message_id":"9007199254740993"}');
    const trigger = page.getByRole('button', { name: '执行', exact: true });
    for (const [width, height] of [[1440, 1000], [320, 400]]) {
      await page.setViewportSize({ width, height }); await trigger.click(); const modal = page.getByRole('dialog');
      await modal.waitFor(); const box = await modal.boundingBox();
      if (Math.abs(box.x + box.width / 2 - width / 2) > 2 || Math.abs(box.y + box.height / 2 - height / 2) > 2 || box.y < 0 || box.height > height) throw new Error('Debug confirmation outside viewport');
      await page.keyboard.press('Tab'); if (!await modal.evaluate(el => el.contains(document.activeElement))) throw new Error('Focus escaped modal');
      await shot(`${width}-confirm`); await page.keyboard.press('Escape'); await modal.waitFor({ state: 'hidden' });
      if (!await trigger.evaluate(el => document.activeElement === el)) throw new Error('Modal focus was not restored');
    }
    if (calls.some(c => c.action === 'delete_msg')) throw new Error('Canceled confirmation invoked a mutation');
    if (errors.length) throw new Error(errors.join('\n'));
    writeFileSync(path.join(output, 'result.json'), JSON.stringify({ passed: true, viewports: [1440, 768, 390, 320], actions: catalog.length, errors, checks: ['form + JSON', 'explicit invocation', 'API descriptions', 'message segments', 'activity events and calls', 'pause and resume', 'responsive tabs', 'dark mode', 'keyboard tabs', 'confirmation centering and focus at desktop and short mobile', 'cancel never invokes'] }, null, 2));
    console.log(JSON.stringify({ passed: true, screenshots: output }));
  } finally { if (browser) await browser.close(); child.kill(); }
}
run().catch(error => { console.error(error.stack); process.exitCode = 1; });
