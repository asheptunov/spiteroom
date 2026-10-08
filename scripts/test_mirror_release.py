#!/usr/bin/env python3
"""Exercise the publisher against a local HTTP GitLab double, including failures."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
import threading
import unittest

from mirror_release import GitLab, Interrupted, MirrorError, bundle, publish


class MirrorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.files = {'Spiteroom-1.2.3-x64.msi': b'windows installer',
                      'Spiteroom-1.2.3-arm64.dmg': b'macos installer'}
        self.files['SHA256SUMS'] = ''.join(f'{hashlib.sha256(data).hexdigest()}  {name}\n'
                                         for name, data in self.files.items()).encode()
        for name, data in self.files.items():
            (self.directory / name).write_bytes(data)
        self.release = {'tag_name': 'v1.2.3', 'name': 'Spiteroom 1.2.3', 'body': 'Reviewed release notes',
                        'draft': False, 'prerelease': False, 'published_at': '2026-10-08T12:00:00Z',
                        'created_at': '2026-10-08T11:00:00Z',
                        'assets': [{'name': name, 'size': len(data), 'digest': 'sha256:' + hashlib.sha256(data).hexdigest()}
                                   for name, data in self.files.items()]}
        self.state = {'packages': {}, 'release': None, 'writes': 0, 'fail_put': False, 'ambiguous_post': False}
        state = self.state

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, body):
                data = body if isinstance(body, bytes) else json.dumps(body).encode()
                self.send_response(status)
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                if self.path == '/api/v4/projects/1':
                    self.reply(200, {'id': 1, 'visibility': 'public', 'default_branch': 'main', 'web_url': origin + '/project'})
                elif '/packages/' in self.path or '/downloads/' in self.path:
                    if self.headers.get('PRIVATE-TOKEN'):
                        self.reply(403, {})
                        return
                    path = self.path
                    if '/downloads/' in path and state['release']:
                        name = path.rsplit('/', 1)[1]
                        path = next(x['url'].removeprefix(origin) for x in state['release']['assets']['links'] if x['name'] == name)
                    self.reply(200 if path in state['packages'] else 404, state['packages'].get(path, b''))
                else:
                    self.reply(200 if state['release'] else 404, state['release'])

            def do_PUT(self):
                data = self.rfile.read(int(self.headers['Content-Length']))
                if state['fail_put']:
                    state['fail_put'] = False
                    self.reply(500, {})
                    return
                state['packages'][self.path] = data
                state['writes'] += 1
                self.reply(201, {})

            def do_POST(self):
                state['release'] = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                state['writes'] += 1
                self.reply(500 if state['ambiguous_post'] else 201, state['release'])

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        origin = f'http://127.0.0.1:{self.server.server_port}'
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.api = GitLab('1', 'test-credential', origin + '/api/v4')
        self.hashes = bundle(self.directory, self.release, 'v1.2.3')

    def run_publish(self, **kwargs):
        publish(self.api, self.directory, self.release, 'v1.2.3', self.hashes, **kwargs)

    def test_success_and_repeat_have_identical_assets_and_no_extra_writes(self):
        self.run_publish()
        self.assertEqual(self.state['writes'], 4)
        self.assertEqual(self.state['release']['description'], self.release['body'])
        self.run_publish()
        self.assertEqual(self.state['writes'], 4)

    def test_interruption_never_advertises_partial_release_and_retry_recovers(self):
        with self.assertRaises(Interrupted):
            self.run_publish(interrupt_after=1)
        self.assertIsNone(self.state['release'])
        self.assertEqual(len(self.state['packages']), 1)
        self.run_publish()
        self.assertEqual(self.state['writes'], 4)

    def test_http_upload_failure_can_be_retried(self):
        self.state['fail_put'] = True
        with self.assertRaises(MirrorError):
            self.run_publish()
        self.assertIsNone(self.state['release'])
        self.run_publish()
        self.assertEqual(self.state['writes'], 4)

    def test_ambiguous_post_is_reconciled_without_duplicate_release(self):
        self.state['ambiguous_post'] = True
        self.run_publish()
        self.assertEqual(self.state['writes'], 4)

    def test_conflicting_published_release_is_never_overwritten(self):
        self.run_publish()
        self.state['release']['description'] = 'Something else'
        with self.assertRaisesRegex(MirrorError, 'refusing to overwrite'):
            self.run_publish()
        self.assertEqual(self.state['writes'], 4)

    def test_corrupted_staging_is_not_overwritten_or_advertised(self):
        with self.assertRaises(Interrupted):
            self.run_publish(interrupt_after=1)
        path = next(iter(self.state['packages']))
        self.state['packages'][path] = b'corrupt'
        with self.assertRaisesRegex(MirrorError, 'checksum mismatch'):
            self.run_publish()
        self.assertEqual(self.state['writes'], 1)
        self.assertIsNone(self.state['release'])

    def test_stage_only_does_not_publish(self):
        self.run_publish(stage_only=True)
        self.assertIsNone(self.state['release'])
        self.assertEqual(self.state['writes'], 3)

    def test_bad_bundles_are_rejected_before_network(self):
        for update in [{'draft': True}, {'prerelease': True}, {'tag_name': 'v9.0.0'}, {'body': ''},
                       {'assets': self.release['assets'][:2]}]:
            release = copy.deepcopy(self.release)
            release.update(update)
            with self.subTest(update=update), self.assertRaises(MirrorError):
                bundle(self.directory, release, 'v1.2.3')
        (self.directory / 'Spiteroom-1.2.3-x64.msi').write_bytes(b'bad')
        with self.assertRaises(MirrorError):
            bundle(self.directory, self.release, 'v1.2.3')

    def test_manifest_cannot_include_paths_duplicates_or_wrong_hashes(self):
        for data in [b'0' * 64 + b'  ../evil\n', self.files['SHA256SUMS'] * 2,
                     self.files['SHA256SUMS'].replace(b'a', b'b')]:
            release = copy.deepcopy(self.release)
            (self.directory / 'SHA256SUMS').write_bytes(data)
            for asset in release['assets']:
                if asset['name'] == 'SHA256SUMS':
                    asset.update(size=len(data), digest='sha256:' + hashlib.sha256(data).hexdigest())
            with self.subTest(data=data), self.assertRaises(MirrorError):
                bundle(self.directory, release, 'v1.2.3')


if __name__ == '__main__':
    unittest.main()
