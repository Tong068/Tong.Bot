"""Check the production container using a disposable volume and no QQ account."""
import json
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid


def docker(*arguments):
    return subprocess.check_output(['docker', *arguments], text=True).strip()


def main():
    image = sys.argv[1]
    name = 'tong-bot-ci-' + uuid.uuid4().hex
    volume = name + '-data'
    docker('volume', 'create', volume)
    try:
        docker('run', '--detach', '--name', name,
               '--read-only', '--cap-drop=ALL', '--security-opt=no-new-privileges:true',
               '--tmpfs', '/tmp:size=32m,mode=1777',
               '--mount', f'type=volume,src={volume},dst=/data',
               '--publish', '127.0.0.1::8080', image)
        info = json.loads(docker('inspect', name))[0]
        assert info['Config']['User'] == '10001:65534'
        port = info['NetworkSettings']['Ports']['8080/tcp'][0]['HostPort']
        origin = f'http://127.0.0.1:{port}'

        def request(path):
            try:
                response = urllib.request.urlopen(origin + path, timeout=2)
            except urllib.error.HTTPError as error:
                response = error
            with response:
                return response.status, response.read()

        deadline = time.monotonic() + 30
        while True:
            try:
                status, body = request('/healthz')
                if status == 200 and json.loads(body)['alive']:
                    break
            except (OSError, ValueError):
                pass
            if time.monotonic() >= deadline:
                raise RuntimeError('Container health check timed out')
            if docker('inspect', '--format', '{{.State.Running}}', name) != 'true':
                raise RuntimeError('Container exited before becoming healthy')
            time.sleep(0.2)
        status, html = request('/admin/')
        assert status == 200
        asset = re.search(r'src="([^"]+\.js)"', html.decode())
        assert asset, 'Production JS missing'
        assert request(asset.group(1))[0] == 200
        assert request('/admin/api/instances')[0] == 401
        assert request('/readyz')[0] == 503, 'Unconfigured signing must not be ready'
        assert docker('exec', name, 'stat', '-c', '%a', '/data') == '700'
        docker('exec', name, 'sh', '-ec',
               'test -x /app/tong-media-tool; command -v ffmpeg; command -v ffprobe')
        print('PASS container health, production UI, authentication, non-root user and read-only filesystem')
    except Exception:
        subprocess.run(['docker', 'logs', name], check=False)
        raise
    finally:
        subprocess.run(['docker', 'rm', '--force', name], check=False, stdout=subprocess.DEVNULL)
        subprocess.run(['docker', 'volume', 'rm', volume], check=False, stdout=subprocess.DEVNULL)


if __name__ == '__main__':
    main()
