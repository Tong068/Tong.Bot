// Synthetic production-bundle performance regression; no QQ traffic.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const root = path.resolve(__dirname, '../..');
const dist = path.join(root, 'web/dist');
const output = path.join(root, 'artifacts/web-performance');
fs.mkdirSync(output, { recursive: true });
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const accounts = Array.from({ length: 10 }, (_, i) => ({ id: `audit-${i}`, displayName: `测试账号${i}`, uin: 100000 + i, profile: 'linux-x64-3.2.35-54395', online: true, connected: true, state: 'online', nickname: `机器人${i}`, device: { name: 'Audit', bound: true }, tokenReady: true }));
const catalog = JSON.parse(fs.readFileSync(path.join(root, 'docs/onebot-actions.json'), 'utf8'));
let requests = [];
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://localhost');
  const p = url.pathname;
  if (p.startsWith('/admin/api/')) {
    requests.push(p);
    const data = p.endsWith('/session') ? { authenticated: true, initialized: true, username: 'Audit', csrf: 'synthetic' }
      : p.endsWith('/instances') ? accounts
      : p.endsWith('/sign/status') ? { configured: true, healthy: true, state: 'healthy', profiles: [{ profile: 'linux-x64-3.2.35-54395', available: true }] }
      : p.endsWith('/settings/sign') ? { configured: true, hasToken: true, url: 'http://127.0.0.1:1', revision: 1 }
      : p.endsWith('/catalog') ? catalog
      : p.endsWith('/debug/call') ? { status: 'ok', retcode: 0, data: [] } : [];
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }); res.end(JSON.stringify(data)); return;
  }
  const file = path.resolve(dist, p.slice('/admin/'.length) || 'index.html');
  if (!file.startsWith(dist + path.sep)) { res.writeHead(403).end(); return; }
  try {
    const encoding = process.argv.includes('--compressed') ? /br/.test(req.headers['accept-encoding'] || '') ? 'br' : /gzip/.test(req.headers['accept-encoding'] || '') ? 'gzip' : null : null;
    const compressedFile = encoding ? `${file}.${encoding === 'gzip' ? 'gz' : 'br'}` : file;
    const body = fs.readFileSync(compressedFile);
    res.writeHead(200, { 'Content-Type': ({ '.html': 'text/html', '.js': 'application/javascript', '.css': 'text/css' })[path.extname(file)] || 'application/octet-stream', ...(encoding ? { 'Content-Encoding': encoding, Vary: 'Accept-Encoding' } : {}) }); res.end(body);
  }
  catch { res.writeHead(404).end(); }
});
function instrumentation() {
  window.audit = { commits: 0, tasks: [], events: [], sources: [], emitted: 0, seq: 0 };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = { supportsFiber: true, inject: () => 1, onCommitFiberRoot: () => window.audit.commits++, onCommitFiberUnmount() {} };
  new PerformanceObserver(list => window.audit.tasks.push(...list.getEntries().map(e => ({ start: e.startTime, duration: e.duration })))).observe({ type: 'longtask', buffered: true });
  new PerformanceObserver(list => window.audit.events.push(...list.getEntries().filter(e => e.interactionId).map(e => ({ type: e.name, duration: e.duration, inputDelay: e.processingStart - e.startTime, processing: e.processingEnd - e.processingStart })))).observe({ type: 'event', buffered: true, durationThreshold: 16 });
  window.EventSource = class {
    static OPEN = 1; static CLOSED = 2; readyState = 1;
    constructor(url) { this.url = url; window.audit.sources.push(this); setTimeout(() => { this.onopen?.({}); if (url.includes('/events')) this.emit({ kind: 'stream_ready', streamId: 'audit', data: { baseline: 0 } }); }, 10); }
    addEventListener() {} removeEventListener() {} close() { this.readyState = 2; }
    emit(value) { if (this.readyState === 1) this.onmessage?.({ data: JSON.stringify(value) }); }
  };
  window.emitAudit = (diagnostics, debug, n = 1) => {
    for (let i = 0; i < n; i++) {
      const seq = ++window.audit.seq;
      const data = { eventId: String(seq), streamId: 'audit', instanceId: `audit-${seq % 10}`, time: new Date().toISOString(), account: 100000, direction: 'in', kind: 'message', chatType: 'group', chatId: 200000, chatName: '测试群', senderId: 300000, senderName: '测试成员', summary: `测试消息 ${seq}：用于测量浏览器性能，未连接 QQ。` };
      for (const source of window.audit.sources) {
        if (source.readyState !== 1) continue;
        if (diagnostics && source.url.includes('/events')) source.emit({ sequence: seq, streamId: 'audit', time: data.time, kind: 'qq_log', instanceId: data.instanceId, data });
        if (debug && source.url.includes('/debug/activity')) source.emit({ kind: 'event', uin: '100000', event: { post_type: 'message', message_type: 'group', message_id: seq, raw_message: data.summary } });
      }
      window.audit.emitted++;
    }
  };
}
const metricMap = result => Object.fromEntries(result.metrics.map(m => [m.name, m.value]));
async function main() {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}`;
  const browser = await chromium.launch({ channel: 'msedge', headless: true });
  const results = { browser: browser.version(), accountCount: accounts.length, productionBundle: true, syntheticOnly: true, runs: [], loads: [] };
  try {
    const scenarios = process.argv.includes('--compressed') ? [] : [
      { page: 'accounts', mode: 'idle' },
      { page: 'accounts', mode: 'diagnostics' },
      { page: 'settings', mode: 'diagnostics' },
      { page: 'logs', mode: 'diagnostics' },
      { page: 'debug', mode: 'idle' },
      { page: 'debug', mode: 'diagnostics' },
      { page: 'debug', mode: 'activity' },
      { page: 'debug', mode: 'both', visible: true },
    ];
    for (const spec of scenarios) {
      const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, reducedMotion: 'reduce' });
      const page = await context.newPage(); const errors = []; page.on('pageerror', e => errors.push(e.message));
      await page.addInitScript(instrumentation);
      const cdp = await context.newCDPSession(page); await cdp.send('Performance.enable'); await cdp.send('Emulation.setCPUThrottlingRate', { rate: spec.cpu || 4 });
      requests = [];
      await page.goto(`${base}/admin/#${spec.page}`); await page.locator('#page-title').waitFor();
      if (spec.page === 'debug') await page.waitForFunction(() => window.audit.sources.some(s => s.url.includes('/debug/activity')));
      await page.evaluate(() => window.emitAudit(true, true, 2000));
      if (spec.visible) await page.getByRole('tab', { name: '实时活动' }).click();
      await pause(1000);
      const before = metricMap(await cdp.send('Performance.getMetrics'));
      await page.evaluate(spec => { window.audit.commits = 0; window.audit.tasks = []; window.audit.events = []; window.audit.emitted = 0; if (spec.mode !== 'idle') window.audit.timer = setInterval(() => window.emitAudit(['diagnostics', 'both'].includes(spec.mode), ['activity', 'both'].includes(spec.mode)), 10); }, spec);
      await pause(4000);
      await page.evaluate(() => clearInterval(window.audit.timer));
      const after = metricMap(await cdp.send('Performance.getMetrics'));
      const state = await page.evaluate(() => ({ commits: window.audit.commits, longTasks: window.audit.tasks.length, longTaskMs: window.audit.tasks.reduce((s, t) => s + t.duration, 0), maxLongTaskMs: Math.max(0, ...window.audit.tasks.map(t => t.duration)), emitted: window.audit.emitted, nodes: document.querySelectorAll('*').length, activityRows: document.querySelectorAll('[aria-label="实时活动"] button[aria-expanded]').length, activeStreams: window.audit.sources.filter(s => s.readyState === 1).map(s => s.url) }));
      const result = { ...spec, cpuSlowdown: spec.cpu || 4, elapsedMs: +(1000 * (after.Timestamp - before.Timestamp)).toFixed(1), ...state, taskMs: +(1000 * (after.TaskDuration - before.TaskDuration)).toFixed(1), scriptMs: +(1000 * (after.ScriptDuration - before.ScriptDuration)).toFixed(1), layoutMs: +(1000 * (after.LayoutDuration - before.LayoutDuration)).toFixed(1), styleMs: +(1000 * (after.RecalcStyleDuration - before.RecalcStyleDuration)).toFixed(1), errors };
      results.runs.push(result); console.log(JSON.stringify(result));
      if (errors.length) throw new Error(errors.join('\n'));
      if (spec.page === 'debug' && !spec.visible && state.activityRows !== 0) throw new Error('Hidden activity still mounted');
      if (spec.page === 'debug' && !spec.visible && state.commits > 10) throw new Error('Background activity rerenders the workbench');
      if (spec.visible) {
        if (!state.activityRows || state.activityRows > 60) throw new Error('Activity is not windowed');
        const region = page.getByLabel('实时活动列表');
        await page.getByRole('button', { name: '暂停', exact: true }).click();
        await region.locator('button[aria-expanded]').first().click();
        await page.getByRole('tab', { name: '测试台', exact: true }).click();
        await page.getByRole('tab', { name: '实时活动', exact: true }).click();
        await region.locator('button[aria-expanded="true"]').waitFor();
        if (await region.locator('[aria-setsize="300"]').count() === 0) throw new Error('Bounded buffer did not retain 300 records');
        await region.evaluate(el => { el.scrollTop = el.scrollHeight; });
        await region.locator('[aria-posinset="300"]').waitFor();
        await page.getByPlaceholder('搜索类型 / 账号 / 内容…').fill('no-match-audit');
        if (await page.getByRole('tabpanel', { name: '实时活动', exact: true }).getByRole('listitem').count()) throw new Error('Activity filter did not hide nonmatching records');
      }
      await context.close();
    }
    for (let trial = 1; trial <= 3; trial++) {
      const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
      const page = await context.newPage(); await page.addInitScript(instrumentation);
      const cdp = await context.newCDPSession(page); await cdp.send('Network.enable'); await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
      await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 150, downloadThroughput: 200000, uploadThroughput: 100000 });
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
      await page.goto(`${base}/admin/`); await page.locator('.compact-row').first().waitFor();
      const load = await page.evaluate(() => ({ readyMs: performance.now(), paints: performance.getEntriesByType('paint').map(e => ({ name: e.name, time: e.startTime })), assets: performance.getEntriesByType('resource').filter(e => /\.(js|css)$/.test(e.name)).map(e => ({ file: e.name.split('/').pop(), encodedBytes: e.encodedBodySize, transferredBytes: e.transferSize })) }));
      results.loads.push({ trial, cpuSlowdown: 4, latencyMs: 150, bytesPerSecond: 200000, ...load }); console.log(JSON.stringify(results.loads.at(-1))); await context.close();
    }
  } finally { fs.writeFileSync(path.join(output, process.argv.includes('--compressed') ? 'compressed.json' : 'result.json'), JSON.stringify(results, null, 2)); await browser.close(); server.close(); }
}
main().catch(error => { console.error(error); process.exitCode = 1; server.close(); });
