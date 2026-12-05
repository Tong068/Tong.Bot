"""Test-only external capability API. Never generates signatures or contacts QQ."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get('Authorization') != 'Bearer ' + self.server.token:
            self.reply(401, {'code': 401, 'message': 'UNAUTHORIZED', 'value': None})
        elif self.path == '/api/tong/v1/capabilities':
            self.reply(200, {'code': 0, 'value': {'profiles': [{
                'profile': 'linux-x64-3.2.35-54395', 'cold_signing': True,
                'full_lifecycle': True, 'transport': '/api/tong/v1/contexts',
            }]}})
        else:
            self.reply(404, {'code': 404, 'message': 'FIXTURE_ROUTE_UNSUPPORTED', 'value': None})

    def do_POST(self):
        self.reply(501, {'code': 501, 'message': 'FIXTURE_NEVER_SIGNS', 'value': None})

    def reply(self, status, value):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


def create_server(token):
    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    server.token = token
    return server


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--port-file', type=Path, required=True)
    args = parser.parse_args()
    with create_server(os.environ['TONG_TEST_SIGN_TOKEN']) as server:
        args.port_file.write_text(str(server.server_port), encoding='ascii')
        server.serve_forever()
