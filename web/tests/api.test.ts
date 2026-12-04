import { afterEach, describe, expect, it, vi } from 'vitest';
import { api, request, setCsrf } from '../src/api';

afterEach(() => { setCsrf(); });
function fakeResponse(value: unknown, status = 200) { return new Response(JSON.stringify(value), { status, headers: { 'Content-Type': 'application/json' } }); }
describe('admin requests', () => {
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
  it('preserves multipart boundaries, applies CSRF to upload and preview, and never retries mutations', async () => {
    const fetcher = vi.fn().mockImplementation(() => Promise.resolve(fakeResponse({}))); vi.stubGlobal('fetch', fetcher); setCsrf('csrf');
    const image = new File(['png'], 'image.png', { type: 'image/png' });
    await api.upload(image); await api.preview(new File(['encrypted'], 'state.tongstate'), 'long-password');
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
    const result = await api.export('one', 'long-password', true);
    expect(result.size).toBe(3); expect(result.type).toBe('application/octet-stream');
  });
});
