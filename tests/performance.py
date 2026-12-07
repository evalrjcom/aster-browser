"""Measure first document paint and peak browser RSS on a repeatable Linux fixture."""

import argparse
import contextlib
import http.server
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import threading
import time

from gui_smoke import click, wait_for_window, xdotool


LARGE = ("<title>Aster benchmark large</title>" +
         ("<p>" + "Sample text for a public cached page. " * 24 + "</p>") * 1500).encode()
SMALL = b"<title>Aster benchmark small</title><p>Small document.</p>"


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/large":
            self.server.large_requests += 1
            body = LARGE
        elif self.path == "/small":
            body = SMALL
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "public, max-age=60")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(body)

    def log_message(self, *_):
        pass


def load(window, address, expected):
    click(window, 440, 24)
    xdotool("key", "ctrl+a")
    xdotool("type", address)
    xdotool("key", "Return")
    wait_for_window(expected)


def sample(binary, cycles):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryFile() as stderr:
        server.large_requests = 0
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        origin = f"http://127.0.0.1:{server.server_port}"
        env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        started = time.monotonic()
        browser = subprocess.Popen(
            [binary, "--public-cache", "--measure-render", origin + "/large"], env=env, stderr=stderr,
        )
        try:
            window = wait_for_window("Aster benchmark large")
            title_ms = (time.monotonic() - started) * 1000
            for _ in range(cycles):
                load(window, origin + "/small", "Aster benchmark small")
                load(window, origin + "/large", "Aster benchmark large")
            # The window title is updated during the paint handler. Wait until
            # the last navigation's native buffers have also settled.
            time.sleep(0.2)
            status = Path(f"/proc/{browser.pid}/status").read_text()
            peak = re.search(r"^VmHWM:\s+(\d+) kB$", status, re.MULTILINE)
            assert peak, "Browser peak resident memory is unavailable"
            assert server.large_requests == 1, "Fixture must exercise cache hits"
        finally:
            browser.terminate()
            browser.wait(timeout=5)
            server.shutdown()
            worker.join(timeout=5)
        stderr.seek(0)
        log = stderr.read().decode(errors="replace")
        render = re.search(r"^ASTER_FIRST_RENDER_MS=([0-9.]+)$", log, re.MULTILINE)
        return {
            "first_render_ms": float(render.group(1)) if render else None,
            "first_document_title_ms": round(title_ms, 2),
            "peak_rss_kib": int(peak.group(1)),
        }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--baseline", action="store_true", help="Allow an older binary without a paint marker")
    args = parser.parse_args()
    if args.runs < 1 or args.cycles < 1:
        parser.error("runs and cycles must be positive")
    samples = [sample(str(Path(args.binary).resolve()), args.cycles) for _ in range(args.runs)]
    if not args.baseline:
        assert all(item["first_render_ms"] is not None for item in samples), "First render metric missing"
    medians = {}
    for key in samples[0]:
        values = [item[key] for item in samples if item[key] is not None]
        medians[key] = round(statistics.median(values), 2) if values else None
    print(json.dumps({
        "fixture_bytes": len(LARGE),
        "cached_page_revisits": args.cycles,
        "median": medians,
        "samples": samples,
    }, indent=2))


if __name__ == "__main__":
    main()
