"""Disposable acceptance coverage for new-project viewing defaults."""
import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def exercise_default_view(binary):
    with tempfile.TemporaryDirectory(prefix='sss-default-view-') as tmp:
        root = Path(tmp)
        public = root / 'public'
        public.mkdir()
        (public / 'index.html').write_text('default-view-content')
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        env = {k: v for k, v in os.environ.items() if not k.startswith('SSS_')}
        env.update(HOME=str(root), SSS_UPSTREAM=origin)
        env.update(SSS_UPDATE_CHECK='off', SSS_NO_UPDATE_NOTICE='1')
        admin = 'admin:disposable-secret'
        publisher = 'publisher:server-write'
        second = 'second:pass,with:punctuation'
        viewer = 'viewer:server-view'
        editor = 'editor:project-write'
        reader = 'reader:disposable-view-secret'
        server = None

        def request(path, auth=None, method='GET', body=None):
            headers = {}
            if auth:
                headers['Authorization'] = 'Basic ' + base64.b64encode(auth.encode()).decode()
            if body is not None:
                headers['Content-Type'] = 'application/json'
            try:
                response = urlopen(Request(origin + path, headers=headers, method=method,
                    data=None if body is None else json.dumps(body).encode()), timeout=5)
            except HTTPError as error:
                response = error
            with response:
                return response.status, response.read(), response.headers

        def cli(*args, auth=admin, ok=True):
            cli_env = dict(env)
            if auth is not None:
                cli_env['SSS_BASIC_AUTH'] = auth
            result = subprocess.run([binary, *args], env=cli_env, capture_output=True,
                                    text=True, timeout=20)
            assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
            return json.loads(result.stdout) if result.stdout else result.stderr

        def start(*args, default_env=None, writers=(publisher,)):
            nonlocal server
            server_env = dict(env, SSS_BASIC_AUTH=admin, SSS_BASIC_AUTH_WRITE=json.dumps(writers), SSS_BASIC_AUTH_VIEW=viewer)
            if default_env is not None:
                server_env['SSS_DEFAULT_VIEW_AUTH'] = default_env
            server = subprocess.Popen([binary, 'serve', '--port', str(port), '--data-dir',
                str(root / 'data'), *args], env=server_env, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                assert server.poll() is None, 'server exited before becoming ready'
                try:
                    if request('/health')[0] == 200:
                        return
                except OSError:
                    pass
                time.sleep(.05)
            raise AssertionError('server did not become ready')

        def stop():
            if server and server.poll() is None:
                server.terminate()
                server.wait(timeout=10)

        def publish(*args):
            project = cli('new', *args)['id']
            cli('sync', str(public), '--project', project)
            return project

        def info(project):
            return cli('info', '--project', project)['auth']

        def status():
            return cli('doctor')['checks']['server_admin_access']['response']['default_view_auth']

        try:
            for key in ('SSS_BASIC_AUTH_WRITE', 'SSS_BASIC_AUTH_VIEW'):
                result = subprocess.run([binary, 'serve', '--data-dir', str(root / 'invalid')],
                    env={**env, key: publisher}, capture_output=True, text=True, timeout=10)
                assert result.returncode != 0 and 'require SSS_BASIC_AUTH' in result.stderr
                assert publisher not in result.stderr
            for invalid in (publisher, '{}', '["bad"]', json.dumps([publisher, 'publisher:other']),
                            json.dumps([publisher, '']), json.dumps([admin]), json.dumps([viewer])):
                result = subprocess.run([binary, 'serve', '--data-dir', str(root / 'invalid')],
                    env=dict(env, SSS_BASIC_AUTH=admin, SSS_BASIC_AUTH_VIEW=viewer,
                             SSS_BASIC_AUTH_WRITE=invalid), capture_output=True, text=True, timeout=10)
                assert result.returncode != 0 and 'SSS_BASIC_AUTH_WRITE' in result.stderr
                assert all(secret not in result.stderr for secret in (publisher, admin, viewer))
            start(writers=(publisher, second))
            shared = cli('new', '--comments', 'on', auth=second)['id']
            cli('sync', str(public), '--project', shared, auth=publisher)
            cli('list', auth='second:server-write', ok=False)
            cli('delete', '--project', shared, auth=second, ok=False)
            stop()
            start()
            cli('list', auth=second, ok=False)
            cli('info', '--project', shared, auth=publisher)
            comments = f'/api/projects/{shared}/comments'
            page = f'/s/{shared}/'
            assert request(comments, publisher)[0] == 200
            assert request(page, publisher)[0] == 200
            stop()
            start('--basic_auth_write', '[]')
            for former in (publisher, second):
                assert request('/api/projects', former)[0] == 401
                assert request(page, former)[0] == 401
                assert request(comments, former)[0] == 401
                assert request(comments + '/1/replies', former, 'POST', {'body': 'reply'})[0] == 401
            assert request(page, viewer)[0] == 200
            cli('delete', '--project', shared)
            stop()
            start()
            assert status() == 'inherit'
            created = cli('new', '--name', 'server', '--comments', 'on', auth=publisher)['id']
            cli('list', auth=publisher)
            cli('doctor', auth=publisher, ok=False)
            cli('sync', str(public), '--project', created, auth=publisher)
            assert request(f'/s/{created}/', viewer)[0] == 200
            project = publish('--basic_auth_write', editor, '--basic_auth_view', reader)
            path = f'/api/projects/{project}'
            (public / 'second.txt').write_text('second version')
            cli('sync', str(public), '--project', project, auth=editor)
            cli('delete', 'second.txt', '--project', project, auth=publisher)
            (public / 'second.txt').unlink()
            assert request(f'/s/{project}/second.txt', reader)[0] == 404
            assert request(f'/s/{project}/versions/2/second.txt', reader)[0] == 200
            for actor in (viewer, reader, editor):
                assert request('/api/projects', actor)[0] == 401
                assert request('/api/projects', actor, 'POST', {})[0] == 401
            assert request(f'/s/{project}/', viewer)[0] == 401
            assert request(f'/api/projects/{created}', editor)[0] == 401
            assert request(path + '/close', reader, 'POST')[0] == 401
            assert request(path, reader, 'PATCH', {'comments': True})[0] == 401
            assert request(f'/api/projects/{created}', viewer)[0] == 401
            for actor in (editor, publisher):
                assert request(f'/s/{project}/', actor)[0] == 200
                assert request(f'/s/{project}/versions/1/', actor)[0] == 200
                cli('config', '--project', project, '--name', 'allowed', '--events', 'on', auth=actor)
                for policy in ({'expires_in':'none'}, {'on_expire':'delete'}, {'max_storage':'1GiB'},
                               {'auth': {'write': {'mode':'none'}}}, {'auth': {'view': {'mode':'none'}}}):
                    assert request(path, actor, 'PATCH', dict(policy, name='denied'))[0] == 401
                    assert request('/api/projects', actor, 'POST', policy)[0] == 401
                assert cli('info', '--project', project, auth=actor)['name'] == 'allowed'
                assert request(path, actor, 'DELETE')[0] == 401
                assert request(path + '/versions/1', actor, 'DELETE')[0] == 401
                cli('close', '--project', project, auth=actor)
                cli('list', '--closed', auth=publisher)
                assert request(path, actor, 'DELETE')[0] == 401
                assert request(path + '/resume', reader, 'POST')[0] == 401
                cli('resume', '--project', project, '--expires-in', 'none', auth=actor, ok=False)
                assert request(f'/s/{project}/', actor)[0] == 404
                assert cli('resume', '--project', project, auth=actor)['changed']
            cli('delete-version', '1', '--project', project)
            cli('delete', '--project', project)
            retained = cli('new', '--on-expire', 'retain', '--expires-in', '1s',
                           '--basic_auth_write', editor)['id']
            time.sleep(1.1)
            assert request(f'/api/projects/{retained}', admin)[0] == 404
            assert request(f'/api/projects/{retained}/resume', reader, 'POST')[0] == 401
            assert cli('resume', '--project', retained, auth=editor)['changed']
            protected = publish('--basic_auth_write', 'none', '--basic_auth_view', reader)
            assert request(f'/s/{protected}/')[0] == 401
            inherited = publish()
            explicit_none = publish('--basic_auth_view', 'none')
            assert request(f'/s/{inherited}/')[0] == 401
            assert request(f'/s/{explicit_none}/')[0] == 200
            stop()

            start(default_env='none')
            assert status() == 'none'
            assert request(f'/s/{inherited}/')[0] == 401
            assert request(f'/s/{explicit_none}/')[0] == 200
            public_project = publish()
            assert info(public_project)['view']['mode'] == 'none'
            assert info(public_project)['write']['mode'] == 'inherit'
            assert request(f'/s/{public_project}/')[0] == 200
            assert request(f'/s/{public_project}/versions/1/')[0] == 200
            private_project = publish('--basic_auth_view', 'inherit')
            assert request(f'/s/{private_project}/')[0] == 401
            basic_project = publish('--basic_auth_view', reader)
            assert request(f'/s/{basic_project}/')[0] == 401
            assert request(f'/s/{basic_project}/', 'reader:wrong')[0] == 401
            code, body, headers = request(f'/s/{basic_project}/', reader)
            assert code == 200 and body == b'default-view-content'
            assert 'Basic' in request(f'/s/{basic_project}/')[2]['WWW-Authenticate']
            assert request(f'/s/{basic_project}/versions/1/index.html', reader)[0] == 200
            code, body, _ = request('/api/projects', admin, 'POST',
                {'auth': {'write': {'mode': 'inherit'}}})
            assert code == 200
            write_only = json.loads(body)['id']
            assert info(write_only)['view']['mode'] == 'none'
            assert info(write_only)['write']['mode'] == 'inherit'
            for auth in (None, reader):
                assert request('/api/projects', auth)[0] == 401
                assert request('/api/projects', auth, 'POST', {})[0] == 401
                for project in (public_project, basic_project):
                    assert request(f'/api/projects/{project}/manifest', auth)[0] == 401
                    assert request(f'/api/projects/{project}', auth, 'PATCH', {'name': 'denied'})[0] == 401
                    assert request(f'/api/projects/{project}', auth, 'DELETE')[0] == 401
                    cli('sync', str(public), '--project', project, auth=auth, ok=False)
            cli('sync', str(public), '--project', public_project)
            stop()

            start('--default-view-auth', 'inherit', default_env='none')
            assert status() == 'inherit'
            assert request(f'/s/{public_project}/')[0] == 200
            assert request(f'/s/{basic_project}/', reader)[0] == 200
            assert info(public_project)['write']['mode'] == 'inherit'
            new_inherited = publish()
            assert request(f'/s/{new_inherited}/')[0] == 401
            stop()
            for args, invalid_env in ((['--default-view-auth', 'basic'], None), ([], 'basic')):
                error_env = dict(env)
                if invalid_env is not None:
                    error_env['SSS_DEFAULT_VIEW_AUTH'] = invalid_env
                result = subprocess.run([binary, 'serve', *args], env=error_env,
                    capture_output=True, text=True, timeout=10)
                assert result.returncode != 0 and 'invalid value' in result.stderr, result.stderr
        finally:
            stop()
    print('PASS: four access levels, policy overrides, close/resume, deletion, persisted view defaults')
