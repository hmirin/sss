"""Integration coverage for optional page comments."""
import base64
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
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

        same = {'Sec-Fetch-Site': 'same-origin'}
        alice = bob = same

        def sample_comment(version=1, **overrides):
            body = {
                'version': version,
                'path': 'index.html',
                'selector': 'main > h1:nth-of-type(1)',
                'element_text': 'Title',
                'element_html': '<h1 class="title">Title</h1>',
                'selected_text': None,
                'viewport': {'width': 390, 'height': 844},
                'author': '  Ada   Lovelace ',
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
            status, first, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers=alice)
            assert status == 201 and first['number'] == 1 and first['body'] == 'Please adjust this title.'
            assert first['status'] == 'open' and first['fixed_in'] is None and first['replies'] == []
            assert first['author'] == {'name': 'Ada Lovelace', 'publisher': False} and 'mine' not in first
            assert first['edited_at'] is None and first['edited_by'] is None
            assert first['selected_text'] is None and first['viewport'] == {'width': 390, 'height': 844}
            after_info = cli('info', '--project', project)
            assert after_info['quota_used_bytes'] == before_quota and after_info['open_comments'] == 1
            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(author=' '), headers=alice)[0] == 400
            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(author='n' * 61), headers=alice)[0] == 400
            assert request(f'/s/{project}/_sss/comments', 'POST', {k: v for k, v in sample_comment().items() if k != 'author'})[0] == 400

            assert request(f'/s/{project}/_sss/comments/1', 'PATCH', {'body': 'No editor name'}, headers=bob)[0] == 400
            status, updated, _ = request(f'/s/{project}/_sss/comments/1', 'PATCH', {'body': 'Edited by Bob', 'author': 'Bob'}, headers=bob)
            assert status == 200 and updated['body'] == 'Edited by Bob'
            assert updated['edited_by'] == 'Bob' and updated['edited_at'] is not None
            assert updated['author']['name'] == 'Ada Lovelace', 'editing keeps the original author'

            status, thread, _ = request(f'/s/{project}/_sss/comments/1/replies', 'POST', {'body': ' Agreed ', 'author': 'Bob'}, headers=bob)
            assert status == 201 and [r['body'] for r in thread['replies']] == ['Agreed']
            reply = thread['replies'][0]
            assert reply['id'] == 1 and reply['kind'] == 'reply' and reply['author'] == {'name': 'Bob', 'publisher': False}
            assert request(f'/s/{project}/_sss/comments/1/replies', 'POST', {'body': '', 'author': 'Bob'}, headers=bob)[0] == 400
            assert request(f'/s/{project}/_sss/comments/1/replies', 'POST', {'body': 'x'}, headers=bob)[0] == 400
            status, thread, _ = request(f'/s/{project}/_sss/comments/1/replies/1', 'PATCH', {'body': 'Agreed, edited', 'author': 'Ada'}, headers=alice)
            assert status == 200 and thread['replies'][0]['body'] == 'Agreed, edited'
            assert thread['replies'][0]['edited_by'] == 'Ada' and thread['replies'][0]['edited_at']
            assert request(f'/s/{project}/_sss/comments/1/replies/9', 'PATCH', {'body': 'x', 'author': 'Bob'}, headers=bob)[0] == 404
            assert request(f'/s/{project}/_sss/comments/1/replies/9', 'DELETE', headers=bob)[0] == 404
            assert request(f'/s/{project}/_sss/comments/1/replies', 'POST', {'body': 'x', 'author': 'Bob'},
                           headers={'Sec-Fetch-Site': 'cross-site'})[0] == 403

            status, thread, _ = request(f'/s/{project}/_sss/comments/1', 'PATCH',
                                        {'status': 'resolved', 'fixed_in': 1, 'author': 'Bob', 'reply': 'Done'}, headers=bob)
            assert status == 200 and thread['status'] == 'resolved' and thread['fixed_in'] == 1
            event = thread['replies'][-1]
            assert (event['kind'], event['body'], event['fixed_in'], event['author']['name']) == ('resolved', 'Done', 1, 'Bob')
            assert request(f'/s/{project}/_sss/comments/1', 'PATCH', {'status': 'resolved', 'author': 'Bob', 'reply': 'Again'}, headers=bob)[0] == 400
            assert request(f'/s/{project}/_sss/comments/1', 'PATCH', {'status': 'open'}, headers=alice)[0] == 400, 'status changes need an author'
            status, thread, _ = request(f'/s/{project}/_sss/comments/1', 'PATCH', {'status': 'open', 'author': 'Ada'}, headers=alice)
            assert status == 200 and [r['kind'] for r in thread['replies']] == ['reply', 'resolved', 'reopened']
            assert thread['replies'][-1]['body'] == ''

            status, deleted, _ = request(f'/s/{project}/_sss/comments/1/replies/1', 'DELETE', headers=bob)
            assert status == 200 and deleted == {'deleted': True, 'number': 1, 'reply': 1}
            status, deleted, _ = request(f'/s/{project}/_sss/comments/1', 'DELETE', headers=bob)
            assert status == 200 and deleted == {'deleted': True, 'number': 1}
            assert request(f'/s/{project}/_sss/comments/1', 'DELETE', headers=bob)[0] == 404
            with sqlite3.connect(data / 'sss.db') as db:
                assert db.execute('SELECT COUNT(*) FROM comment_replies WHERE project=?', [project]).fetchone()[0] == 0
            status, second, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers=alice)
            assert status == 201 and second['number'] == 2

            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Sec-Fetch-Site': 'cross-site'})[0] == 403
            assert request(f'/s/{project}/_sss/comments', 'POST', sample_comment(), headers={'Origin': 'http://attacker.invalid'})[0] == 403
            proxied, proxied_comment, _ = request(f'/s/{project}/_sss/comments', 'POST', sample_comment(),
                                                  headers={**alice, 'Origin': 'https://sss.example.test'})
            assert proxied == 201, 'a reverse proxy may rewrite Host; the public URL origin is still accepted'
            assert request(f"/s/{project}/_sss/comments/{proxied_comment['number']}", 'DELETE',
                           headers=alice)[0] == 200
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
                assert request(f'/s/{project}/_sss/comments', 'POST', invalid_body, headers=alice)[0] == 400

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
            reopened = cli('comments', 'reopen', '2', '--project', project, '--message', 'Still off on mobile')
            assert reopened['status'] == 'open' and reopened['fixed_in'] is None
            assert [(r['kind'], r['author']) for r in reopened['replies']] == [
                ('resolved', {'name': 'Publisher', 'publisher': True}),
                ('reopened', {'name': 'Publisher', 'publisher': True})]
            assert reopened['replies'][1]['body'] == 'Still off on mobile'
            assert cli('comments', '--project', project)['open'] == 1
            replied = cli('comments', 'reply', '2', '--project', project, '--body', 'Looking into it', '--author', 'Agent')
            assert replied['replies'][-1]['author'] == {'name': 'Agent', 'publisher': True}
            reply_id = replied['replies'][-1]['id']

            idle = cli('comments', '--project', project, '--wait', '1s')
            assert idle['comments'] == [] and idle['open'] == 1
            with ThreadPoolExecutor(max_workers=1) as executor:
                waiting = executor.submit(cli, 'comments', '--project', project, '--wait', '10s')
                time.sleep(.3)
                assert not waiting.done()
                assert request(f'/s/{project}/_sss/comments/2/replies', 'POST',
                               {'author': 'Alice', 'body': 'Shorter, please'}, headers=alice)[0] == 201
                answered = waiting.result(timeout=7)
            assert [comment['number'] for comment in answered['comments']] == [2]
            assert answered['comments'][0]['replies'][-1]['body'] == 'Shorter, please'
            assert cli('comments', '--project', project, '--wait', '10s') == answered
            assert 'cannot be used with' in cli('comments', '--project', project, '--wait', '1s',
                                                '--status', 'all', ok=False)
            assert 'a value is required' in cli('comments', '--project', project, '--wait', ok=False)
            assert '401' in cli('comments', '--project', project, '--wait', '10s', auth=None, ok=False)
            edited = request(f'/api/projects/{project}/comments/2', 'PATCH', {'body': 'Publisher may edit'}, auth=admin)
            assert edited[0] == 200 and edited[1]['body'] == 'Publisher may edit' and edited[1]['edited_by'] == 'Publisher'
            assert cli('comments', 'delete', '2', '--project', project, '--reply', str(reply_id))['reply'] == reply_id
            assert all(r['id'] != reply_id for r in cli('comments', '--project', project)['comments'][0]['replies'])

            with sqlite3.connect(data / 'sss.db') as db:
                next_comment = db.execute('SELECT next_comment FROM projects WHERE id=?', [project]).fetchone()[0]
                assert next_comment == 4, "the deleted proxy-case comment kept its number"
                db.execute("INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES(?,99,1,'index.html','main','x','<main>x</main>',NULL,390,844,'untrusted viewer text','open',NULL,1,1)", [project])
                db.execute("INSERT INTO comment_replies(project,comment,id,kind,author,publisher,body,fixed_in,created_at,edited_at,edited_by) VALUES(?,99,1,'reply','x',0,'cascades',NULL,1,NULL,NULL)", [project])
            assert cli('config', '--project', project, '--comments', 'off')['comments'] is False
            assert request(f'/api/projects/{project}/comments', auth=admin)[0] == 200
            assert request(f'/s/{project}/_sss/comments.js')[0] == 404
            assert request(f'/s/{project}/_sss/comments')[0] == 404
            status, deleted, _ = request(f'/api/projects/{project}', method='DELETE', auth=admin)
            assert status == 200 and deleted['deleted'] == project
            with sqlite3.connect(data / 'sss.db') as db:
                assert db.execute('SELECT COUNT(*) FROM comments WHERE project=?', [project]).fetchone()[0] == 0
                assert db.execute('SELECT COUNT(*) FROM comment_replies WHERE project=?', [project]).fetchone()[0] == 0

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
            status, result, _ = request(f'/s/{limited}/_sss/comments', 'POST', sample_comment(), headers=alice)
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
    print('PASS: comment threads, shared editing, authorship, replies, resolution history, comments enablement, injection, viewer APIs, publisher CLI/API, validation, auth, limits, path reservation, and cleanup')
