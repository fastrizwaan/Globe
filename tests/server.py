#!/usr/bin/env python3
"""Serves the test site, and prints what its pages report. usage: server.py <port>"""
import functools, http.server, io, os, sys, time, urllib.parse, zipfile
class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith('http://'): # as a proxy, this answers for every site
            _, _, host, path = self.path.split('/', 3); print('page: proxied', host, flush=True); self.path = '/' + path
        path, _, query = self.path.partition('?')
        if path == '/log': print('page:', urllib.parse.unquote(query), flush=True); return self.reply(b'')
        if path == '/agent': return self.reply(self.headers.get('User-Agent', '').encode())
        if path == '/file.bin': return self.reply(b'x' * 3_000_000, 'application/octet-stream')
        if path == '/slow.bin': # takes half a minute
            self.send_response(200); self.send_header('Content-Type', 'application/octet-stream'); self.send_header('Content-Length', '3000000'); self.end_headers()
            try:
                for _ in range(300): self.wfile.write(b'x' * 10_000); time.sleep(.1)
            except OSError: pass
            return
        if path == '/auth':
            if self.headers.get('Authorization') != 'Basic dXNlcjpwYXNz':
                return self.reply(b'denied', code=401, extra={'WWW-Authenticate': 'Basic realm="test"'})
            print('page: signed in', flush=True); return self.reply(b'<title>Signed In</title>signed in', 'text/html')
        if path == '/look.xpi': # a theme for Firefox
            packed, folder = io.BytesIO(), os.path.join(os.path.dirname(site), 'look')
            with zipfile.ZipFile(packed, 'w', zipfile.ZIP_DEFLATED) as archive:
                for name in ('manifest.json', 'hills.png', '_locales/en/messages.json'): archive.write(os.path.join(folder, name), name)
            return self.reply(packed.getvalue(), 'application/x-xpinstall')
        if path == '/moved': return self.reply(b'', code=302, extra={'Location': '/second.html'})
        super().do_GET()
    def reply(self, body, kind='text/plain', code=200, extra={}):
        self.send_response(code)
        for k, v in {'Content-Type': kind, 'Content-Length': str(len(body)), **extra}.items(): self.send_header(k, v)
        self.end_headers(); self.wfile.write(body)
    def log_message(self, *a): pass
site = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'site')
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), functools.partial(Handler, directory=site)).serve_forever()
