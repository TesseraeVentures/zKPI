#!/usr/bin/env python3
"""The front of the ring's screen on this machine, for run-demo.sh: the page's own files from
site/, and the ring service behind /devnet/api/ and /devnet/wallet/, on one address as nginx
puts them on a host. It sends the headers the host's nginx sends, from the same files, so the
page is tried under the content security policy it will be served with.

    demo-front.py --site ../site --nginx ../deploy/nginx --venue 127.0.0.1:3192 --listen 127.0.0.1:3190

Standard library only. It is for a localnet on this machine and is not what a host runs.
"""

from __future__ import annotations

import argparse
import http.client
import re
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

TYPES = {
    ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8",
    ".css": "text/css; charset=utf-8", ".json": "application/json", ".svg": "image/svg+xml",
    ".woff2": "font/woff2", ".txt": "text/plain; charset=utf-8",
}
# What the ring service is asked for, as deploy's nginx snippet for the venue routes it.
VENUE = ("/devnet/api/", "/devnet/wallet/")
MAX_BODY = 300 * 1024


def headers_of(path: Path) -> list[tuple[str, str]]:
    """The `add_header NAME "VALUE" always;` lines of one of the host's header files."""
    found = re.findall(r'^\s*add_header\s+(\S+)\s+"((?:[^"\\]|\\.)*)"\s+always;', path.read_text(), re.M)
    if not found:
        raise SystemExit(f"{path} names no header")
    return [(name, value.replace('\\"', '"')) for name, value in found]


class Front(BaseHTTPRequestHandler):
    site: Path
    venue: tuple[str, int]
    usual: list[tuple[str, str]]
    devnet: list[tuple[str, str]]
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args) -> None:  # noqa: A002 - the base class's name
        return

    def answer(self, status: int, content_type: str, body: bytes, headers: list[tuple[str, str]]) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def forward(self, body: bytes | None) -> None:
        connection = http.client.HTTPConnection(*self.venue, timeout=120)
        try:
            sent = {"Content-Type": "application/json"} if body is not None else {}
            connection.request(self.command, self.path, body=body, headers=sent)
            response = connection.getresponse()
            self.answer(response.status, response.getheader("Content-Type", "application/json"),
                        response.read(), self.usual)
        except OSError as error:
            self.answer(502, "application/json",
                        b'{"error": "unavailable", "message": "The ring service did not answer."}', self.usual)
            print(f"front: the ring service did not answer: {error}")
        finally:
            connection.close()

    def file(self) -> None:
        path = self.path.split("?", 1)[0]
        headers = self.devnet if path == "/devnet/" else self.usual
        if path.endswith("/"):
            path += "index.html"
        target = (self.site / path.lstrip("/")).resolve()
        if self.site not in target.parents or not target.is_file() or target.suffix not in TYPES:
            self.answer(404, "text/plain; charset=utf-8", b"There is nothing at this address.\n", self.usual)
            return
        self.answer(200, TYPES[target.suffix], target.read_bytes(), headers)

    def do_GET(self) -> None:  # noqa: N802 - the base class's name
        if self.path.startswith(VENUE):
            self.forward(None)
        else:
            self.file()

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        if length > MAX_BODY:
            # The body is not read, so the connection cannot be used again.
            self.close_connection = True
            self.answer(413, "text/plain; charset=utf-8", b"Too large.\n", self.usual)
            return
        body = self.rfile.read(length)
        if not self.path.startswith("/devnet/api/"):
            self.answer(405, "text/plain; charset=utf-8", b"Not here.\n", self.usual)
            return
        self.forward(body)


def build(site: Path, nginx: Path, venue: str, listen: str) -> ThreadingHTTPServer:
    """The front, ready to serve: `venue` and `listen` are HOST:PORT."""
    host, port = venue.rsplit(":", 1)
    here, at = listen.rsplit(":", 1)
    if here not in ("127.0.0.1", "localhost"):
        raise SystemExit("this front is for this machine only: listen on 127.0.0.1")

    class Served(Front):
        pass

    Served.site = site.resolve()
    Served.venue = (host, int(port))
    Served.usual = headers_of(nginx / "whether-weather-headers.conf")
    Served.devnet = headers_of(nginx / "whether-weather-headers-devnet.conf")
    return ThreadingHTTPServer((here, int(at)), Served)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, help="the page's folder: site/")
    parser.add_argument("--nginx", required=True, help="the host's nginx files: deploy/nginx/")
    parser.add_argument("--venue", required=True, help="where the ring service listens: HOST:PORT")
    parser.add_argument("--listen", required=True, help="where this listens: HOST:PORT")
    args = parser.parse_args()
    server = build(Path(args.site), Path(args.nginx), args.venue, args.listen)
    print(f"the screen is at http://{args.listen}/devnet/", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
