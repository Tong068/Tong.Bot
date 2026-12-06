"""Exercise the native Rust Tong.Bot admin API on two isolated deployments.
Uses only a separate synthetic API fixture; no QQ connection or production account.
"""
import http.cookiejar
import json
import os
import sys
import time
import urllib.error
import urllib.request


class Client:
    def __init__(self, base):
        self.base = base.rstrip('/')
        self.csrf = ''
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))

    def request(self, path, body=None, method=None, csrf=True, origin=None):
        data = json.dumps(body).encode() if isinstance(body, (dict, list)) else body
        headers = {'Origin': origin or self.base, 'X-Tong-Admin': '1'}
        if csrf:
            headers['X-CSRF-Token'] = self.csrf
        if data is not None:
            headers['Content-Type'] = 'application/json'
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            payload = response.read()
            parsed = json.loads(payload) if payload and 'application/json' in response.headers.get('Content-Type', '') else payload
            return response.status, parsed

    def login(self):
        status, data = self.request('/admin/api/auth/login', {
            'username': os.environ['TONG_TEST_USERNAME'],
            'password': os.environ['TONG_TEST_PASSWORD'],
        }, csrf=False)
        assert status == 200, ('login', status, data)
        self.csrf = data['csrf']


def main():
    source = Client(os.environ.get('TONG_TEST_SOURCE', 'http://127.0.0.1:18081'))
    destination = Client(os.environ.get('TONG_TEST_DESTINATION', 'http://127.0.0.1:18082'))
    assert source.base != destination.base
    assert source.request('/admin/api/instances')[0] == 401
    source.login()
    destination.login()
    assert source.request('/admin/api/session')[1]['authenticated'] is True
    for client in (source, destination):
        deadline = time.monotonic() + 12
        while True:
            status, signing = client.request('/admin/api/sign/status')
            if status != 200 or signing.get('state') != 'checking':
                break
            assert time.monotonic() < deadline, ('signing health check timed out', signing)
            time.sleep(0.1)
        assert status == 200 and signing['configured'] and signing['healthy'], ('external signing API fixture', signing)
    assert source.request('/readyz')[0] == 200
    create = {'displayName': 'HTTP isolated test', 'profile': 'linux-x64-3.2.35-54395'}
    assert source.request('/admin/api/instances', create, csrf=False)[0] == 403
    assert source.request('/admin/api/instances', create, origin='https://foreign.example')[0] == 403
    status, original = source.request('/admin/api/instances', create)
    assert status == 200, (status, original)
    instance_id = original['id']
    assert original['profile'] == create['profile']
    assert original['transferSuspended'] is False
    status, renamed = source.request('/admin/api/instances/' + instance_id, {
        'displayName': 'HTTP renamed test', 'deviceName': 'Tong_test-1'}, 'PATCH')
    assert status == 200, renamed
    assert renamed['device']['name'] == 'Tong_test-1'
    assert renamed['device']['signDeviceId'] == original['device']['signDeviceId']
    status, response = source.request('/admin/api/debug/call', {
        'instanceId': instance_id, 'action': 'get_version_info', 'params': {},
        'echo': {'test': [1, False]},
    })
    assert status == 200 and response['retcode'] == 0 and response['echo'] == {'test': [1, False]}, response
    print('PASS instance CRUD and shared OneBot dispatcher')
    status, catalog = source.request('/admin/api/catalog')
    assert status == 200 and any(action['name'] == 'send_private_msg' for action in catalog), status
    status, _ = source.request('/admin/api/instances', {
        'displayName': 'Unsupported profile', 'profile': 'macos-arm64-7.0.3-54395'})
    assert status == 422
    for path in ('/api', '/api/', '/api/accounts', '/api/admin/session', '/v1/contexts', '/v1/contexts/id/sign', '/v1/contexts/id/security', '/api/sign/sec-sign', '/api/sign/request'):
        for method in ('GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS'):
            assert source.request(path, method=method)[0] == 404, (method, path)
    assert source.request('/admin/api/auth/logout', {}, 'POST')[0] == 200
    assert source.request('/admin/api/instances')[0] == 401
    print('PASS Rust API auth, external signing API health, Origin/CSRF, catalog, profile rejection, removed signing and legacy API methods, logout')
    print('NOT TESTED: QQ network/login, exported migration using real QQ session tickets, live OneBot delivery')


if __name__ == '__main__':
    main()
