"""Run the native Rust app twice with synthetic data and exercise its admin API.
Run: python scripts/linux-smoke.py <release-directory> [web-dist-directory]
Supports Linux and Windows; permission assertions apply on Linux only.
No QQ connection, sign credential, or existing account data is used.
"""
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import json
import importlib.util
import threading


def unused_port():
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        return listener.getsockname()[1]


def main():
    app = Path(sys.argv[1]).resolve()
    web = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else app / 'wwwroot'
    executable = app / ('tong-server.exe' if os.name == 'nt' else 'tong-server')
    if not executable.is_file():
        raise SystemExit('Build the native Rust release binary first.')
    spec = importlib.util.spec_from_file_location('sign_fixture', Path(__file__).with_name('sign-api-fixture.py'))
    fixture_module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fixture_module)
    token = secrets.token_urlsafe(32)
    fixture = fixture_module.create_server(token)
    threading.Thread(target=fixture.serve_forever, daemon=True).start()
    processes = []
    with tempfile.TemporaryDirectory(prefix='tong-linux-smoke-') as temporary:
        root = Path(temporary).resolve()
        # TemporaryDirectory recursively removes this owned path on exit.
        if root.parent != Path(tempfile.gettempdir()).resolve() or not root.name.startswith('tong-linux-smoke-'):
            raise RuntimeError('Unexpected temporary workspace')
        username = 'linux-smoke'
        password = secrets.token_urlsafe(32)
        base_environment = {k: v for k, v in os.environ.items() if not k.startswith('TONG_BOT_')}
        try:
            origins = []
            for number in (1, 2):
                data = root / str(number)
                origin = 'http://127.0.0.1:' + str(unused_port())
                environment = dict(base_environment, TONG_BOT_DATA=str(data), TONG_BOT_ADMIN_ORIGIN=origin,
                                   TONG_BOT_ADMIN_USERNAME=username, TONG_BOT_ADMIN_PASSWORD=password,
                                   TONG_BOT_HOST='127.0.0.1', TONG_BOT_PORT=origin.rsplit(':', 1)[1],
                                   TONG_BOT_WEB_DIR=str(web),
                                   TONG_BOT_SIGN_URL=f'http://127.0.0.1:{fixture.server_port}',
                                   TONG_BOT_SIGN_TOKEN=token,
                                   TONG_BOT_DEVICE_OS_VERSION='synthetic-kernel')
                process = subprocess.Popen([str(executable)], cwd=app, env=environment,
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                processes.append(process)
                deadline = time.monotonic() + 30
                while True:
                    if process.poll() is not None:
                            raise RuntimeError('Application exited before health check')
                    try:
                        with urllib.request.urlopen(origin + '/healthz', timeout=1) as response:
                            assert json.load(response)['alive']
                        break
                    except OSError:
                        if time.monotonic() > deadline:
                            raise RuntimeError('Health check timed out') from None
                        time.sleep(0.1)
                with urllib.request.urlopen(origin + '/admin/') as response:
                    html = response.read().decode()
                import re
                script = re.search(r'src="([^"]+\.js)"', html)
                assert script, 'production JS link missing'
                with urllib.request.urlopen(origin + script.group(1)) as response:
                    assert response.status == 200 and 'javascript' in response.headers['Content-Type']
                if sys.platform == 'linux':
                    assert data.stat().st_mode & 0o777 == 0o700
                    admin_file = data / '.private' / 'tong-client' / 'admin.json'
                    assert admin_file.stat().st_mode & 0o777 == 0o600
                assert not (data / '.private' / 'tong-signing').exists()
                origins.append(origin)
            os.environ.update(TONG_TEST_USERNAME=username, TONG_TEST_PASSWORD=password,
                              TONG_TEST_SOURCE=origins[0], TONG_TEST_DESTINATION=origins[1])
            spec = importlib.util.spec_from_file_location('http_checks', Path(__file__).with_name('http-checks.py'))
            checks = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(checks)
            checks.main()
            print('PASS native Rust processes, external-only signing, static JS, API authentication and retired signing routes')
            if sys.platform == 'linux':
                print('PASS Linux credential 0600 and private directory 0700 permissions')
        finally:
            fixture.shutdown()
            fixture.server_close()
            for process in processes:
                if process.poll() is None:
                    process.terminate()
            for process in processes:
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)


if __name__ == '__main__':
    main()
