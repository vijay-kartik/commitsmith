"""Serve a fake GitHub Releases page (install.sh) or website (install.ps1) for testing the install scripts in CI.

Usage: python install/test-server.py <dir> <version> [port]

<dir>/download/v<version>/ holds the assets. /latest redirects to /tag/v<version>,
like github.com/<repo>/releases/latest does.
"""
import http.server
import os
import sys

root, version = sys.argv[1], sys.argv[2]
port = int(sys.argv[3]) if len(sys.argv) > 3 else 8765
os.chdir(root)


class Handler(http.server.SimpleHTTPRequestHandler):
    # Not text, so the test covers `irm | iex` on a host that doesn't know the .ps1 type.
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".ps1": "application/octet-stream",
    }

    def do_HEAD(self):
        self.route(head=True)

    def do_GET(self):
        self.route(head=False)

    def route(self, head):
        if self.path == "/latest":
            self.send_response(302)
            self.send_header("Location", f"/tag/v{version}")
            self.end_headers()
        elif self.path.startswith("/tag/"):
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif head:
            super().do_HEAD()
        else:
            super().do_GET()


http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
