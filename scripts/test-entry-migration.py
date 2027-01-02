#!/usr/bin/env python3
"""Run inside an isolated Linux user/PID/network namespace. No installed kernel is used."""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import sysconfig
import tempfile
import time
from urllib.parse import urlencode
from zipfile import ZipFile

from fixture_env import fixture_env

ROOT = Path(__file__).resolve().parents[1]
from shipping_patch import shipping_patch, shipping_patches

VERSION, PAYLOAD = shipping_patch()
PREFIX = '/app/qwenpaw/web'

# Real wheel auth routes, patched auth middleware, base-path middleware and private listener.
# Only the rest of the large application lifespan/business routers are replaced.
CHILD = '''import sys, os, asyncio
from contextlib import asynccontextmanager
from fastapi import FastAPI, Request
import uvicorn
from qwenpaw.app import fnos_entry, auth
if os.environ.get('FIXTURE_DISABLED_NATIVE') == '1': os.environ['QWENPAW_AUTH_ENABLED']='false'
from types import SimpleNamespace
# The rest of the upstream config package is not part of this minimal kernel fixture.
auth._get_config_cached = lambda: (SimpleNamespace(security=SimpleNamespace(allow_no_auth_hosts=[])), [])
from qwenpaw.app.routers.auth import router
from qwenpaw.app.base_path import BasePathMiddleware
@asynccontextmanager
async def lifespan(app):
    async with fnos_entry.private_listener(app): yield
app=FastAPI(lifespan=lifespan)
app.include_router(router,prefix='/api')
@app.get('/api/version')
async def version(r:Request):
    result = {'version':os.environ['FIXTURE_VERSION']}
    if r.headers.get('x-fnos-readiness') == '1': result['fnos_core_ready'] = True
    return result
@app.get('/api/settings/language')
async def language(): return {'language':'en'}
@app.get('/api/fixture')
@app.get('/api/files/preview/fixture.txt')
async def fixture(r:Request): return {'user':r.state.user}
@app.api_route('/api/files/preview/报告 #1 100%.html', methods=['GET', 'HEAD'])
async def preview_fixture(r:Request):
    return FileResponse(Path(os.environ['FIXTURE_PROBE_MODE']).with_name('report.html'),
                        headers={'X-Fixture-Method': r.method})
@app.post('/crons/jobs')
async def create_cron_job(): return {'created':True}
from pathlib import Path
import runpy, stat
from fastapi import HTTPException
from fastapi.responses import FileResponse
from starlette.staticfiles import StaticFiles
from qwenpaw.app.console_static import ConsoleStaticFiles
from qwenpaw.app.base_path import ConsoleIndexResponse
console = Path(os.environ['FIXTURE_CONSOLE'])
_CONSOLE_STATIC_DIR = str(console)
_CONSOLE_INDEX = console/'index.html'
_BASE_PATH = '/app/qwenpaw/web'
PROJECT_NAME = 'isolated Console auth regression'
app.add_middleware(auth.AuthMiddleware)
helpers = runpy.run_path(os.environ['FIXTURE_STATIC_TEST'])
exec(helpers['compile_console_routes'](Path(auth.__file__).with_name('_app.py')), globals())
# Test-only transport faults around the real auth router; never patch credentials.
from starlette.responses import Response, StreamingResponse
@app.middleware('http')
async def probe_transport(request, call_next):
    mode = Path(os.environ['FIXTURE_PROBE_MODE']).read_text()
    if mode == 'verify-unavailable' and request.url.path.endswith('/api/auth/verify'):
        return Response('fixture verifier unavailable', status_code=503)
    if mode == 'preview-unavailable' and request.url.path.endswith('/api/auth/preview-session'):
        return Response('fixture preview unavailable', status_code=503)
    if request.url.path.endswith('/api/auth/status'):
        if mode == 'unavailable': return Response('fixture unavailable', status_code=503)
        if mode == 'slow': await asyncio.sleep(.5)
        response = await call_next(request)
        if mode == 'chunked':
            async def chunks():
                async for chunk in response.body_iterator:
                    yield chunk[:1]
                    yield chunk[1:]
            return StreamingResponse(chunks(), status_code=response.status_code, media_type='application/json')
        return response
    return await call_next(request)
uvicorn.run(app,host='127.0.0.1',port=int(sys.argv[sys.argv.index('--port')+1]),log_level='warning',access_log=False)
'''


def check_gateway_in_browser(req, gw, password, *, kernel, proxy, recovery=False, registration=False):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread
    from playwright.sync_api import expect, sync_playwright

    closing_console = False

    class Gateway(BaseHTTPRequestHandler):
        def forward(self):
            headers = {k: self.headers[k] for k in ('Host', 'Origin', 'Referer', 'Sec-Fetch-Site', 'Cookie', 'Authorization', 'X-CSRF-Token', 'Content-Type') if k in self.headers}
            body = self.rfile.read(int(self.headers.get('Content-Length', 0))) or None
            s, data, response_headers = req(None, self.command, self.path, body, {**headers, **gw})
            self.send_response(s)
            for k, v in response_headers.items():
                if k.lower() in ('content-type', 'set-cookie', 'location', 'cache-control'): self.send_header(k, v)
            self.send_header('Content-Length', str(len(data)))
            try:
                self.end_headers()
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                if not closing_console:
                    raise
        do_GET = do_POST = do_DELETE = forward
        def log_message(self, *args): pass

    with ThreadingHTTPServer(('127.0.0.1', 0), Gateway) as server, sync_playwright() as pw:
        thread = Thread(target=server.serve_forever, daemon=True); thread.start()
        page = None
        try:
            webkit = os.environ.get('QWENPAW_TEST_WEBKIT')
            browser = pw.webkit.launch(executable_path=webkit) if webkit else pw.chromium.launch(executable_path=os.environ.get('QWENPAW_TEST_CHROMIUM') or shutil.which('chromium'), args=['--no-sandbox'])
            page = browser.new_page(locale='zh-CN')
            entry = f'http://127.0.0.1:{server.server_port}{PREFIX}'
            if not recovery:
                language_requests = []
                page.on('request', lambda r: language_requests.append(r.method) if r.url.endswith('/api/settings/language') else None)
                assert page.goto(entry + '/').status == 200
                if registration:
                    expect(page.locator('h2')).to_have_text('创建账户')
                    expect(page.locator('button[type=submit]')).to_have_text(re.compile(r'注\s*册'))
                    assert page.evaluate("localStorage.getItem('language')") == 'zh'
                    page.evaluate("localStorage.setItem('language','en')")
                    assert page.goto(entry + '/login').status == 200
                    expect(page.locator('h2')).to_have_text('Create Account')
                    assert page.evaluate("localStorage.getItem('language')") == 'en'
                    assert not language_requests, language_requests
                    print('PASS: shipping registration defaults to Chinese and preserves explicit English')
                action = 'register' if registration else 'login'
                page.locator('input#username').fill('owner')
                page.locator('input#password').fill(password)
                with page.expect_response(lambda r: r.url.endswith('/api/auth/'+action) and r.request.method == 'POST') as auth:
                    page.locator('button[type=submit]').click()
                assert auth.value.status == 200, auth.value.status
                token = auth.value.json()['token']
                assert token
                expect(page.locator('main').first).to_be_visible(timeout=20000)
                assert page.evaluate("async () => (await fetch('/app/qwenpaw/web/api/fixture')).json()") == {'user':'owner'}
                closing_console = True
                page.context.close()
                page = browser.new_page(locale='zh-CN')
                closing_console = False
                with page.expect_response(lambda r: r.url.endswith('/api/auth/status')) as status:
                    assert page.goto(entry + '/').status == 200
                assert status.value.json().get('fnos_entry') is True
                expect(page.locator('main').first).to_be_visible(timeout=20000)
                expect(page.locator('input#username')).to_have_count(0)
                assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") is None
                assert page.evaluate("async () => (await fetch('/app/qwenpaw/web/api/fixture')).json()") == {'user':'owner'}
                print('PASS: fresh browser enters the Console directly after gateway '+action)
                closing_console = True
                if registration:
                    browser.close()
                    return token
                page.context.close()
                page = browser.new_page(locale='zh-CN')
                closing_console = False
            page.add_init_script('delete window.EventSource')
            page.goto(f'http://127.0.0.1:{server.server_port}/app/qwenpaw/#configuration')
            if not (page.locator('html').get_attribute('lang') or '').startswith('zh'):
                page.locator('#localeToggleBtn').click()
            expect(page.locator('#valPort')).to_have_text(str(kernel))
            expect(page.locator('#valWebProxyPort')).to_have_text(str(proxy))
            expect(page.locator('#webProxyPublic')).to_have_accessible_description(re.compile('内网.*HTTP.*HTTPS.*TLS 证书'))
            if not recovery and not webkit:
                page.context.grant_permissions(['clipboard-read', 'clipboard-write'], origin=f'http://127.0.0.1:{server.server_port}')
                page.locator('#aboutButton').click()
                faq = page.locator('#aboutDialog .faq')
                expect(faq.get_by_text('464279226', exact=True)).to_be_visible()
                faq.get_by_role('button', name='复制群号').click()
                expect(faq.get_by_role('status')).to_have_text('群号已复制')
                assert page.evaluate('navigator.clipboard.readText()') == '464279226'
                page.keyboard.press('Escape')
                print('PASS: FAQ copied just the QQ group number to the browser clipboard')
            if recovery:
                button = page.get_by_role('button', name='重置 QwenPaw 管理员密码')
                button.click()
                page.get_by_label('新密码', exact=True).fill(password)
                page.get_by_label('确认新密码').fill(password)
                with page.expect_response(lambda r: r.url.endswith('/api/kernel/admin-password') and r.request.method == 'POST') as response:
                    page.get_by_role('button', name='保存新密码').click()
                assert response.value.status == 200
                expect(page.locator('#toast')).to_contain_text('密码已重置')
            expect(page.locator('#entryLoginState')).to_contain_text('使用飞牛管理员会话')
            expect(page.get_by_role('button', name='迁移旧账号到入口登录')).to_have_count(0)
            assert page.evaluate("localStorage.getItem('qwenpaw_auth_token') === null")
            browser.close()
        except Exception:
            if page is not None:
                print('Admin page at failure:', page.url)
                print(page.locator('body').inner_text())
            raise
        finally:
            server.shutdown(); thread.join()
    print('PASS: packaged Vue admin password recovery' if recovery else 'PASS: packaged Vue gateway desktop binding')


def console_request_export():
    # Discover the real shipping request wrapper; fail if a rebuild changes its
    # shape instead of silently falling back to a plain fetch in the regression.
    matches = []
    for asset in (PAYLOAD/'payload/console/assets').glob('*.js'):
        code = asset.read_text()
        marker = code.find('Request failed:')
        if marker < 0 or 'Not authenticated' not in code:
            continue
        start = code.rfind('async function ', 0, marker)
        name = re.match(r'async function ([\w$]+)\(', code[start:]) if start >= 0 else None
        if name:
            exported = re.search(r'(?:[,{])' + re.escape(name[1]) + r' as ([\w$]+)(?:[,}])', code[code.rfind('export{'):])
            if exported:
                matches.append((PREFIX+'/assets/'+asset.name, exported[1]))
    assert len(matches) == 1, ('could not identify shipping request wrapper', matches)
    return matches[0]


def enter_native_web(kernel, proxy, password, probe_mode):
    from playwright.sync_api import expect, sync_playwright

    request_module, request_export = console_request_export()

    with sync_playwright() as pw:
        webkit = os.environ.get('QWENPAW_TEST_WEBKIT')
        browser = (pw.webkit.launch(executable_path=webkit) if webkit else
                   pw.chromium.launch(executable_path=os.environ.get('QWENPAW_TEST_CHROMIUM') or shutil.which('chromium'), args=['--no-sandbox']))
        context = browser.new_context()
        page = context.new_page()
        for origin in (f'http://127.0.0.1:{kernel}', f'http://192.0.2.10:{proxy}'):
            unauthorized = []
            def response_seen(response):
                if response.status == 401:
                    unauthorized.append(response.url)
            page.on('response', response_seen)
            entry_url = origin + (PREFIX + '/' if origin.endswith(f':{kernel}') else '/')
            assert page.goto(entry_url).status == 200
            expect(page.locator('input#username')).to_be_visible()
            assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") is None, 'new origin must require its own login'
            def login_form():
                page.locator('input#username').fill('owner')
                page.locator('input#password').fill(password)
                with page.expect_response(lambda r: r.url.endswith('/api/auth/login') and r.request.method == 'POST') as login:
                    page.locator('button[type=submit]').click()
                assert login.value.status == 200, login.value.status
                expect(page.locator('input#username')).to_have_count(0, timeout=20000)
                expect(page.locator('main').first).to_be_visible()
                page.wait_for_function("Boolean(localStorage.getItem('qwenpaw_auth_token'))")
            login_form()
            token = page.evaluate("localStorage.getItem('qwenpaw_auth_token')")
            assert token
            for route in ('/settings/channels', '/models', '/files'):
                for navigate in (lambda: page.goto(origin + PREFIX + route), page.reload):
                    with page.expect_response(lambda r: r.url.endswith('/api/auth/verify')) as verified:
                        response = navigate()
                    assert response.status == 200 and 'text/html' in response.headers.get('content-type', ''), (route,response.status)
                    assert verified.value.status == 200
                    assert verified.value.request.headers.get('authorization') == 'Bearer '+token
                    expect(page.locator('input#username')).to_have_count(0)
                    expect(page.locator('main').first).to_be_visible()
                    assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token, route
            if origin.endswith(f':{proxy}'):
                try:
                    for mode, expected in [('slow', 200), ('chunked', 200), ('unavailable', 503), ('normal', 200)]:
                        probe_mode.write_text(mode)
                        before_url = page.url
                        with page.expect_response(lambda r: r.url.endswith('/api/fixture')) as observed:
                            result = page.evaluate('''async ({module, exported}) => {
                                const api = await import(module);
                                try { return {body: await api[exported]('/fixture')}; }
                                catch (error) { return {status: error.status, message: error.message}; }
                            }''', {'module': request_module, 'exported': request_export})
                        response = observed.value
                        assert response.status == expected, (mode, response.status)
                        assert response.request.headers.get('authorization') == 'Bearer ' + token
                        if expected == 503:
                            assert result['status'] == 503, result
                            assert response.json()['code'] == 'web_proxy_auth_unavailable'
                            assert response.headers.get('retry-after') == '5'
                            assert 'no-store' in response.headers.get('cache-control', '')
                        else:
                            assert result['body'] == {'user': 'owner'}, result
                        assert page.url == before_url, ('service failure redirected Console', mode)
                        assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token, mode
                finally:
                    probe_mode.write_text('normal')
                # Resume the real Console initialization with the original session.
                with page.expect_response(lambda r: r.url.endswith('/api/auth/verify')) as verified:
                    assert page.reload().status == 200
                assert verified.value.status == 200
                assert verified.value.request.headers.get('authorization') == 'Bearer ' + token
                expect(page.locator('input#username')).to_have_count(0)
                assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token
                for mode, endpoint in [('verify-unavailable', '/api/auth/verify'), ('preview-unavailable', '/api/auth/preview-session')]:
                    try:
                        probe_mode.write_text(mode)
                        with page.expect_response(lambda r: r.url.endswith(endpoint) and r.status == 503):
                            assert page.reload().status == 200
                        retry = page.get_by_role('button', name=re.compile(r'重试|retry', re.I))
                        expect(retry).to_be_visible(timeout=20000)
                        expect(page.locator('input#username')).to_have_count(0)
                        assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token, mode
                    finally:
                        probe_mode.write_text('normal')
                    with page.expect_response(lambda r: r.url.endswith('/api/auth/verify')) as recovered:
                        retry.click()
                    assert recovered.value.status == 200
                    assert recovered.value.request.headers.get('authorization') == 'Bearer ' + token
                    expect(page.locator('main').first).to_be_visible(timeout=20000)
                    expect(page.locator('input#username')).to_have_count(0)
                    assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token
                print('PASS: shipping request wrapper preserves session through probe faults; verifier/preview 503 retry recovers without login')
            preview_url = origin + PREFIX + '/api/files/preview/fixture.txt'
            cookies = [c for c in context.cookies(preview_url) if c['name'] == 'qwenpaw_preview']
            assert len(cookies) == 1 and cookies[0]['httpOnly'] and cookies[0]['sameSite'] == 'Strict'
            assert cookies[0]['path'] == PREFIX + '/api/files/preview/'
            assert page.evaluate('''async url => {
                const response = await fetch(url);
                return response.status === 200 && (await response.json()).user === 'owner';
            }''', preview_url), 'preview must work without a URL token or Authorization header'
            if origin.endswith(f':{proxy}'):
                assert not cookies[0]['secure'], 'direct LAN HTTP preview must not require TLS'
                preview = page.evaluate('''async base => {
                    const url = base + '/api/files/preview/' + encodeURIComponent('报告 #1 100%.html');
                    const head = await fetch(url, {method:'HEAD'});
                    const part = await fetch(url, {headers:{Range:'bytes=0-5'}});
                    return [head.status, head.headers.get('x-fixture-method'), part.status, await part.text()];
                }''', origin + PREFIX)
                assert preview == [200, 'HEAD', 206, '<html>'], preview
                print('PASS: LAN HTTP preview of encoded filenames preserves HEAD and range with scoped cookie')
            assert not unauthorized, unauthorized
            # Exercise real token validation without a frontend interceptor hiding the response.
            assert page.request.get(origin + PREFIX + '/api/fixture', headers={'Authorization':'Bearer '+token}).status == 200
            assert page.request.get(origin + PREFIX + '/api/fixture').status == 401
            assert page.request.get(origin + PREFIX + '/api/fixture', headers={'Authorization':'Bearer invalid-fixture'}).status == 401
            assert not any('qwenpaw-proxy-' in c['name'] for c in context.cookies())
            page.remove_listener('response', response_seen)
            if origin.endswith(f':{proxy}'):
                # A second tab completes login while an old request is waiting for its 401.
                other = context.new_page()
                other.goto(origin + PREFIX + '/online.svg')
                cleanup = []
                def observe_cleanup(request):
                    if request.method == 'DELETE' and request.url.endswith('/api/hub/pawapps/sessions'):
                        cleanup.append(request.url)
                def late_rejection(route):
                    assert route.request.headers.get('authorization') == 'Bearer old-fixture'
                    other.evaluate("value => localStorage.setItem('qwenpaw_auth_token', value)", token)
                    route.continue_()
                before = page.url
                page.on('request', observe_cleanup)
                endpoint = origin + PREFIX + '/api/fixture?late=1'
                page.route(endpoint, late_rejection)
                try:
                    result = page.evaluate('''async ({module, exported}) => {
                        const api = await import(module);
                        localStorage.setItem('qwenpaw_auth_token', 'old-fixture');
                        try { await api[exported]('/fixture?late=1'); return 'unexpected success'; }
                        catch (error) { return error.message; }
                    }''', {'module': request_module, 'exported': request_export})
                    assert result == 'Not authenticated', result
                    assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") == token
                    assert page.url == before and not cleanup, (page.url, cleanup)
                    with page.expect_response(lambda r: r.url.endswith('/api/auth/verify')) as verified:
                        assert page.reload().status == 200
                    assert verified.value.status == 200 and not cleanup
                    assert verified.value.request.headers.get('authorization') == 'Bearer ' + token
                    expect(page.locator('main').first).to_be_visible()
                    print('PASS: late 401 after another tab replaces the token does not clear or redirect the new session')
                finally:
                    page.unroute(endpoint, late_rejection)
                    page.remove_listener('request', observe_cleanup)
                    other.close()
            # A rejected stored token must lead back to the real login form and recover.
            page.evaluate("localStorage.setItem('qwenpaw_auth_token','invalid-fixture')")
            assert page.goto(origin + PREFIX + '/settings/channels').status == 200
            expect(page.locator('input#username')).to_be_visible(timeout=20000)
            assert page.evaluate("localStorage.getItem('qwenpaw_auth_token')") is None
            login_form()
        context.close()
        browser.close()
    print('PASS: real Console login, settings/models/files deep-link reload, token preservation, origin isolation, invalid-token recovery and protected API checks')


def run(binary, wheel, panel):
    assert os.readlink('/proc/self/ns/net') != 'net:[4026531840]'
    assert Path('/proc/1/comm').read_text().strip() in ('python3', 'python'), 'requires isolated PID namespace with a reaper'
    if panel:
        # A non-loopback address exercises ordinary HTTP browser rules, not localhost exceptions.
        subprocess.run(['ip','addr','add','192.0.2.10/32','dev','lo'],check=True)
    meta=json.loads((PAYLOAD/'manifest.json').read_text())
    assert hashlib.sha256(wheel.read_bytes()).hexdigest()==meta['official_wheel_sha256']
    with tempfile.TemporaryDirectory(dir=ROOT/'build',prefix='em-') as tmp:
        root=Path(tmp)
        home,var,etc,share,dest=(root/p for p in ('home','var','etc','share','dest'))
        for d in (home,var,etc,share,dest): d.mkdir(mode=0o700)
        subprocess.run([sys.executable,'-m','venv','--without-pip',str(home/'venv')],check=True)
        lib=next((home/'venv'/'lib').glob('python*/site-packages')); pkg=lib/'qwenpaw'
        (lib/'fixture-deps.pth').write_text(sysconfig.get_path('purelib')+'\n')
        with ZipFile(wheel) as z:
            for member in z.namelist():
                if member.startswith('qwenpaw/') and not member.endswith('/'):
                    out=lib/member; out.parent.mkdir(parents=True,exist_ok=True); out.write_bytes(z.read(member))
            metadata, = (name for name in z.namelist() if name.endswith('.dist-info/METADATA'))
            (lib/metadata).parent.mkdir(); (lib/metadata).write_bytes(z.read(metadata))
        manifest_payload=json.loads((PAYLOAD/'manifest.json').read_text())
        for entry in manifest_payload['files']:
            rel=entry['path']
            if rel.startswith('console/'):
                continue
            target=pkg/rel
            target.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(PAYLOAD/'payload'/rel,target)
        for entry in manifest_payload.get('delete_files',[]):
            rel=entry['path']
            if not rel.startswith('console/'):
                (pkg/rel).unlink(missing_ok=True)
        (home/'venv/.qwenpaw-base-path-patch').write_text('fixture')
        (pkg/'__init__.py').touch(); (pkg/'__main__.py').write_text(CHILD)
        (dest/'www').mkdir()
        if panel: shutil.copyfile(panel, dest/'www/index.html')
        else: (dest/'www/index.html').write_text('<html>management fixture</html>')
        key=secrets.token_hex(32); tf=var/'supervisor-token'; tf.write_text(key); tf.chmod(0o600)
        (var/'service_port').write_text('0\n'); (var/'service_port_mode').write_text('auto:0\n')
        for name in ('service_port', 'service_port_mode'): (var/name).chmod(0o600)
        with contextlib.ExitStack() as stack:
            sockets=[stack.enter_context(socket.socket()) for _ in range(2)]
            for s in sockets: s.bind(('127.0.0.1',0))
            manage,proxy=[s.getsockname()[1] for s in sockets]
        kernel = 0
        (root/'report.html').write_bytes(b'<html>preview</html>')
        probe_mode = root/'probe-mode'
        probe_mode.write_text('normal')
        env=dict(fixture_env(),FIXTURE_PROBE_MODE=str(probe_mode),FIXTURE_VERSION=VERSION,FIXTURE_CONSOLE=str(PAYLOAD/'payload/console'),FIXTURE_STATIC_TEST=str(ROOT/'scripts/test-console-static.py'),TRIM_PKGHOME=str(home),TRIM_PKGVAR=str(var),TRIM_PKGETC=str(etc),TRIM_DATA_SHARE_PATHS=str(share),TRIM_APPDEST=str(dest),SUPERVISOR_PORT=str(manage),QWENPAW_WEB_PROXY_PORT=str(proxy),QWENPAW_WEB_PROXY_PUBLIC='1' if panel else '0',SUPERVISOR_AUTOSTART='1',QWENPAW_GATEWAY_SOCKET=str(var/'app.sock'),QWENPAW_DISABLE_KEYRING='true',QWENPAW_SECRET_DIR=str(root/'fixture-secrets'),PYTHONPATH=os.pathsep.join((str(lib),sysconfig.get_path('purelib'),os.environ.get('PYTHONPATH',''))),PYTHONDONTWRITEBYTECODE='1')
        fixture_uid=1000 if os.geteuid()==0 else os.geteuid()
        if os.geteuid()==0:
            for path in (root,*root.rglob('*')): os.lchown(path,fixture_uid,fixture_uid)
        def drop_fixture_privileges():
            os.setsid()
            if os.geteuid()==0:
                os.setgroups([]); os.setgid(fixture_uid); os.setuid(fixture_uid)
        def req(port,method,path,body=None,headers=None):
            c=http.client.HTTPConnection('127.0.0.1',port or 1,timeout=4)
            if not port:
                c.sock=socket.socket(socket.AF_UNIX); c.sock.settimeout(4); c.sock.connect(str(var/'app.sock'))
            try:
                c.request(method,path,body=body,headers=headers or {}); r=c.getresponse(); return r.status,r.read(),dict(r.getheaders())
            finally: c.close()
        def admin(path,data):
            return req(manage,'POST',path,json.dumps(data),{'x-supervisor-token':key,'Content-Type':'application/json'})[0]
        with (root/'supervisor.log').open('wb') as log:
            def start():
                return subprocess.Popen([str(binary),'serve'],env=env,cwd=root,stdout=log,stderr=log,preexec_fn=drop_fixture_privileges)
            def ready(p):
                nonlocal kernel
                for _ in range(100):
                    assert p.poll() is None, 'supervisor exited before kernel readiness'
                    try:
                        status, raw, _ = req(manage, 'GET', '/status', headers={'x-supervisor-token': key})
                        assert status == 200, status
                        snapshot = json.loads(raw)
                        if snapshot['running']:
                            actual = snapshot['port']
                            assert 1024 <= actual <= 65535 and actual not in (manage, proxy), actual
                            assert actual == int((var/'kernel_port_actual').read_text())
                            status, body, _ = req(actual, 'GET', PREFIX+'/api/version')
                            if status == 200 and json.loads(body)['version'] == VERSION:
                                kernel = actual
                                return
                    except OSError: pass
                    time.sleep(.1)
                raise RuntimeError('fixture kernel did not become ready on the reported port')
            p=start()
            try:
                ready(p)
                # Exercise the supervisor's /proc rediscovery after its two-second PID cache expires.
                time.sleep(2.1)
                status, raw_status, _ = req(manage,'GET','/status',headers={'x-supervisor-token':key})
                snapshot = json.loads(raw_status)
                assert status == 200 and snapshot['running'] is True, ('fixture not rediscovered', snapshot.get('pid'), req(kernel,'GET',PREFIX+'/api/version')[0])
                record=var/'entry-login-default.v1'
                legacy=var/'proxy-password-default.v1'
                switch='/web-proxy/use-native-login'
                assert admin('/web-proxy/password', {'password':'fixture-value'}) == 404 and not legacy.exists(), 'new installations must not create a shell password'
                assert admin(switch, {}) == 404
                expected = 503 if panel else 200
                assert req(proxy,'GET','/')[0] == expected and req(proxy,'GET','/api/auth/status')[0] == expected
                # The fixture disables the native loopback allowlist. Only the public
                # proxy is unavailable altogether before registration; local API auth still applies.
                api_status = req(proxy,'GET','/api/fixture')[0]
                assert api_status == (503 if panel else 401), api_status
                assert admin('/entry-login/migrate', {}) == 404 and not record.exists()
                reset = '/kernel/admin-password'
                assert admin(reset, {'password':'fixture'}) == 409
                native_password=secrets.token_urlsafe(32)
                gw={'x-trim-userid':'1000','x-trim-username':'nas-fixture','x-trim-isadmin':'true'}
                entry_headers = {**gw, 'Host':'nas.fixture', 'Origin':'http://nas.fixture', 'Referer':'http://nas.fixture/app/qwenpaw/', 'Content-Type':'application/json'}
                def gateway_auth(action, password, headers=entry_headers):
                    return req(None, 'POST', PREFIX+'/api/auth/'+action, json.dumps({'username':'owner','password':password}), headers)[:2]
                def check_binding():
                    assert record.exists(), 'gateway authentication did not bind the desktop entry'
                    assert json.loads(record.read_text()) == {'v':1,'instance':'default','owner':'owner'}
                    assert record.stat().st_mode & 0o777 == 0o600
                    code, raw, _ = req(None, 'GET', PREFIX+'/api/auth/status', headers=gw)
                    status = json.loads(raw)
                    assert code == 200 and status.get('fnos_entry') and status['enabled'] and status['has_users']
                    assert req(None, 'GET', PREFIX+'/api/fixture', headers=gw)[:2] == (200,b'{"user":"owner"}')
                    assert req(proxy, 'GET', PREFIX+'/api/fixture', headers=gw)[0] == 401
                    for extra in ({}, {'Authorization':'Bearer invalid-fixture'}):
                        code, _, headers = req(None, 'POST', PREFIX+'/api/auth/preview-session', headers={**entry_headers, **extra})
                        assert code == 401 and 'set-cookie' not in headers, code
                if panel:
                    old = check_gateway_in_browser(req, gw, native_password, kernel=kernel, proxy=proxy, registration=True)
                else:
                    s, b = gateway_auth('register', native_password)
                    assert s == 200, s
                    old = json.loads(b)['token']
                assert old
                check_binding()
                print('PASS: first registration links the desktop entry; standalone port still requires native login')
                # Simulate a previously registered installation with no desktop binding.
                record.unlink()
                for port in (None, proxy):
                    for scheme in ('http', 'https'):
                        headers = {**(gw if port is None else {}), 'Host':'nas.fixture',
                                   'Origin':scheme+'://nas.fixture', 'Referer':scheme+'://nas.fixture/',
                                   'Authorization':'Bearer '+old}
                        if port is None:
                            headers['X-Forwarded-Proto'] = scheme
                        status, _, response = req(port, 'POST', PREFIX+'/api/auth/preview-session', headers=headers)
                        assert status == 200, (port, scheme, status)
                        cookie = next(v for k,v in response.items() if k.lower() == 'set-cookie')
                        attrs = {part.strip().lower() for part in cookie.split(';')[1:]}
                        assert cookie.startswith('qwenpaw_preview=')
                        assert {'httponly', 'samesite=strict', 'path='+PREFIX+'/api/files/preview/'} <= attrs
                        assert ('secure' in attrs) == (scheme == 'https'), (port, scheme)
                print('PASS: gateway and TCP preview cookie scope and Secure for HTTP/HTTPS request context')
                old_account=root/'fixture-secrets/auth.json'
                def account_digest(): return hashlib.sha256(old_account.read_bytes()).digest()
                def login(port, value):
                    return req(port, 'POST', PREFIX+'/api/auth/login', json.dumps({'username':'owner','password':value}), {'Content-Type':'application/json'})[:2]
                def verify(port, token):
                    return req(port, 'GET', PREFIX+'/api/auth/verify', headers={'Authorization':'Bearer '+token})[0]
                def check_reset(previous, new, old_token):
                    assert verify(kernel, old_token) == 401
                    assert login(kernel, previous)[0] == 401
                    code, body = login(kernel, new)
                    assert code == 200 and json.loads(body)['username'] == 'owner'
                    assert old_account.stat().st_mode & 0o777 == 0o600
                    assert new.encode() not in old_account.read_bytes()
                    assert json.loads(old_account.read_text())['jwt_secret'].startswith('ENC:')
                    return json.loads(body)['token']
                replacement = secrets.token_urlsafe(24)
                assert admin(reset, {'password':replacement}) == 200 and not record.exists()
                old = check_reset(native_password, replacement, old)
                native_password = replacement
                before=account_digest()
                assert login(proxy, native_password)[0] == 200 and not record.exists()
                assert gateway_auth('login', native_password, {**entry_headers, 'x-trim-isadmin':'false'})[0] == 403
                assert gateway_auth('login', native_password, {**entry_headers, 'Origin':'https://other.fixture'})[0] == 403
                assert gateway_auth('login', 'invalid-fixture')[0] == 401 and not record.exists()
                assert req(None, 'GET', PREFIX+'/api/auth/verify', headers={**gw, 'Authorization':'Bearer '+old})[0] == 200
                assert not record.exists()
                try:
                    probe_mode.write_text('verify-unavailable')
                    code, result = gateway_auth('login', native_password)
                    assert code == 200 and json.loads(result)['token'] and not record.exists()
                finally:
                    probe_mode.write_text('normal')
                print('PASS: standalone login, rejected requests, read-only verification and failed owner proof cannot bind')
                native={'Authorization':'Bearer '+old}
                def check_native(port):
                    s, status_body, _ = req(port,'GET',PREFIX+'/api/auth/status')
                    assert s == 200, ('native status', 'proxy' if port==proxy else 'kernel', s, p.poll())
                    assert not json.loads(status_body).get('fnos_entry')
                    if port == kernel and VERSION != '2.3.0.post1':
                        assert req(port,'GET','/api/fixture',headers=native)[0] == 404, ('kernel unprefixed must 404', port)
                        paths_to_check = (PREFIX+'/api/fixture',)
                    else:
                        paths_to_check = ('/api/fixture', PREFIX+'/api/fixture')
                    for path in paths_to_check:
                        got_gw = req(port,'GET',path,headers=gw)[0]
                        assert got_gw==401, (port,path,'gw',got_gw)
                        got_nat = req(port,'GET',path,headers=native)[:2]
                        assert got_nat==(200,b'{"user":"owner"}'), (port,path,'native',got_nat)
                    status, body, _ = req(port,'POST',PREFIX+'/crons/jobs','{}',{'Content-Type':'application/json'})
                    assert status in (401,403) and b'"created":true' not in body.lower(), (port,status,body)
                s,_,hh=req(kernel,'GET',PREFIX); assert s in (302,303,307,308) and PREFIX+'/' in str(hh), (s,hh)
                s_unpref, _, root_headers = req(kernel, 'GET', '/')
                if VERSION == '2.3.0.post1':
                    assert s_unpref == 307 and root_headers.get('location') == PREFIX+'/', s_unpref
                else:
                    assert s_unpref == 404, s_unpref
                check_native(kernel); check_native(proxy)
                if panel:
                    management_headers = {'x-supervisor-token': key}
                    original_proxy = req(manage, 'GET', '/web-proxy/port', headers=management_headers)[:2]
                    try:
                        probe_mode.write_text('unavailable')
                        code, body, _ = req(manage, 'POST', '/web-proxy/port', json.dumps({'port': proxy, 'public': True}),
                                            {**management_headers, 'Content-Type': 'application/json'})
                        assert code == 503 and json.loads(body)['code'] == 'web_proxy_auth_unavailable', (code, body)
                        assert req(manage, 'GET', '/web-proxy/port', headers=management_headers)[:2] == original_proxy
                        # Turning public access off must remain possible during an outage.
                        assert admin('/web-proxy/port', {'port': proxy, 'public': False}) == 200
                    finally:
                        probe_mode.write_text('normal')
                    assert admin('/web-proxy/port', {'port': proxy, 'public': True}) == 200
                    assert req(manage, 'GET', '/web-proxy/port', headers=management_headers)[:2] == original_proxy
                    print('PASS: public configuration distinguishes unavailable auth, preserves settings and permits access reduction during outage')
                assert req(proxy,'GET','/')[0]==200
                import runpy
                pages = runpy.run_path(str(ROOT/'scripts/test-console-static.py'))['console_page_paths'](PAYLOAD/'payload/console')
                for route in ('/models/', '/files/', '/hub/admin/', '/apps/fixture/'):
                    status, _, headers = req(proxy, 'GET', PREFIX+route+'?source=bookmark')
                    assert status == 200 and 'text/html' in headers.get('content-type', ''), (route, status)
                for route in ('/unknown/', '/apps/fixture/private/', '/api/config/theme/'):
                    assert req(proxy, 'GET', PREFIX+route)[0] == 401, route
                assets = (PAYLOAD/'payload/console/assets').glob('*.js')
                asset = next(f for f in assets if re.search(r'-[a-zA-Z0-9_-]{8}\.js$', f.name) and '-' in f.stem[-8:])
                for method in ('GET', 'HEAD'):
                    status, _, headers = req(proxy, method, PREFIX+'/assets/'+asset.name)
                    assert status == 200 and 'immutable' in headers.get('cache-control', ''), (asset.name, method, status)
                print('PASS: HTTP proxy handles bookmarked pages with trailing slashes and caches prefixed Vite assets')
                for route in pages:
                    status, _, headers = req(proxy,'GET',PREFIX+route)
                    assert status == 200 and 'text/html' in headers.get('content-type',''), (route,status)
                for image in (PAYLOAD/'payload/console').iterdir():
                    if image.suffix in ('.png','.svg','.gif'):
                        assert req(proxy,'GET',PREFIX+'/'+image.name)[0] == 200, image.name
                print(f'PASS: native reverse proxy serves all {len(pages)} shipping Console pages and bundled images without Bearer')
                # Load a persisted verifier as on upgrade. The new supervisor must ignore it.
                p.terminate(); assert p.wait(timeout=25)==0
                password=secrets.token_hex(8); salt=secrets.token_bytes(16)
                legacy.write_text(json.dumps({'salt':list(salt),'hash':list(hashlib.pbkdf2_hmac('sha256',password.encode(),salt,600000))})); legacy.chmod(0o600)
                original_legacy=legacy.read_bytes()
                first_port = kernel
                with socket.socket() as occupied:
                    occupied.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                    occupied.bind(('127.0.0.1', first_port))
                    occupied.listen()
                    p=start(); ready(p)
                    assert kernel != first_port
                    check_native(proxy)
                    assert verify(proxy, old) == 200
                    status, body, _ = req(None, 'GET', PREFIX+'/api/version', headers=gw)
                    assert status == 200 and json.loads(body)['version'] == VERSION
                print(f'PASS: automatic kernel port {first_port} occupied on restart; Gateway and unchanged proxy {proxy} reach new port {kernel}')
                assert legacy.read_bytes()==original_legacy
                assert admin(switch,{}) == 404
                retired=req(proxy,'POST','/_qwenpaw_proxy/login',urlencode({'password':password}),{'Host':'proxy.test','Origin':'https://proxy.test','Content-Type':'application/x-www-form-urlencoded'})
                assert retired[0]==404 and not any(k.lower()=='set-cookie' for k in retired[2])
                h={'Cookie':'qwenpaw-proxy-default='+secrets.token_hex(32)}
                assert req(proxy,'GET',PREFIX+'/api/fixture',headers=h)[0]==401
                assert not record.exists()
                if panel:
                    check_gateway_in_browser(req, gw, native_password, kernel=kernel, proxy=proxy)
                else:
                    s, b = gateway_auth('login', native_password)
                    assert s == 200 and json.loads(b)['token']
                check_binding()
                check_native(kernel)
                assert req(None,'GET',PREFIX+'/api/fixture',headers={**gw,'x-trim-isadmin':'false'})[0]==403
                assert req(None,'GET',PREFIX+'/api/fixture',headers=gw)[:2]==(200,b'{"user":"owner"}')
                for route in ('/', '/chat'):
                    status, html, _ = req(None, 'GET', PREFIX + route, headers=gw)
                    assert status == 200 and html.count(b'<base href="/app/qwenpaw/web/">') == 1, (route, status)
                check_native(proxy)
                assert req(proxy,'GET',PREFIX+'/api/fixture',headers=h)[0]==401
                assert admin('/kernel/reset-auth',{})==404 and admin(reset,{})==400 and account_digest()==before
                snapshot=record.read_bytes(); record.write_text(json.dumps({'v':1,'instance':'default','owner':'another'}))
                assert admin(reset, {'password':'fixture'}) == 409 and account_digest()==before
                record.write_text('broken')
                assert admin(reset, {'password':'fixture'}) == 503 and account_digest()==before
                record.write_bytes(snapshot)
                legacy.write_bytes(b'broken legacy verifier')
                p.terminate(); assert p.wait(timeout=25)==0
                p=start(); ready(p); check_native(proxy)
                status_code, status_raw, _ = req(manage, 'GET', '/status', headers={'x-supervisor-token': key})
                assert status_code == 200 and json.loads(status_raw)['port'] == kernel, ('restart status port mismatch', status_code, kernel)
                assert (var/'service_port').read_text() == '0\n' and (var/'service_port_mode').read_text() == 'auto:0\n', 'auto preference must stay 0 after restart'
                assert int((var/'kernel_port_actual').read_text()) == kernel, ('runtime port record mismatch', kernel)
                assert legacy.read_bytes()==b'broken legacy verifier'
                legacy.write_bytes(original_legacy)
                assert req(proxy,'GET',PREFIX+'/api/fixture',headers=h)[0]==401
                assert req(None,'GET',PREFIX+'/api/fixture',headers=gw)[:2]==(200,b'{"user":"owner"}')
                replacement = secrets.token_urlsafe(30)
                assert req(None, 'POST', '/app/qwenpaw/api'+reset, json.dumps({'password':replacement}), {**gw,'Content-Type':'application/json'})[0] == 403
                assert account_digest() == before
                saved_account = old_account.read_bytes()
                old_account.write_bytes(b'{broken')
                assert admin(reset, {'password':replacement}) == 503 and old_account.read_bytes() == b'{broken'
                assert verify(kernel, old) == 401 and old_account.read_bytes() == b'{broken'
                assert login(kernel, replacement)[0] == 401 and old_account.read_bytes() == b'{broken'
                old_account.write_bytes(saved_account)
                if panel:
                    # Startup can cache an unknown auth status before the kernel is ready.
                    deadline = time.monotonic() + 7
                    while True:
                        code, raw, _ = req(manage, 'GET', '/status', headers=management_headers)
                        assert code == 200
                        auth_status = json.loads(raw)['authStatus']
                        if auth_status == 'protected':
                            break
                        assert auth_status == 'unknown' and time.monotonic() < deadline, auth_status
                        time.sleep(.2)
                    check_gateway_in_browser(req, gw, replacement, kernel=kernel, proxy=proxy, recovery=True)
                else: assert admin(reset, {'password':replacement}) == 200
                token = check_reset(native_password, replacement, old)
                assert verify(proxy, old) == 401 and verify(proxy, token) == 200
                assert record.read_bytes() == snapshot
                assert req(None,'GET',PREFIX+'/api/fixture',headers=gw)[:2]==(200,b'{"user":"owner"}')
                p.terminate(); assert p.wait(timeout=25)==0
                # Three rapid test restarts land inside the 120s production autostart window.
                (var/'autostart-attempts.json').unlink(missing_ok=True)
                p=start(); ready(p)
                assert verify(proxy, token) == 200 and verify(proxy, old) == 401
                assert login(proxy, replacement)[0] == 200
                if panel: enter_native_web(kernel, proxy, replacement, probe_mode)
                assert replacement.encode() not in (root/'supervisor.log').read_bytes()
                print('PASS: registered native account recovered before/after desktop binding; previous password and sessions rejected; binding, new login and encrypted store persist')
                print('PASS: native proxy rejects retired password login and proxy cookies before/after desktop binding; legacy files ignored after restart')
            except Exception:
                for log_path in root.rglob('*.log'):
                    print(f'--- {log_path} ---')
                    print(log_path.read_text(errors='replace'))
                raise
            finally:
                p.terminate(); p.wait(timeout=25)

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--wheel',type=Path,required=True)
    p.add_argument('--panel-html', type=Path, help='Exercise automatic desktop binding in Chromium or WebKit with the management HTML from the same FPK')
    p.add_argument('--version', choices=dict(shipping_patches()), default=VERSION)
    a=p.parse_args()
    VERSION, PAYLOAD = a.version, dict(shipping_patches())[a.version]
    run(a.binary.resolve(),a.wheel.resolve(),a.panel_html.resolve() if a.panel_html else None)
