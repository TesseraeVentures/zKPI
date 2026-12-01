#!/usr/bin/env python3
"""The front of the zKPI site on this machine, for run-zkpi-demo.sh: the pages as
deploy/zkpi/site.sh puts them together, the page's data, the quote service behind /api/, the
perps relayer behind /perps/api/ and the vaults' service behind /vaults/api/, on one address
as nginx puts them on a host. It sends the headers the host's nginx sends, from the same
file, so the pages are tried under the content security policy they will be served with.

    demo-front-zkpi.py --site DIR --data DIR --headers ../deploy/zkpi/nginx/whether-zkpi-headers.conf \\
        --rfq 127.0.0.1:3197 --relayer 127.0.0.1:3196 --vaults 127.0.0.1:3199 --listen 127.0.0.1:3198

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
MAX_BODY = 8 * 1024
DOWN = b'{"error": "offline", "message": "The test\'s service is not running."}'


def headers_of(path: Path) -> list[tuple[str, str]]:
    """The `add_header NAME "VALUE" always;` lines of the host's header file."""
    found = re.findall(r'^\s*add_header\s+(\S+)\s+"((?:[^"\\]|\\.)*)"\s+always;', path.read_text(), re.M)
    if not found:
        raise SystemExit(f"{path} names no header")
    return [(name, value.replace('\\"', '"')) for name, value in found]


def route(path: str) -> str:
    """Which of the five a request is for: the quote service, the relayer, the vaults'
    service, the data or a page."""
    if path.startswith("/api/"):
        return "rfq"
    if path.startswith("/perps/api/"):
        return "relayer"
    if path.startswith("/vaults/api/"):
        return "vaults"
    if path.startswith("/data/"):
        return "data"
    return "site"


class Front(BaseHTTPRequestHandler):
    site: Path
    data: Path
    services: dict[str, tuple[str, int]]
    usual: list[tuple[str, str]]
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args) -> None:  # noqa: A002 - the base class's name
        return

    def answer(self, status: int, content_type: str, body: bytes) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        for name, value in self.usual:
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def forward(self, service: str, body: bytes | None) -> None:
        connection = http.client.HTTPConnection(*self.services[service], timeout=30)
        try:
            sent = {"Content-Type": "application/json"} if body is not None else {}
            connection.request(self.command, self.path, body=body, headers=sent)
            response = connection.getresponse()
            self.answer(response.status, response.getheader("Content-Type", "application/json"),
                        response.read())
        except OSError:
            self.answer(503, "application/json", DOWN)
        finally:
            connection.close()

    def file(self, folder: Path, path: str) -> None:
        if path.endswith("/"):
            path += "index.html"
        target = (folder / path.lstrip("/")).resolve()
        hidden = any(part.startswith(".") for part in Path(path).parts)
        if (hidden or folder not in target.parents or not target.is_file()
                or target.suffix not in TYPES):
            self.answer(404, "text/plain; charset=utf-8", b"There is nothing at this address.\n")
            return
        self.answer(200, TYPES[target.suffix], target.read_bytes())

    def do_GET(self) -> None:  # noqa: N802 - the base class's name
        path = self.path.split("?", 1)[0]
        to = route(path)
        if to in self.services:
            self.forward(to, None)
        elif to == "data":
            self.file(self.data, path[len("/data"):])
        elif path in ("/perps", "/options", "/strategies", "/portfolio"):
            self.send_response(308)
            self.send_header("Location", f"{path}/")
            self.send_header("Content-Length", "0")
            self.end_headers()
        else:
            self.file(self.site, path)

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        if length > MAX_BODY:
            # The body is not read, so the connection cannot be used again.
            self.close_connection = True
            self.answer(413, "text/plain; charset=utf-8", b"Too large.\n")
            return
        body = self.rfile.read(length)
        to = route(self.path.split("?", 1)[0])
        if to not in self.services:
            self.answer(405, "text/plain; charset=utf-8", b"Not here.\n")
            return
        self.forward(to, body)


def address(text: str) -> tuple[str, int]:
    host, port = text.rsplit(":", 1)
    return host, int(port)


def build(site: Path, data: Path, headers: Path, rfq: str, relayer: str, vaults: str,
          listen: str) -> ThreadingHTTPServer:
    """The front, ready to serve. `rfq`, `relayer`, `vaults` and `listen` are HOST:PORT."""
    here, at = address(listen)
    if here not in ("127.0.0.1", "localhost"):
        raise SystemExit("this front is for this machine only: listen on 127.0.0.1")

    class Served(Front):
        pass

    Served.site = site.resolve()
    Served.data = data.resolve()
    Served.services = {"rfq": address(rfq), "relayer": address(relayer), "vaults": address(vaults)}
    Served.usual = headers_of(headers)
    return ThreadingHTTPServer((here, at), Served)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, type=Path, help="the pages, as deploy/zkpi/site.sh made them")
    parser.add_argument("--data", required=True, type=Path, help="what `python -m zkpi publish` wrote")
    parser.add_argument("--headers", required=True, type=Path, help="the host's header file")
    parser.add_argument("--rfq", required=True, help="where kpi-rfq listens: HOST:PORT")
    parser.add_argument("--relayer", required=True, help="where perps-relayer listens: HOST:PORT")
    parser.add_argument("--vaults", required=True, help="where vaults-api listens: HOST:PORT")
    parser.add_argument("--listen", required=True, help="where this listens: HOST:PORT")
    args = parser.parse_args()
    server = build(args.site, args.data, args.headers, args.rfq, args.relayer, args.vaults, args.listen)
    print(f"the zKPI site is at http://{args.listen}/", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
