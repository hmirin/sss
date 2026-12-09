"""Exercise viewer submission and CLI cursor polling against a disposable server."""
from concurrent.futures import ThreadPoolExecutor
import json
import time


def exercise_events(cli, request, work, shared):
    reader, editor = 'viewer:palette', 'editor:palette'
    created = cli('new', '--events', 'on', '--basic_auth_view', reader,
                  '--basic_auth_write', editor)
    project = created['id']
    assert created['events'] is True
    site = work.parent / 'event-site'
    site.mkdir()
    (site / 'index.html').write_text('<html><head></head><body>Palette</body></html>')
    manifest = site / 'sss-events.json'
    manifest.write_text(json.dumps({'questions': {'palette': {'choices': ['indigo', 'pine']}}}))
    v1 = cli('sync', str(site), '--project', project, credential=editor)['version']
    root = f'/s/{project}/'
    target = f'{root}versions/{v1}/_sss/events'
    fixed = request(f'{root}versions/{v1}/', credential=reader)[1]
    assert b'name="sss-events-url"' in fixed and target.encode() in fixed
    assert request(root, credential=reader)[1] == fixed

    answer = {'client_id': 'button-click-1', 'question': 'palette', 'value': 'indigo'}
    def submit(data, at=target, auth=reader):
        return request(at, 'POST', data, credential=auth)[0]

    def events(*args, auth=editor, ok=True):
        return cli('events', '--project', project, *args, credential=auth, ok=ok)

    empty = {'events': [], 'next': 0}
    assert events() == empty
    assert submit(answer, auth=None) == 401
    assert submit(answer, auth=editor) == 401
    assert '401' in events('--wait', '10s', auth=reader, ok=False)
    assert submit({**answer, 'value': 'absent'}) == 400
    assert submit({**answer, 'question': 'absent'}) == 400
    assert submit({**answer, 'client_id': 'x' * 5000}) in (400, 413)

    # The old page keeps its old choices and its old response destination.
    manifest.write_text(json.dumps({'questions': {'palette': {'choices': ['gold']}}}))
    v2 = cli('sync', str(site), '--project', project, credential=editor)['version']
    target2 = f'{root}versions/{v2}/_sss/events'
    assert target2.encode() in request(root, credential=reader)[1]
    assert submit(answer, at=target2) == 400
    assert submit(answer) == submit(answer) == 204
    assert submit({**answer, 'value': 'pine'}) == 409

    first = events('--after', '0', '--wait', '30s')
    assert len(first['events']) == 1
    event = first['events'][0]
    assert (event['id'], event['version'], event['question'], event['value']) == (1, v1, 'palette', 'indigo')
    assert first['next'] == 1
    assert events('--after', '1', '--wait', '1s') == {'events': [], 'next': 1}

    # The CLI reads non-destructively while an independent viewer submits.
    with ThreadPoolExecutor(max_workers=1) as executor:
        waiting = executor.submit(events, '--after', '1', '--wait', '10s')
        time.sleep(.2)
        assert not waiting.done()
        assert submit({**answer, 'value': 'gold'}, at=target2) == 204
        batch = waiting.result(timeout=7)
    assert [e['id'] for e in batch['events']] == [2] and batch['next'] == 2
    assert events('--after', '1') == batch

    cli('config', '--project', project, '--events', 'off')
    assert submit(answer) == 404
    assert '404' in events(ok=False)
    cli('config', '--project', project, '--events', 'on')
    cli('close', '--project', project)
    assert submit(answer) == 404
    assert '404' in events(ok=False)
    cli('resume', '--project', project)
    assert events('--after', '1') == batch

    # Inherit on a server without admin auth still permits anonymous reads.
    cli('config', '--project', project, '--basic_auth_write', 'inherit')
    if shared:
        assert '401' in events(auth=None, ok=False)
    else:
        assert events('--after', '1', auth=None) == batch
    cli('delete', '--project', project)
