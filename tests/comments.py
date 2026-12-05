"""Integration coverage for optional page comments."""
import base64
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def exercise_comments(binary):
    binary = str(Path(binary).resolve())
    with tempfile.TemporaryDirectory(prefix='sss-comments-') as tmp:
        root = Path(tmp)
        data = root / 'data'
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        env = {key: value for key, value in os.environ.items() if not key.startswith('SSS_')}
        env.update(HOME=str(root), SSS_UPSTREAM=origin)
        env.update(SSS_UPDATE_CHECK='off', SSS_NO_UPDATE_NOTICE='1')
        admin = 'admin:comments-secret'
        server = None

        def cli(*args, auth=admin, ok=True, cwd=None):
            run_env = dict(env)
            if auth is not None:
                run_env['SSS_BASIC_AUTH'] = auth
            result = subprocess.run([binary, *args], env=run_env, cwd=cwd,
                                    capture_output=True, text=True, timeout=20)
            assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
            return json.loads(result.stdout) if result.stdout else result.stderr

        def request(path, method='GET', body=None, auth=None, headers=None):
            request_headers = dict(headers or {})
            if auth:
                request_headers['Authorization'] = 'Basic ' + base64.b64encode(auth.encode()).decode()
            if body is not None:
                request_headers['Content-Type'] = 'application/json'
            request = Request(origin + path, headers=request_headers, method=method,
                              data=None if body is None else json.dumps(body).encode())
            try:
                response = urlopen(request, timeout=5)
            except HTTPError as error:
                response = error
            raw = response.read()
            try:
                decoded = json.loads(raw) if raw else None
            except (json.JSONDecodeError, UnicodeDecodeError):
                decoded = raw
            return response.status, decoded, response.headers

        def start():
            nonlocal server
            server = subprocess.Popen(
                [binary, 'serve', '--port', str(port), '--data-dir', str(data),
                 '--basic_auth', admin, '--public-url', 'https://sss.example.test'],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            for _ in range(100):
                try:
                    if request('/health')[0] == 200:
                        return
                except OSError:
                    pass
                import time
                time.sleep(.05)
            raise AssertionError('server did not start')

        def stop():
            if server and server.poll() is None:
                server.terminate()
                server.wait(timeout=10)

        def sample_comment(version=1, **overrides):
            body = {
                'version': version,
                'path': 'index.html',
                'selector': 'main > h1:nth-of-type(1)',
                'element_text': 'Title',
                'element_html': '<h1 class="title">Title</h1>',
                'selected_text': None,
                'viewport': {'width': 390, 'height': 844},
                'body': '  Please adjust this title.  ',
            }
            body.update(overrides)
            return body

        try:
            start()
            public = root / 'public'
            (public / 'docs').mkdir(parents=True)
            index = b'<!doctype html><html><body><h1>Title</h1></body></html><!-- mentions </body> -->'
            (public / 'index.html').write_bytes(index)
            (public / 'style.css').write_bytes(b'body { color: red; }')
            (public / 'docs' / 'a.html').write_bytes(b'<main>nested</main>')
            (public / 'binary.html').write_bytes(b'<BODY>\xff</BODY>')
            (public / 'append.html').write_bytes(b'<p>no body close</p>')

            created = cli('new', '--name', 'comments-off', '--basic_auth_view', 'none')
            project = created['id']
            assert created['comments'] is False
            published = cli('sync', str(public), '--project', project)
            assert published['version'] == 1 and published['open_comments'] == 0
            status, script, _ = request(f'/s/{project}/_sss/comments.js')
            assert status == 404
            assert request(f'/s/{project}/_sss/comments')[0] == 404
            assert request(f'/s/{project}/')[1] == (public / 'index.html').read_bytes()

            configured = cli('config', '--project', project, '--comments', 'on')
            assert configured['comments'] is True
            html = request(f'/s/{project}/')[1]
            script_tag = (f'<script src="/s/{project}/_sss/comments.js" data-sss-project="{project}" '
                          f'data-sss-version="1" data-sss-path="index.html" defer></script>').encode()
            assert html == index + script_tag
            fixed_html = request(f'/s/{project}/versions/1/')[1]
            assert fixed_html == index + script_tag
            nested = request(f'/s/{project}/docs/a.html')[1]
            assert f'data-sss-path="docs/a.html"'.encode() in nested
            binary_html = request(f'/s/{project}/binary.html')[1]
            assert binary_html == (public / 'binary.html').read_bytes() + script_tag.replace(b'index.html', b'binary.html')
            append_html = request(f'/s/{project}/append.html')[1]
            assert append_html == (public / 'append.html').read_bytes() + script_tag.replace(b'index.html', b'append.html')
            assert request(f'/s/{project}/style.css')[1] == (public / 'style.css').read_bytes()
            status, script, headers = request(f'/s/{project}/_sss/comments.js')
            assert status == 200 and headers.get('Content-Type') == 'text/javascript; charset=utf-8'
            assert headers.get('Cache-Control') == 'no-store'
            assert headers.get('X-Content-Type-Options') == 'nosniff'
            assert isinstance(script, bytes)

            before_info = cli('info', '--project', project)
            assert before_info['comments'] is True and before_info['open_comments'] == 0
            before_quota = before_info['quota_used_bytes']
            status, first, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Sec-Fetch-Site': 'same-origin'})
            assert status == 201 and first['number'] == 1 and first['body'] == 'Please adjust this title.'
            assert first['status'] == 'open' and first['fixed_in'] is None
            assert first['selected_text'] is None and first['viewport'] == {'width': 390, 'height': 844}
            after_info = cli('info', '--project', project)
            assert after_info['quota_used_bytes'] == before_quota and after_info['open_comments'] == 1

            status, updated, _ = request(f'/s/{project}/_sss/comments/1', 'PATCH', {'body': 'Updated from viewer'}, headers={'Sec-Fetch-Site': 'same-origin'})
            assert status == 200 and updated['body'] == 'Updated from viewer' and updated['status'] == 'open'
            assert request(f'/s/{project}/_sss/comments', 'GET')[1]['comments'][0]['number'] == 1
            status, deleted, _ = request(f'/s/{project}/_sss/comments/1', 'DELETE', headers={'Sec-Fetch-Site': 'same-origin'})
            assert status == 200 and deleted == {'deleted': True, 'number': 1}
            status, second, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment())
            assert status == 201 and second['number'] == 2

            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Sec-Fetch-Site': 'cross-site'})[0] == 403
            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Origin': 'http://attacker.invalid'})[0] == 403
            proxied, proxied_comment, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment(),
                                                  headers={'Origin': 'https://sss.example.test', 'Sec-Fetch-Site': 'same-origin'})
            assert proxied == 201, 'a reverse proxy may rewrite Host; the public URL origin is still accepted'
            assert request(f"/s/{project}/_sss/comments/{proxied_comment['number']}", 'DELETE',
                           headers={'Sec-Fetch-Site': 'same-origin'})[0] == 200
            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Origin': 'http://sss.example.test'})[0] == 403
            invalid = [
                sample_comment(selector='s' * 1001),
                sample_comment(element_text='t' * 501),
                sample_comment(element_html='h' * 2001),
                sample_comment(selected_text='s' * 1001),
                sample_comment(viewport={'width': 0, 'height': 844}),
                sample_comment(body='  '),
                sample_comment(body='b' * 4001),
                sample_comment(version=9999),
                {**sample_comment(), 'unknown': True},
            ]
            for invalid_body in invalid:
                assert request(f'/s/{project}/_sss/comments', 'POST', invalid_body)[0] == 400

            api = request(f'/api/projects/{project}/comments', auth=admin)
            assert api[0] == 200 and api[1]['open'] == 1
            assert [comment['number'] for comment in api[1]['comments']] == [2]
            assert request(f'/api/projects/{project}/comments?status=all', auth=admin)[1]['comments'][0]['number'] == 2
            assert request(f'/api/projects/{project}/comments?status=bad', auth=admin)[0] == 400
            assert request(f'/api/projects/{project}/comments', auth=None)[0] == 401

            (public / 'index.html').write_bytes(b'<html><body>version two</body></html>')
            published = cli('sync', str(public), '--project', project)
            assert published['version'] == 2 and published['open_comments'] == 1
            assert cli('comments', '--project', project)['open'] == 1
            assert cli('comments', '--project', project)['comments'][0]['number'] == 2
            assert '400' in cli('comments', 'resolve', '2', '--project', project, '--fixed-in', '9999', ok=False)
            resolved = cli('comments', 'resolve', '2', '--project', project, '--fixed-in', '2')
            assert resolved['status'] == 'resolved' and resolved['fixed_in'] == 2
            filtered = request(f'/api/projects/{project}/comments?status=resolved', auth=admin)[1]
            assert filtered['open'] == 0 and filtered['comments'][0]['fixed_in'] == 2
            assert cli('comments', '--project', project)['comments'] == []
            reopened = cli('comments', 'reopen', '2', '--project', project)
            assert reopened['status'] == 'open' and reopened['fixed_in'] is None
            assert cli('comments', '--project', project)['open'] == 1

            with sqlite3.connect(data / 'sss.db') as db:
                next_comment = db.execute('SELECT next_comment FROM projects WHERE id=?', [project]).fetchone()[0]
                assert next_comment == 4, "the deleted proxy-case comment kept its number"
                db.execute("INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES(?,99,1,'index.html','main','x','<main>x</main>',NULL,390,844,'untrusted viewer text','open',NULL,1,1)", [project])
            assert cli('config', '--project', project, '--comments', 'off')['comments'] is False
            assert request(f'/api/projects/{project}/comments', auth=admin)[0] == 200
            assert request(f'/s/{project}/_sss/comments.js')[0] == 404
            assert request(f'/s/{project}/_sss/comments')[0] == 404
            status, deleted, _ = request(f'/api/projects/{project}', method='DELETE', auth=admin)
            assert status == 200 and deleted['deleted'] == project
            with sqlite3.connect(data / 'sss.db') as db:
                assert db.execute('SELECT COUNT(*) FROM comments WHERE project=?', [project]).fetchone()[0] == 0

            basic_project = cli('new', '--name', 'basic-view', '--comments', 'on',
                                '--basic_auth_view', 'reader:view-secret')['id']
            basic_site = root / 'basic-site'
            basic_site.mkdir()
            (basic_site / 'index.html').write_text('<body>private view</body>')
            cli('sync', str(basic_site), '--project', basic_project)
            assert request(f'/s/{basic_project}/_sss/comments.js')[0] == 401
            assert request(f'/s/{basic_project}/_sss/comments.js', auth='reader:view-secret')[0] == 200
            assert request(f'/s/{basic_project}/_sss/comments', auth='reader:view-secret')[0] == 200

            limited = cli('new', '--name', 'comment-limit', '--comments', 'on',
                          '--basic_auth_view', 'none')['id']
            limited_site = root / 'limited-site'
            limited_site.mkdir()
            (limited_site / 'index.html').write_text('<body>limit</body>')
            cli('sync', str(limited_site), '--project', limited)
            with sqlite3.connect(data / 'sss.db') as db:
                db.executemany(
                    "INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES(?,?,1,'index.html','main','','',NULL,1,1,'seeded','open',NULL,1,1)",
                    [(limited, number) for number in range(1, 1001)],
                )
                db.execute('UPDATE projects SET next_comment=1001 WHERE id=?', [limited])
            status, result, _ = request(f'/s/{limited}/_sss/comments', 'POST', sample_comment())
            assert status == 507 and result['error'] == 'comment limit reached', (status, result)

            upload_dir = root / '_sss'
            upload_dir.mkdir()
            (upload_dir / 'hidden.html').write_text('reserved')
            result = cli('upload', '_sss/hidden.html', '--project', limited, cwd=root, ok=False)
            assert 'excluded path' in result
            manifest = request(f'/api/projects/{limited}/manifest', auth=admin)[1]
            upload = {'mode': 'upload', 'base_revision': manifest['revision'],
                      'files': {'_sss/hidden.html': base64.b64encode(b'reserved').decode()}}
            assert request(f'/api/projects/{limited}/versions', 'POST', upload, auth=admin)[0] == 400

            enabled_by_new = cli('new', '--name', 'new-comments-on', '--comments', 'on')
            assert enabled_by_new['comments'] is True
            listed = request('/api/projects', auth=admin)[1]['projects']
            assert next(project for project in listed if project['id'] == enabled_by_new['id'])['comments'] is True
        finally:
            stop()
    print('PASS: comments enablement, injection, viewer APIs, publisher CLI/API, validation, auth, limits, path reservation, and cleanup')
