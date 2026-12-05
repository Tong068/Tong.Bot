// Local visual QA only. Serves the real production bundle with disposable mock APIs.
// No credentials, persistence, QQ traffic or production services are used.
import http from 'node:http';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const root = path.resolve(fileURLToPath(new URL('../dist/', import.meta.url)));
const port = Number(process.env.TONG_PREVIEW_PORT ?? 18742);
const names = ['开发助手', '社群通知', '消息归档', '测试账号', '运维机器人', '日程提醒', '文档助手', '备用账号', '活动通知', '集成验证'];
const instances = names.map((displayName, index) => ({
  id: `preview-${index + 1}`, displayName, profile: 'linux-x64-3.2.35-54395',
  device: { name: `Tong-Linux-${index + 1}`, model: 'Preview', guidHex: 'preview-device', androidId: '', qimei: '', signDeviceId: '', bound: index < 7 },
  uin: 10001000 + index, nickname: displayName, state: index < 7 ? 'online' : 'stopped', connected: index < 7, online: index < 7,
  tokenReady: index < 7, signHealthy: true, error: null, hasTickets: index < 7,
}));
let connections = Array.from({ length: 10 }, (_, index) => {
  const kind = ['http_api', 'forward_ws', 'reverse_ws', 'http_post'][index % 4];
  const enabled = index < 8;
  return { id: `node-${index + 1}`, name: ['本机 API', '消息订阅', '应用回连', '事件推送'][index % 4] + ` ${index + 1}`, instanceId: instances[index].id, kind, enabled,
    host: '127.0.0.1', port: 3001 + index, url: kind === 'reverse_ws' ? 'ws://127.0.0.1:6700/onebot' : 'http://127.0.0.1:6700/events',
    heartbeatSeconds: 15, reconnectSeconds: 3, requestTimeoutSeconds: 15, reportSelfMessage: true, hasAccessToken: true, hasHttpSecret: kind === 'http_post', revision: 1,
    status: { id: `node-${index + 1}`, transport: kind, instanceId: instances[index].id, state: !enabled ? 'disabled' : index === 6 ? 'error' : index % 4 < 2 ? 'listening' : 'connected', error: index === 6 ? 'connection_failed' : null, sent: 1240 + index * 17, failures: index === 6 ? 2 : 0, lost: 0 },
  };
});
const logs = Array.from({ length: 180 }, (_, index) => ({
  time: new Date(Date.now() - (180 - index) * 11000).toISOString(), instanceId: instances[index % 7].id, account: instances[index % 7].uin,
  direction: index % 4 === 0 ? 'out' : 'in', kind: 'message', chatType: 'group', chatId: 20001, chatName: '开发讨论群', senderId: 10002000, senderName: '测试成员',
  summary: ['今日任务已更新，请查看项目进度。', '收到状态查询请求，准备返回账号信息。', '文档索引更新完成，共处理 12 项变更。', '这是一条用于界面验收的模拟消息。'][index % 4],
}));
const catalog = [
  { action: 'get_status', description: '获取运行状态', parameters: {}, example: { action: 'get_status', params: {} }, returns: { online: 'boolean', good: 'boolean' } },
  { action: 'get_login_info', description: '获取登录账号信息', parameters: {}, example: { action: 'get_login_info', params: {} }, returns: { user_id: 'int64', nickname: 'string' } },
  { action: 'send_private_msg', description: '发送私聊消息', parameters: { user_id: '目标 QQ 号', message: '消息段数组' }, example: { action: 'send_private_msg', params: { user_id: '10001', message: '界面验收消息' } }, returns: { message_id: 'int32' } },
];
let authenticated = true;
let scenario = 'normal';
const json = (response, value, status = 200) => { response.writeHead(status, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }); response.end(JSON.stringify(value)); };
const server = http.createServer(async (request, response) => {
  try {
    const url = new URL(request.url, `http://127.0.0.1:${port}`);
    if (url.pathname === '/__fixtures/scenario') { scenario = url.searchParams.get('value') ?? 'normal'; return json(response, { scenario }); }
    if (url.pathname === '/api' || url.pathname.startsWith('/api/')) { response.writeHead(404); response.end(); return; }
    if (url.pathname.startsWith('/admin/api/')) {
      const route = url.pathname.slice('/admin/api'.length);
      if (route === '/session') return json(response, { authenticated, initialized: true, username: '界面验收 · 模拟数据', csrf: 'preview-only' });
      if (route === '/auth/logout') { authenticated = false; return json(response, {}); }
      if (route === '/auth/login') { authenticated = true; return json(response, { username: '界面验收 · 模拟数据', csrf: 'preview-only' }); }
      if (route === '/instances' && request.method === 'GET') return scenario === 'account-error' ? json(response, { error: '预览账号读取失败' }, 503) : json(response, scenario === 'empty' ? [] : instances);
      if (route === '/sign/status') return json(response, { configured: true, healthy: true, error: null, hostOs: 'Linux', hostArch: 'x64', profiles: [{ profile: 'linux-x64-3.2.35-54395', available: true }] });
      if (route === '/logs') return json(response, scenario === 'empty' ? [] : logs);
      if (route === '/catalog') return json(response, catalog);
      if (route === '/events') {
        response.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-store', Connection: 'keep-alive' });
        response.write(': connected\n\n');
        const timer = setInterval(() => response.write(': heartbeat\n\n'), 5000);
        request.on('close', () => clearInterval(timer)); return;
      }
      if (route === '/onebot/connections' && request.method === 'GET') return scenario === 'error' ? json(response, { error: '预览读取失败' }, 503) : json(response, scenario === 'empty' ? [] : connections);
      let text = ''; for await (const chunk of request) { text += chunk; if (text.length > 1024 * 1024) return json(response, { error: 'too_large' }, 413); }
      const body = text ? JSON.parse(text) : {};
      if (route === '/debug/call') return json(response, { status: 'ok', retcode: 0, data: { online: true, good: true, preview: true } });
      if (route.startsWith('/onebot/connections')) {
        const id = route.split('/')[3]; const old = connections.find(c => c.id === id);
        if (id && !old) return json(response, { error: 'not_found' }, 404);
        if (old && old.revision !== body.revision) return json(response, { error: 'ONEBOT_REVISION_CONFLICT' }, 409);
        if (request.method === 'DELETE') { connections = connections.filter(c => c.id !== id); response.writeHead(204); response.end(); return; }
        const { accessToken, httpSecret, ...fields } = body;
        const saved = { ...old, ...fields, id: id ?? `node-${Date.now()}`, revision: (old?.revision ?? 0) + 1, hasAccessToken: accessToken === undefined ? old?.hasAccessToken ?? false : !!accessToken, hasHttpSecret: httpSecret === undefined ? old?.hasHttpSecret ?? false : !!httpSecret };
        saved.status = { id: saved.id, instanceId: saved.instanceId, transport: saved.kind, state: !saved.enabled ? 'disabled' : ['http_api', 'forward_ws'].includes(saved.kind) ? 'listening' : 'connected', sent: 0, failures: 0, lost: 0 };
        connections = [...connections.filter(c => c.id !== id), saved]; return json(response, saved);
      }
      return json(response, { error: 'preview_operation_unavailable' }, 400);
    }
    const relative = url.pathname.startsWith('/admin/') ? url.pathname.slice(7) : 'index.html';
    const file = path.resolve(root, relative || 'index.html');
    if (!file.startsWith(root + path.sep)) { response.writeHead(403); response.end(); return; }
    const data = await readFile(file);
    response.writeHead(200, { 'Content-Type': ({ '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.css': 'text/css' })[path.extname(file)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' });
    response.end(data);
  } catch { response.writeHead(404); response.end('Not found'); }
});
server.listen(port, '127.0.0.1', () => console.log(`Fixture preview (no QQ traffic): http://127.0.0.1:${port}/admin/`));
