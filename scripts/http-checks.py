"""Run against TWO isolated Tong.Bot deployments with test-only administrator credentials.
No QQ traffic is initiated. Never use production accounts or a real sign endpoint here.
"""
import http.cookiejar
import json
import os
import urllib.error
import urllib.request
import uuid


class Client:
    def __init__(self, base):
        self.base = base.rstrip('/')
        self.csrf = ''
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))

    def request(self, path, body=None, method=None, csrf=True, origin=None, content_type='application/json'):
        data = json.dumps(body).encode() if isinstance(body, (dict, list)) else body
        headers = {'Origin': origin or self.base, 'X-Tong-Admin': '1'}
        if csrf:
            headers['X-CSRF-Token'] = self.csrf
        if data is not None:
            headers['Content-Type'] = content_type
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
        except urllib.error.HTTPError as e:
            response = e
        with response:
            payload = response.read()
            parsed = json.loads(payload) if 'application/json' in response.headers.get('Content-Type', '') else payload
            return response.status, parsed, response.headers

    def login(self):
        status, data, _ = self.request('/admin/api/auth/login', {
            'username': os.environ['TONG_TEST_USERNAME'], 'password': os.environ['TONG_TEST_PASSWORD']})
        assert status == 200, ('login', status, data)
        self.csrf = data['csrf']

    def upload(self, payload, password):
        boundary = 'tong-' + uuid.uuid4().hex
        body = (f'--{boundary}\r\nContent-Disposition: form-data; name="password"\r\n\r\n{password}\r\n'
                f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="state.tongstate"\r\n'
                'Content-Type: application/octet-stream\r\n\r\n').encode() + payload + f'\r\n--{boundary}--\r\n'.encode()
        return self.request('/admin/api/migration/preview', body, content_type='multipart/form-data; boundary=' + boundary)


def main():
    source = Client(os.environ.get('TONG_TEST_SOURCE', 'http://127.0.0.1:18081'))
    destination = Client(os.environ.get('TONG_TEST_DESTINATION', 'http://127.0.0.1:18082'))
    assert source.base != destination.base
    assert source.request('/admin/api/instances')[0] == 401
    source.login()
    destination.login()
    create = {'displayName': 'HTTP isolated test', 'profile': 'linux-x64-3.2.35-54395'}
    assert source.request('/admin/api/instances', create, csrf=False)[0] == 403
    assert source.request('/admin/api/instances', create, origin='https://foreign.example')[0] == 403
    status, original, _ = source.request('/admin/api/instances', create)
    assert status == 200, original
    instance_id = original['id']
    assert original['device']['name'].startswith('Tong-')
    assert original['device']['model'] == original['device']['name']
    status, renamed, _ = source.request('/admin/api/instances/' + instance_id, {'deviceName': 'Tong-custom'}, 'PATCH')
    assert status == 200, renamed
    assert renamed['device']['guidHex'] == original['device']['guidHex']
    assert renamed['device']['name'] == 'Tong-custom'
    status, response, _ = source.request('/admin/api/debug/call', {
        'instanceId': instance_id, 'action': 'get_version_info', 'params': {}, 'echo': {'test': [1, False]}})
    assert status == 200 and response['retcode'] == 0 and response['echo'] == {'test': [1, False]}, response
    status, response, _ = source.request('/admin/api/debug/call', {
        'instanceId': instance_id, 'action': 'nonstandard_action', 'params': {}})
    assert status == 200 and response['retcode'] != 0, response
    password = uuid.uuid4().hex + uuid.uuid4().hex
    status, encrypted, headers = source.request('/admin/api/instances/' + instance_id + '/export', {'password': password, 'stopSource': True})
    assert status == 200 and isinstance(encrypted, bytes), encrypted
    assert headers.get('Cache-Control') == 'no-store'
    assert b'Tong-custom' not in encrypted
    assert destination.upload(encrypted, 'wrong-password-123')[0] == 400
    changed = bytearray(encrypted)
    changed[-1] ^= 1
    assert destination.upload(bytes(changed), password)[0] == 400
    status, preview, _ = destination.upload(encrypted, password)
    assert status == 200, preview
    assert preview['deviceName'] == 'Tong-custom'
    status, imported, _ = destination.request('/admin/api/migration/import', {'previewId': preview['previewId']})
    assert status == 200, imported
    assert imported['device'] == renamed['device'], (imported['device'], renamed['device'])
    assert not imported['online']
    status, preview, _ = destination.upload(encrypted, password)
    assert status == 200
    assert destination.request('/admin/api/migration/import', {'previewId': preview['previewId']})[0] == 409
    assert destination.request('/admin/api/migration/import', {'previewId': preview['previewId'], 'overwriteId': imported['id']})[0] == 200
    assert destination.request('/admin/api/auth/logout', {})[0] == 200
    assert destination.request('/admin/api/instances')[0] == 401
    print('PASS actual HTTP authentication, CSRF, default/custom device, shared debug dispatcher, encrypted export, wrong password, tampering, separate-deployment import, conflict/overwrite, logout')
    print('NOT TESTED: QQ login, QQ messaging, sign service authentication, valid-ticket online recovery')


if __name__ == '__main__':
    main()
