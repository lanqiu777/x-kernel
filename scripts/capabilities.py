"""Consent, evidence and redaction checks against a real loopback server."""
import json
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from providers import KEY, setup
from studio_demo import Echo
from transport import frames


class Deployment(Echo):
    calls = []

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        protocol, _, path = self.path.lstrip('/').partition('/')
        self.calls.append((protocol, path, body))
        if protocol == 'denied':
            self.send_error(401, 'private-fixture-marker')
            return
        if protocol == 'rate':
            self.send_error(429, 'private-fixture-marker')
            return
        assert 'private-fixture-marker' not in json.dumps(body)
        assert 'web_search' not in json.dumps(body) and not body.get('store')
        assert len(body.get('messages', body.get('contents', body.get('input', [])))) <= 2
        if protocol == 'gemini':
            assert self.headers['x-goog-api-key'] == KEY and body['generationConfig']['maxOutputTokens'] == 128
        elif protocol == 'messages':
            assert self.headers['x-api-key'] == KEY and body['max_tokens'] == 128
        else:
            assert self.headers['Authorization'] == 'Bearer ' + KEY
            assert body.get('max_tokens', body.get('max_output_tokens', body.get('max_completion_tokens'))) == 128
        stream = body.get('stream', 'alt=sse' in path)
        data = frames(protocol, stream)
        if protocol == 'chat' and body['messages'][0]['role'] == 'developer':
            self.send_error(422, 'private-fixture-marker')
            return
        if protocol == 'chat' and not stream:
            answer = {'role': 'assistant', 'content': 'private-fixture-marker'}
            if 'response_format' in body:
                answer['content'] = '{"answer":"ok"}'
            if 'tools' in body:
                assert body['tools'][0]['function']['name'] == 'studio_probe'
                name = 'studio_probe' if 'reasoning_effort' not in body else 'wrong'
                answer['tool_calls'] = [{'id': 'id', 'function': {'name': name, 'arguments': '{"answer":"ok"}'}}]
            if 'thinking' in body:
                answer['reasoning_content'] = 'private-fixture-marker'
            data = json.dumps({'choices': [{'message': answer, 'finish_reason': 'stop'}]}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream' if stream else 'application/json')
        self.end_headers()
        self.wfile.write(data)


def main():
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Deployment) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        directory = Path(tmp) / 'data'
        url = f'http://127.0.0.1:{server.server_port}/'
        with setup(directory) as api:
            endpoint = '@providers/capabilities'
            draft = {'key': KEY, 'name': 'test', 'options': {'effort': 'high', 'max_tokens': 128},
                     'model': {'endpoint': url + 'chat', 'model': 'probe', 'tools': False,
                               'streaming': False, 'protocol': 'chat', 'reasoning': ['high']}}
            request = {'confirm': True, 'draft': draft}
            api.call(endpoint, request, 401, Authorization='')
            api.call(endpoint, request, 403, Origin='https://example.org')
            api.call(endpoint, {'draft': draft}, 400)
            api.call(endpoint, {**request, 'confirm': False}, 400)
            assert not Deployment.calls
            report = api.call(endpoint, request)
            assert report['requests'] == len(Deployment.calls) == 7
            assert report['max_tokens'] == 128
            assert api.call('@providers')['providers'] == [] and not api.call()['sessions']
            assert {c['feature']: c['evidence'] for c in report['checks']} == {
                'text': 'observed', 'tools': 'observed', 'streaming': 'observed',
                'json_schema': 'observed', 'developer': 'rejected', 'effort': 'accepted',
                'summary': 'skipped', 'reasoning_tools': 'unknown',
                'continuation': 'skipped', 'web_search': 'skipped',
            }
            id_path = '@providers/' + api.call('@providers', draft)['id']
            api.call(id_path + '/capabilities', request, 400)
            api.call(id_path + '/capabilities', {'confirm': True})
            saved = api.call('@providers')['providers'][0]
            assert not saved['model']['tools'] and not saved['model']['streaming']
            api.call(id_path + '/key', {'key': ''})
            api.call(id_path + '/capabilities', {'confirm': True}, 409)
            draft['model']['provider'] = 'deepseek'
            rows = api.call(endpoint, request)['checks']
            assert next(c for c in rows if c['feature'] == 'summary')['evidence'] == 'observed'
            for protocol in ['messages', 'gemini', 'responses']:
                draft['model'] = {'endpoint': url + protocol + '/{model}:{method}', 'protocol': protocol,
                                  'model': 'probe', 'reasoning': ['high']}
                if protocol == 'responses':
                    draft['model'].update(web_search=True, continuation=True)
                    draft['options']['search'] = True
                report = api.call(endpoint, request)
                checks = {c['feature']: c for c in report['checks']}
                assert checks['text']['evidence'] == checks['streaming']['evidence'] == 'observed'
                assert checks['tools']['evidence'] == 'unknown'
                assert checks['developer']['reason'] == 'wire'
            for path, error in [('denied', 'authentication'), ('rate', 'rate_limit')]:
                draft['model']['endpoint'] = url + path
                before = len(Deployment.calls)
                report = api.call(endpoint, request)
                assert len(Deployment.calls) - before == report['requests'] == 1
                assert report['checks'][0]['reason'] == error
                assert all(c['evidence'] == 'skipped' for c in report['checks'][1:])
        server.shutdown()
    print('PASS: explicit capability discovery, matrix evidence, isolation, stop conditions and all wires')


if __name__ == '__main__':
    main()
