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
  const outDir = process.env.LOGIN_UI_DIR ? path.resolve(process.env.LOGIN_UI_DIR) : 'dist';
  const child = spawn(process.execPath, [path.join(root, 'web/node_modules/vite/bin/vite.js'), 'preview', '--outDir', outDir, '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(root, 'web'), windowsHide: true, stdio: 'ignore' });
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
    let challenge = null;
    const answers = [];
    let captchaLoads = 0;
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    // The SDK embeds another document. It needs its own origin even though
    // the SDK wrapper itself must never be able to read the admin page.
    await page.route('https://captcha.gtimg.com/test-widget', route => route.fulfill({
      contentType: 'text/html', body: '<script>parent.postMessage("widget-ready", "*")</script>',
    }));
    await page.route('https://captcha.gtimg.com/TCaptcha.js', route => {
      captchaLoads++;
      return route.fulfill({ contentType: 'application/javascript', body: `
        window.TencentCaptcha = class {
          constructor(container, appId, callback, options) {
            this.show = () => {
              if (appId !== '1234' || options.sid !== 'sample+sid' || options.uin !== '12345678'
                  || options.type !== 'embed' || options.login_appid !== '5678') throw Error('config');
              const inner = document.createElement('iframe');
              inner.src = 'https://captcha.gtimg.com/test-widget';
              window.addEventListener('message', event => {
                if (event.source !== inner.contentWindow || event.data !== 'widget-ready') return;
                if (event.origin !== 'https://captcha.gtimg.com') throw Error('widget lost its origin');
                if (${captchaLoads} === 2) {
                  callback({ ret: 0, errorCode: 1007, errorMessage: 'private-error', ticket: 'terror_test' });
                  callback({ ret: 0, ticket: 'late', randstr: 'late' });
                  return;
                }
                inner.remove();
                const button = document.createElement('button');
                button.textContent = '完成测试验证';
                button.onclick = () => {
                  callback({ret: 0, ticket: 'test-ticket', randStr: 'test-rand'});
                  callback({ret: 0, ticket: 'duplicate', randstr: 'duplicate'});
                };
                container.appendChild(button);
                options.ready();
              });
              container.appendChild(inner);
            };
          }
        };
      ` });
    });
    await page.route('**/admin/api/**', async route => {
      const p = new URL(route.request().url()).pathname.slice('/admin/api'.length);
      if (p === '/events') return route.fulfill({ contentType: 'text/event-stream', body: ': connected\n\n' });
      if (p === '/instances/fixture/password-login') {
        assert.equal(route.request().headers()['x-csrf-token'], 'fixture');
        assert.deepEqual(route.request().postDataJSON(), { uin: '12345678', password: 'test-only' });
        account = { ...account, state: 'waiting-for-captcha', connected: true };
        challenge = { id: 'captcha-1', kind: 'captcha', uin: 12345678, expiresAt: Date.now() + 180000,
          url: 'https://t.captcha.qq.com/example?sid=sample%2Bsid&aid=1234&login_appid=5678' };
        return route.fulfill({ json: { ok: true } });
      }
      if (p === '/instances/fixture/verification') {
        if (route.request().method() === 'GET') return route.fulfill({ json: { challenge } });
        const payload = route.request().postDataJSON();
        assert.equal(payload.id, challenge.id);
        answers.push(payload.answer);
        if (payload.answer.kind === 'check_uplink') {
          if (challenge.retryAt === 0) {
            challenge = { ...challenge, id: 'uplink-retry', retryAt: Date.now() + 2000 };
          } else {
            assert.ok(Date.now() >= challenge.retryAt);
            account.state = 'authenticating';
            challenge = null;
          }
        } else if (payload.answer.kind === 'phone') {
          account.state = 'waiting-for-phone';
          challenge = { id: 'phone-1', kind: 'phone', device: true, expiresAt: Date.now() + 180000,
            url: `https://accounts.qq.com/safe/verify?uin-token=test&sig=${'sample-qr-'.repeat(23)}` };
        } else if (payload.answer.kind === 'continue') {
          account.state = 'authenticating';
          challenge = null;
        } else if (payload.answer.kind === 'device') {
          account.state = 'waiting-for-device';
          challenge = { id: 'device-1', kind: 'device', expiresAt: Date.now() + 180000,
            url: `https://accounts.qq.com/verify?str_url=one%2Ftwo%2Bthree${'sample-qr-'.repeat(23)}%3D%3D&from=qq` };
        } else if (answers.length === 1) {
          account.state = 'waiting-for-sms-request';
          challenge = { id: 'sms-1', kind: 'sms_request', receive: true, uplink: false, phoneNum: '138****5678', expiresAt: Date.now() + 180000 };
        } else if (answers.length === 2) {
          account.state = 'waiting-for-sms';
          challenge = { id: 'sms-2', kind: 'sms', invalid: false, resendAt: Date.now() + 60000, expiresAt: Date.now() + 180000 };
        } else if (answers.length === 3) {
          challenge = { ...challenge, id: 'sms-3', invalid: true };
        } else {
          account = { ...account, state: 'online-verified', online: true, uin: 12345678 };
          challenge = null;
        }
        return route.fulfill({ json: { ok: true } });
      }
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
    account = { ...account, state: 'stopped', connected: false, online: false, hasTickets: false };
    await page.evaluate(() => window.accountChanged());
    await page.getByRole('button', { name: '密码登录' }).click();
    await dialog.getByLabel('QQ 号').fill('12345678');
    await dialog.getByLabel('QQ 密码', { exact: true }).fill('test-only');
    await dialog.getByRole('button', { name: '登录 QQ' }).click();
    const wrapper = page.frameLocator('iframe[title="腾讯人机验证码"]');
    const captcha = wrapper.getByRole('button', { name: '完成测试验证' });
    await wrapper.locator('#widget').waitFor({state:'attached', timeout:5000});
    assert.deepEqual(await wrapper.locator('body').evaluate(() => {
      let parentReadable = false;
      try { parentReadable = !!parent.document; } catch {}
      return { origin: window.origin, parentReadable };
    }), { origin: 'null', parentReadable: false });
    await captcha.waitFor({ timeout: 5000 });
    assert.equal(await dialog.locator('input[name="password"]').count(), 0);
    assert.equal(await page.evaluate(() => typeof window.TencentCaptcha), 'undefined');
    await page.evaluate(() => window.postMessage({ type: 'tong-captcha-result', ticket: 'wrong', randstr: 'wrong' }, '*'));
    await page.evaluate(() => window.accountChanged());
    await page.waitForTimeout(1100);
    assert.equal(captchaLoads, 1);
    assert.equal(answers.length, 0);
    await Promise.all([
      page.waitForResponse('https://captcha.gtimg.com/TCaptcha.js', { timeout: 5000 }),
      dialog.getByRole('button', { name: '刷新验证码' }).click(),
    ]);
    await wrapper.getByText(/加载超时.*1007/).waitFor({timeout: 5000});
    assert.equal(await wrapper.getByText(/private-error|terror_test/).count(), 0);
    assert.equal(answers.length, 0);
    await dialog.getByRole('button', { name: '刷新验证码' }).click();
    await captcha.waitFor({ timeout: 5000 });
    await page.setViewportSize({ width: 375, height: 720 });
    assert.equal(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth), true);
    await captcha.click();
    await dialog.getByRole('button', { name: '获取短信验证码' }).waitFor();
    assert.equal(captchaLoads, 3);
    assert.deepEqual(answers, [{ kind: 'captcha', ticket: 'test-ticket', randstr: 'test-rand' }]);
    await dialog.getByRole('button', { name: '关闭', exact: true }).click();
    await page.getByRole('button', { name: '继续验证' }).click();
    await dialog.getByRole('button', { name: '获取短信验证码' }).click();
    await dialog.getByLabel('短信验证码').fill('012345');
    assert.equal(await dialog.getByRole('button', { name: /秒后重发/ }).isDisabled(), true);
    await dialog.getByRole('button', { name: '验证并继续登录' }).click();
    await dialog.getByText('验证码不正确，请核对后重新输入。').waitFor();
    await dialog.getByLabel('短信验证码').fill('654321');
    await dialog.getByRole('button', { name: '验证并继续登录' }).click();
    await dialog.getByRole('heading', { name: 'QQ 已登录' }).waitFor();
    assert.deepEqual(answers.slice(1), [{ kind: 'send_sms' }, { kind: 'sms', code: '012345' }, { kind: 'sms', code: '654321' }]);
    await dialog.getByRole('button', { name: '完成', exact: true }).click();
    account = { ...account, state: 'waiting-for-device-choice', connected: true, online: false };
    challenge = { id: 'device-choice', kind: 'device_choice', expiresAt: Date.now() + 180000 };
    await page.evaluate(() => window.accountChanged());
    await page.getByRole('button', { name: '继续验证' }).click();
    assert.equal(await dialog.getByRole('button', { name: '获取短信验证码' }).count(), 0);
    await dialog.getByRole('button', { name: /短信等其他验证方式/ }).click();
    const phoneQr = dialog.getByRole('img', { name: '手机 QQ 安全验证二维码' });
    await phoneQr.waitFor();
    await dialog.getByText('主动发送短信').waitFor();
    await dialog.getByText('接收验证码').waitFor();
    assert.equal(await dialog.getByRole('link').count(), 0);
    assert.equal(await dialog.getByRole('textbox').count(), 0);
    await dialog.getByRole('button', { name: '关闭', exact: true }).click();
    await page.getByRole('button', { name: '继续验证' }).click();
    await phoneQr.waitFor();
    assert.deepEqual(answers.slice(4), [{ kind: 'phone' }]);
    async function checkQrSize(qr) {
      for (const width of [375, 320, 1280]) {
        await page.setViewportSize({ width, height: 720 });
        assert.equal(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth), true);
        const bounds = await qr.boundingBox();
        assert.ok(bounds.width >= 200 && Math.abs(bounds.width - bounds.height) < 1);
        const modules = await qr.evaluate(element => element.viewBox.baseVal.width);
        assert.equal(bounds.width % modules, 0);
      }
    }
    await checkQrSize(phoneQr);
    await dialog.getByRole('button', { name: '已完成验证，继续登录' }).click();
    await dialog.getByText('登录认证中，请稍候…').waitFor();
    assert.equal(await phoneQr.count(), 0);
    assert.deepEqual(answers.slice(4), [{ kind: 'phone' }, { kind: 'continue' }]);
    account.state = 'waiting-for-device-choice';
    challenge = { id: 'device-choice-2', kind: 'device_choice', expiresAt: Date.now() + 180000 };
    await page.evaluate(() => window.accountChanged());
    await dialog.getByRole('button', { name: /手机 QQ 扫码确认/ }).click();
    const deviceQr = dialog.getByRole('img', { name: '手机 QQ 新设备验证二维码' });
    await deviceQr.waitFor();
    assert.deepEqual(answers.slice(6), [{ kind: 'device' }]);
    assert.equal(await dialog.getByRole('link').count(), 0);
    await checkQrSize(deviceQr);
    account.state = 'waiting-for-uplink-sms';
    challenge = { id: 'uplink-1', kind: 'uplink_sms', expiresAt: Date.now() + 180000,
      phoneNum: '138****5678', sendTo: '001234567890123', sms: '0012 A+B', retryAt: 0 };
    await page.evaluate(() => window.accountChanged());
    await dialog.getByText('0012 A+B').waitFor();
    assert.equal(await dialog.getByRole('img', { name: /二维码/ }).count(), 0);
    assert.equal(await dialog.locator('.qr-frame').count(), 0);
    assert.equal(await dialog.getByRole('link').getAttribute('href'), 'sms:001234567890123?body=0012%20A%2BB');
    for (const width of [1280, 375, 320]) {
      await page.setViewportSize({ width, height: 720 });
      assert.equal(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth), true);
      assert.equal(await dialog.getByText(challenge.sendTo).evaluate(element =>
        element.clientHeight <= Math.ceil(parseFloat(getComputedStyle(element).lineHeight))), true);
      if (process.env.LOGIN_SCREENSHOTS) await page.screenshot({ path: path.join(process.env.LOGIN_SCREENSHOTS, `login-uplink-${width}.png`) });
    }
    assert.equal(answers.length, 7);
    await dialog.getByRole('button', { name: '已发送短信，点击验证' }).click();
    await dialog.getByText(/QQ 暂未确认收到短信/).waitFor();
    assert.equal(await dialog.getByRole('button', { name: /秒后再次检查/ }).isDisabled(), true);
    await dialog.getByRole('button', { name: '再次检查', exact: true }).click();
    await dialog.getByText('登录认证中，请稍候…').waitFor();
    assert.deepEqual(answers.slice(7), [{ kind: 'check_uplink' }, { kind: 'check_uplink' }]);
    account.state = 'waiting-for-sms-action';
    challenge = { id: 'sms-break', kind: 'sms_issue', stage: 'get_security_sms', method: 'receive', remoteCode: 4,
      message: '请在手机 QQ 查看安全提示。', expiresAt: Date.now() + 60000 };
    await page.evaluate(() => window.accountChanged());
    await dialog.getByText('QQ 已中断本次短信验证。').waitFor();
    await dialog.getByText(challenge.message).waitFor();
    assert.equal(answers.length, 9);
    assert.equal(await dialog.getByRole('img', { name: /二维码/ }).count(), 0);
    assert.equal(await dialog.locator('.qr-frame').count(), 0);
    assert.equal(await dialog.getByRole('link').count(), 0);
    assert.equal(await dialog.getByRole('button', { name: /重试|获取|已完成/ }).count(), 0);
    assert.equal(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth), true);
    if (process.env.LOGIN_SCREENSHOTS) await page.screenshot({ path: path.join(process.env.LOGIN_SCREENSHOTS, 'login-sms-break-320.png') });
    await dialog.getByRole('button', { name: '改用手机 QQ 验证' }).click();
    await phoneQr.waitFor();
    assert.deepEqual(answers.slice(9), [{ kind: 'phone' }]);
    await page.setViewportSize({ width: 1280, height: 720 });
    account = { ...account, state: 'online-verified', online: true };
    challenge = null;
    await page.evaluate(() => window.accountChanged());
    await dialog.getByRole('heading', { name: 'QQ 已登录' }).waitFor();
    assert.equal(await deviceQr.count(), 0);
    await dialog.getByRole('button', { name: '完成', exact: true }).click();
    await page.setViewportSize({ width: 1280, height: 720 });
    assert.equal(await page.getByRole('button', { name: '退出 QQ', exact: true }).count(), 0);
    await page.getByRole('button', { name: '删除', exact: true }).click();
    assert.equal(await dialog.getByRole('button', { name: '取消' }).evaluate(button => button === document.activeElement), true,
      JSON.stringify(await dialog.evaluate(element => ({ active: document.activeElement?.outerHTML, autofocus: element.querySelector('[autofocus]')?.outerHTML }))));
    await dialog.getByRole('button', { name: '取消' }).click(); assert.equal(deletes, 0);
    await page.getByRole('button', { name: '删除', exact: true }).click();
    await dialog.getByRole('button', { name: '确认删除' }).click();
    await page.getByRole('heading', { name: '创建你的第一个实例' }).waitFor();
    assert.equal(deletes, 1); assert.deepEqual(errors, []);
    console.log(JSON.stringify({ passed: true, checks: ['pending QR', 'QR_READY event to PNG', 'online event without manual refresh', 'password', 'isolated manual captcha', 'mobile layout', 'SMS retry', 'uplink details and manual retry', 'interrupted SMS and explicit switch to phone', 'phone verification QR and explicit continue', 'device QR and confirmation', 'delete confirmation and cancel', 'DELETE and list refresh'], qrReadyMs, onlineMs, qrReads, starts, deletes }));
  } finally {
    if (browser) await browser.close();
    child.kill();
  }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
