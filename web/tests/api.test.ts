import { afterEach, describe, expect, it, vi } from 'vitest';
import { api, ApiError, errorText, request, setCsrf } from '../src/api';

afterEach(() => { setCsrf(); });
function fakeResponse(value: unknown, status = 200) { return new Response(JSON.stringify(value), { status, headers: { 'Content-Type': 'application/json' } }); }
describe('admin requests', () => {
  it("distinguishes online QQ conflicts from concurrent login without rejecting offline history", () => {
    expect(errorText(new ApiError(409, "ACCOUNT_ALREADY_ONLINE", "ACCOUNT_ALREADY_ONLINE"))).toContain("已在其他实例在线");
    expect(errorText(new ApiError(409, "ACCOUNT_LOGIN_IN_PROGRESS", "ACCOUNT_LOGIN_IN_PROGRESS"))).toContain("正在另一实例登录");
  });
  it('updates packet debug only for its account with an authenticated PATCH', async () => {
    const fetcher = vi.fn().mockResolvedValue(fakeResponse({ packetDebug: true }));
    vi.stubGlobal('fetch', fetcher); setCsrf('csrf');
    await api.update('debug/account', { packetDebug: true });
    expect(fetcher).toHaveBeenCalledOnce();
    const [path, options] = fetcher.mock.calls[0];
    expect(path).toBe('/admin/api/instances/debug%2Faccount');
    expect(options.method).toBe('PATCH'); expect(JSON.parse(options.body)).toEqual({ packetDebug: true });
    expect(options.credentials).toBe('same-origin'); expect(options.headers.get('X-CSRF-Token')).toBe('csrf');
  });
  it('keeps the deadline when callers supply their own cancellation signal', async () => {
    const timeout = new AbortController(); const caller = new AbortController();
    vi.spyOn(AbortSignal, 'timeout').mockReturnValue(timeout.signal);
    const fetcher = vi.fn((_url, init) => new Promise((_resolve, reject) => {
      init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true });
    })); vi.stubGlobal('fetch', fetcher);
    const pending = request('/instances', { signal: caller.signal });
    const failed = expect(pending).rejects.toMatchObject({ name: 'TimeoutError' });
    timeout.abort(new DOMException('deadline', 'TimeoutError')); await failed;
    expect(caller.signal.aborted).toBe(false); expect(fetcher).toHaveBeenCalledOnce();
    expect(errorText(new DOMException('deadline', 'TimeoutError'))).toContain('超时');
    expect(errorText(new TypeError('Failed to fetch'))).toContain('网络连接失败');
    expect(errorText(new ApiError(401, 'ADMIN_SESSION_REQUIRED', 'ADMIN_SESSION_REQUIRED'))).toContain('重新登录');
    expect(errorText(new ApiError(403, 'ADMIN_CSRF_REJECTED', 'ADMIN_CSRF_REJECTED'))).toContain('刷新');
  });
  it('retains nested Rust error codes for actionable settings errors', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(fakeResponse({ error: { code: 'SIGN_REVISION_CONFLICT', message: 'Settings have changed' } }, 409)));
    await expect(api.saveSignSettings({ url: 'http://127.0.0.1:9000', revision: 0 })).rejects.toMatchObject({ code: 'SIGN_REVISION_CONFLICT' });
  });
  it('translates the global reverse WS restriction and scope-scoped name conflicts', () => {
    expect(errorText(new ApiError(400, 'ONEBOT_GLOBAL_REVERSE_WS_ONLY', 'ONEBOT_GLOBAL_REVERSE_WS_ONLY'))).toContain('只有反向 WS');
    expect(errorText(new ApiError(409, 'ONEBOT_NAME_CONFLICT', 'ONEBOT_NAME_CONFLICT'))).toContain('同一配置范围内');
  });
  it('treats pending and completed QR login as no image and validates ready images', async () => {
    const fetcher = vi.fn().mockResolvedValueOnce(fakeResponse({ code: 'QR_NOT_READY' }, 202))
      .mockResolvedValueOnce(new Response(null, { status: 204 }))
      .mockResolvedValueOnce(new Response(new Uint8Array([137, 80, 78, 71]), { headers: { 'Content-Type': 'image/png' } }))
      .mockResolvedValueOnce(new Response('<html>proxy page</html>', { headers: { 'Content-Type': 'text/html' } }));
    vi.stubGlobal('fetch', fetcher);
    expect(await api.qr('one')).toBeNull(); expect(await api.qr('one')).toBeNull();
    expect((await api.qr('one'))?.type).toBe('image/png');
    await expect(api.qr('one')).rejects.toMatchObject({ code: 'QR_RESPONSE_INVALID' });
  });
  it('deletes instances with the authenticated DELETE contract', async () => {
    const fetcher = vi.fn().mockResolvedValue(fakeResponse({ ok: true })); vi.stubGlobal('fetch', fetcher); setCsrf('csrf');
    await api.deleteInstance('id/a');
    expect(fetcher.mock.calls[0][0]).toBe('/admin/api/instances/id%2Fa');
    expect(fetcher.mock.calls[0][1].method).toBe('DELETE');
    expect(fetcher.mock.calls[0][1].headers.get('X-CSRF-Token')).toBe('csrf');
  });
  it('renews QR login with the authenticated POST contract and no destructive logout', async () => {
    const fetcher = vi.fn().mockResolvedValue(fakeResponse({ state: 'fetching-qr' })); vi.stubGlobal('fetch', fetcher); setCsrf('csrf');
    await api.command('id/a', 'renew-qr');
    expect(fetcher).toHaveBeenCalledOnce();
    const [path, options] = fetcher.mock.calls[0];
    expect(path).toBe('/admin/api/instances/id%2Fa/renew-qr');
    expect(options.method).toBe('POST'); expect(options.body).toBeUndefined();
    expect(options.headers.get('X-CSRF-Token')).toBe('csrf'); expect(options.headers.get('X-Tong-Admin')).toBe('1');
    expect(options.credentials).toBe('same-origin');
  });
  it('uses the admin path and same-origin cookie, and adds mutation headers only when needed', async () => {
    const fetcher = vi.fn().mockResolvedValue(fakeResponse({ csrf: 'session-token', username: 'admin' })); vi.stubGlobal('fetch', fetcher);
    await api.login('admin', 'test-password');
    const login = fetcher.mock.calls[0];
    expect(login[0]).toBe('/admin/api/auth/login'); expect(login[1].credentials).toBe('same-origin');
    expect(login[1].headers.get('X-Tong-Admin')).toBe('1'); expect(login[1].headers.has('X-CSRF-Token')).toBe(false);
    setCsrf('in-memory-csrf'); fetcher.mockResolvedValue(fakeResponse({}));
    await api.command('id/a', 'start');
    expect(fetcher.mock.calls[1][0]).toBe('/admin/api/instances/id%2Fa/start');
    expect(fetcher.mock.calls[1][1].headers.get('X-CSRF-Token')).toBe('in-memory-csrf');
    fetcher.mockResolvedValue(fakeResponse([])); await api.instances();
    expect(fetcher.mock.calls[2][1].headers.has('X-Tong-Admin')).toBe(false);
  });
  it('maps the Rust catalog contract and exposes coverage, limits, aliases, and schema fields', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(fakeResponse([{
      name: 'fetch_ptt_text', aliases: ['get_ptt_text', 'get_record_text'],
      summary: '获取语音转文字结果', returns: '{ text }',
      returnsSchema: { type: 'object', properties: { text: { type: 'string' } } },
      params: [{ name: 'message_id', type: 'messageId', required: true, schema: { type: 'integer', minimum: 1 } }],
      examples: [{ summary: '基本调用', params: { message_id: 42 } }],
      coverage: '部分支持', reason: 'PTT_INLINE_OR_SCOPED_CALLBACK_LIVE_UNVERIFIED',
    }])));
    const [action] = await api.catalog();
    expect(action).toMatchObject({
      action: 'fetch_ptt_text', description: '获取语音转文字结果',
      aliases: ['get_ptt_text', 'get_record_text'], coverage: '部分支持',
      reason: 'PTT_INLINE_OR_SCOPED_CALLBACK_LIVE_UNVERIFIED',
      example: { action: 'fetch_ptt_text', params: { message_id: 42 } },
      returns: { type: 'object', properties: { text: { type: 'string' } } },
      returnsDescription: '{ text }',
      parameters: { message_id: { type: 'messageId', required: true, schema: { type: 'integer', minimum: 1 } } },
    });
  });
  it('preserves multipart boundaries, applies CSRF to upload and preview, and never retries mutations', async () => {
    const fetcher = vi.fn().mockImplementation(() => Promise.resolve(fakeResponse({}))); vi.stubGlobal('fetch', fetcher); setCsrf('csrf');
    const image = new File(['png'], 'image.png', { type: 'image/png' });
    await api.upload(image); await api.preview(new File(['encrypted'], 'state.tongaccount'), 'long-password');
    for (const [, options] of fetcher.mock.calls) {
      expect(options.headers.get('X-CSRF-Token')).toBe('csrf'); expect(options.headers.get('X-Tong-Admin')).toBe('1');
      expect(options.headers.has('Content-Type')).toBe(false); expect(options.body).toBeInstanceOf(FormData);
    }
    expect(fetcher.mock.calls[1][1].body.get('password')).toBe('long-password');
    fetcher.mockRejectedValue(new TypeError('network down'));
    await expect(api.call('one', 'send_private_msg', {})).rejects.toThrow('network down'); expect(fetcher).toHaveBeenCalledTimes(3);
  });
  it('invalidates a stale session and surfaces structured error codes', async () => {
    const unauthorized = vi.fn(); window.addEventListener('tong:unauthorized', unauthorized);
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(fakeResponse({ code: 'SESSION_EXPIRED' }, 401)));
    await expect(request('/instances')).rejects.toThrow('SESSION_EXPIRED'); expect(unauthorized).toHaveBeenCalledOnce();
    window.removeEventListener('tong:unauthorized', unauthorized);
  });
  it('downloads the original encrypted bytes instead of parsing JSON', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(new Uint8Array([1, 2, 9]), { headers: { 'Content-Type': 'application/octet-stream' } })));
    const fetcher = vi.fn().mockResolvedValue(new Response(new Uint8Array([1, 2, 9]), { headers: { 'Content-Type': 'application/octet-stream' } })); vi.stubGlobal('fetch', fetcher);
    const result = await api.export('one', 'long-password');
    expect(result.size).toBe(3); expect(result.type).toBe('application/octet-stream');
    expect(JSON.parse(String(fetcher.mock.calls[0][1].body))).toEqual({ password: 'long-password', stopSource: true });
  });
});
