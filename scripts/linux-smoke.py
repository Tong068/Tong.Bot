"""Run the published Linux app twice with synthetic data, then exercise real HTTP migration.
Run on Linux: python3 scripts/linux-smoke.py artifacts/linux-x64
No QQ connection, sign credential, or existing account data is used.
"""
import importlib.util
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


def unused_port():
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        return listener.getsockname()[1]


def main():
    if sys.platform != 'linux':
        raise SystemExit('This smoke test requires Linux.')
    app = Path(sys.argv[1]).resolve()
    executable = app / 'Tong.Bot'
    if not executable.is_file():
        raise SystemExit('Publish a self-contained linux-x64 app first.')
    processes = []
    with tempfile.TemporaryDirectory(prefix='tong-linux-smoke-') as temporary:
        root = Path(temporary)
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
                                   ASPNETCORE_URLS=origin)
                process = subprocess.Popen([str(executable)], cwd=app, env=environment,
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                processes.append(process)
                deadline = time.monotonic() + 30
                while True:
                    if process.poll() is not None:
                        raise RuntimeError('Linux application exited before health check')
                    try:
                        with urllib.request.urlopen(origin + '/healthz', timeout=1) as response:
                            assert json.load(response)['healthy']
                        break
                    except OSError:
                        if time.monotonic() > deadline:
                            raise RuntimeError('Linux health check timed out') from None
                        time.sleep(0.1)
                with urllib.request.urlopen(origin + '/admin/') as response:
                    html = response.read().decode()
                import re
                script = re.search(r'src="([^"]+\.js)"', html)
                assert script, 'production JS link missing'
                with urllib.request.urlopen(origin + script.group(1)) as response:
                    assert response.status == 200 and 'javascript' in response.headers['Content-Type']
                assert data.stat().st_mode & 0o777 == 0o700
                assert (data / 'admin.json').stat().st_mode & 0o777 == 0o600
                origins.append(origin)
            os.environ.update(TONG_TEST_USERNAME=username, TONG_TEST_PASSWORD=password,
                              TONG_TEST_SOURCE=origins[0], TONG_TEST_DESTINATION=origins[1])
            spec = importlib.util.spec_from_file_location('http_checks', Path(__file__).with_name('http-checks.py'))
            checks = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(checks)
            checks.main()
            for state in root.glob('*/instances/*.json'):
                assert state.stat().st_mode & 0o777 == 0o600
            print('PASS Linux x64 actual processes, static JS, 0700/0600 permissions and cross-directory HTTP migration')
        finally:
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
