#!/usr/bin/env python3
"""Stage immutable GitLab packages, then advertise a complete release in one POST."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from urllib.error import HTTPError, URLError
from urllib.parse import quote
from urllib.request import HTTPRedirectHandler, Request, build_opener

PRODUCTION_PROJECT = '84483823'


class MirrorError(Exception):
    pass


class Interrupted(MirrorError):
    pass


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise MirrorError('Authenticated API unexpectedly redirected; refusing to forward credentials')


def digest(stream):
    result = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b''):
        result.update(chunk)
    return result.hexdigest()


def bundle(directory, release, tag, allow_draft=False):
    if not re.fullmatch(r'v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)', tag):
        raise MirrorError('Expected stable vX.Y.Z tag')
    if release.get('tag_name') != tag or release.get('prerelease') or (release.get('draft') and not allow_draft):
        raise MirrorError('Canonical release must match the tag and be a reviewed stable release')
    if not release.get('body', '').strip():
        raise MirrorError('Canonical release notes are empty')
    assets = release.get('assets', [])
    names = [a['name'] for a in assets]
    installers = [n for n in names if n != 'SHA256SUMS']
    pattern = rf'(?:Spiteroom|RawPhotoEditor)-{re.escape(tag[1:])}(?:-(?:x64|arm64|universal))?\.(?:msi|dmg)'
    if (len(names) != 3 or len(set(names)) != 3 or 'SHA256SUMS' not in names
            or sum(n.endswith('.msi') for n in installers) != 1
            or sum(n.endswith('.dmg') for n in installers) != 1
            or not all(re.fullmatch(pattern, n) for n in installers)):
        raise MirrorError('Require exactly one version-matched MSI, one DMG, and SHA256SUMS')
    hashes = {}
    for asset in assets:
        path = directory / asset['name']
        if path.is_symlink() or not path.is_file() or path.stat().st_size != asset['size']:
            raise MirrorError(f"Missing or size-mismatched canonical asset: {asset['name']}")
        with path.open('rb') as stream:
            hashes[asset['name']] = digest(stream)
        if asset.get('digest') and asset['digest'] != 'sha256:' + hashes[asset['name']]:
            raise MirrorError(f"GitHub digest mismatch: {asset['name']}")
    checksums = {}
    for line in (directory / 'SHA256SUMS').read_text(encoding='utf-8').splitlines():
        match = re.fullmatch(r'([a-fA-F0-9]{64}) [ *]([^/\\]+)', line)
        if not match or match[2] in checksums:
            raise MirrorError('Malformed or duplicate SHA256SUMS entry')
        checksums[match[2]] = match[1].lower()
    if checksums != {n: hashes[n] for n in installers}:
        raise MirrorError('SHA256SUMS must match both canonical installers exactly')
    return hashes


class GitLab:
    def __init__(self, project, token, base='https://gitlab.com/api/v4'):
        self.root = f'{base}/projects/{quote(str(project), safe="")}'
        self.token = token
        self.authenticated = build_opener(NoRedirect())
        self.public = build_opener()

    def api(self, method, path, payload=None, file=None, missing_ok=False):
        headers = {'PRIVATE-TOKEN': self.token}
        data = None
        if payload is not None:
            headers['Content-Type'] = 'application/json'
            data = json.dumps(payload).encode()
        if file is not None:
            headers.update({'Content-Type': 'application/octet-stream', 'Content-Length': str(file.stat().st_size)})
            data = file.open('rb')
        try:
            with self.authenticated.open(Request(self.root + path, data=data, headers=headers, method=method), timeout=120) as response:
                body = response.read()
                return json.loads(body) if body else None
        except HTTPError as error:
            if error.code == 404 and missing_ok:
                return None
            raise MirrorError(f'GitLab {method} failed (HTTP {error.code}); retry after resolving access/service errors') from None
        finally:
            if file is not None:
                data.close()

    def public_hash(self, url, missing_ok=False):
        # A separate opener never receives the publisher credential.
        try:
            with self.public.open(url, timeout=120) as response:
                return digest(response)
        except HTTPError as error:
            if error.code == 404 and missing_ok:
                return None
            raise MirrorError(f'Unauthenticated download failed (HTTP {error.code})') from None


def verify_release(api, existing, release, tag, hashes, web_url):
    links = existing.get('assets', {}).get('links', [])
    if (existing.get('tag_name') != tag or existing.get('description') != release['body']
            or len(links) != len(hashes) or {x['name'] for x in links} != set(hashes)):
        raise MirrorError('Existing mirror differs from canonical release; refusing to overwrite it')
    for name, expected in hashes.items():
        url = f'{web_url}/-/releases/{tag}/downloads/{quote(name)}'
        if api.public_hash(url) != expected:
            raise MirrorError(f'Published asset checksum mismatch: {name}; no overwrite attempted')


def publish(api, directory, release, tag, hashes, stage_only=False, interrupt_after=0):
    project = api.api('GET', '')
    if project.get('visibility') != 'public':
        raise MirrorError('Mirror project must be public for installed clients')
    if interrupt_after and str(project['id']) == PRODUCTION_PROJECT:
        raise MirrorError('Failure injection is forbidden on the production mirror')
    release_path = f'/releases/{tag}'
    existing = api.api('GET', release_path, missing_ok=True)
    if existing is not None:
        verify_release(api, existing, release, tag, hashes, project['web_url'])
        print(f'{tag}: existing release matches; no writes needed')
        return
    # A content-addressed package version makes staging deterministic across retries.
    package_version = f'{tag[1:]}-{hashes["SHA256SUMS"][:16]}'
    links = []
    for index, (name, expected) in enumerate(sorted(hashes.items()), 1):
        path = f'/packages/generic/spiteroom/{package_version}/{quote(name)}'
        url = api.root + path
        actual = api.public_hash(url, missing_ok=True)
        if actual is None:
            api.api('PUT', path, file=directory / name)
            actual = api.public_hash(url)
        if actual != expected:
            raise MirrorError(f'Staged asset checksum mismatch: {name}; refusing to overwrite')
        links.append({'name': name, 'url': url, 'direct_asset_path': '/' + name, 'link_type': 'package'})
        print(f'Verified public staged asset: {name}')
        if interrupt_after == index:
            raise Interrupted('Intentional rehearsal interruption; no release has been advertised')
    if stage_only:
        print('All assets staged and verified; release feed unchanged')
        return
    payload = {'tag_name': tag, 'ref': project['default_branch'], 'name': release.get('name') or tag,
               'description': release['body'], 'released_at': release.get('published_at') or release['created_at'],
               'assets': {'links': links}}
    try:
        api.api('POST', '/releases', payload=payload)
    except (MirrorError, URLError, TimeoutError, OSError):
        # The server may have committed before a timeout. Never blindly POST again.
        existing = api.api('GET', release_path, missing_ok=True)
        if existing is None:
            raise
        verify_release(api, existing, release, tag, hashes, project['web_url'])
    existing = api.api('GET', release_path)
    verify_release(api, existing, release, tag, hashes, project['web_url'])
    print(f'{tag}: complete release published and public checksums verified')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tag', required=True)
    parser.add_argument('--project', default=PRODUCTION_PROJECT)
    parser.add_argument('--assets-dir', type=Path, required=True)
    parser.add_argument('--release-json', type=Path, required=True)
    parser.add_argument('--stage-only', action='store_true')
    parser.add_argument('--allow-draft', action='store_true', help='Only for staging or isolated rehearsals')
    parser.add_argument('--interrupt-after', type=int, default=0, help='Rehearsal only: exit 75 after N staged files')
    args = parser.parse_args()
    try:
        if args.allow_draft and args.project == PRODUCTION_PROJECT and not args.stage_only:
            raise MirrorError('Production publication requires a published GitHub release')
        token = os.environ.get('GITLAB_TOKEN', '').strip()
        if not token:
            raise MirrorError('GITLAB_TOKEN is missing')
        release = json.loads(args.release_json.read_text(encoding='utf-8'))
        hashes = bundle(args.assets_dir, release, args.tag, args.allow_draft)
        publish(GitLab(args.project, token), args.assets_dir, release, args.tag, hashes,
                args.stage_only, args.interrupt_after)
    except Interrupted as error:
        print(str(error), file=sys.stderr)
        return 75
    except (MirrorError, URLError, OSError, ValueError, KeyError) as error:
        # Never dump API bodies, headers, or tokens into CI logs.
        message = str(error) if isinstance(error, MirrorError) else type(error).__name__
        print(f'Mirror failed: {message}. See docs/RELEASE_MIRROR.md for recovery.', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
