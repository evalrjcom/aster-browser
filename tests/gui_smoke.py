"""Run under Xvfb with xdotool and a compiled Linux release executable."""

import contextlib
import http.server
import os
import select
import socket
from pathlib import Path
import subprocess
import sys
import threading
import time
import urllib.parse


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/":
            title, body = "Aster smoke home", "<a href='/next'>Open next page</a>"
        elif self.path == "/next":
            self.server.visits += 1
            title = f"Aster smoke next {self.server.visits}"
            body = "<a href='/slow'>Open slow page</a>"
        elif self.path == "/slow":
            self.server.slow_started.set()
            readable, _, _ = select.select([self.connection], [], [], 5)
            if readable and not self.connection.recv(1, socket.MSG_PEEK):
                self.server.slow_disconnected.set()
            return
        elif self.path == "/form":
            title = "Aster smoke form"
            body = ("<form action='/result'><input name=q value=original>"
                    "<button type=reset>Reset</button><button>Send</button></form>")
        elif self.path.startswith("/result?"):
            self.server.form_query = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
            title, body = "Aster smoke submitted", "Submitted"
        else:
            self.send_error(404)
            return

        payload = f"<title>{title}</title><p>{body}</p>".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(payload)


def xdotool(*args):
    return subprocess.check_output(["xdotool", *args], text=True, timeout=5).strip()


def wait_for_window(title):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        try:
            return xdotool("search", "--onlyvisible", "--name", f"^{title}").splitlines()[0]
        except subprocess.CalledProcessError:
            time.sleep(0.05)
    raise AssertionError(f"Window title did not become {title!r}")


def click(window, x, y):
    xdotool("mousemove", "--window", window, str(x), str(y), "click", "1")


def main():
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.visits = 0
        server.slow_started = threading.Event()
        server.slow_disconnected = threading.Event()
        server.stop_response = threading.Event()
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        browser = subprocess.Popen(
            [str(Path(sys.argv[1]).resolve()), f"http://127.0.0.1:{server.server_port}/"],
            env=env,
        )
        try:
            window = wait_for_window("Aster smoke home")
            click(window, 22, 64)
            wait_for_window("Aster smoke next 1")
            click(window, 32, 24)
            wait_for_window("Aster smoke home")
            click(window, 108, 24)
            wait_for_window("Aster smoke next 1")
            assert server.visits == 1, "Forward should restore a snapshot"
            click(window, 190, 24)
            wait_for_window("Aster smoke next 2")
            click(window, 22, 64)
            assert server.slow_started.wait(timeout=5), "Slow link was not requested"
            click(window, 260, 24)
            assert server.slow_disconnected.wait(timeout=5), "Stop did not close the active request"
            click(window, 32, 24)
            wait_for_window("Aster smoke home")
            click(window, 108, 24)
            wait_for_window("Aster smoke next 2")
            click(window, 450, 24)
            xdotool("key", "ctrl+a")
            xdotool("type", f"http://127.0.0.1:{server.server_port}/form")
            xdotool("key", "Return")
            wait_for_window("Aster smoke form")
            click(window, 250, 73)
            xdotool("key", "ctrl+a")
            xdotool("type", "modified")
            click(window, 250, 106)
            click(window, 250, 73)
            xdotool("key", "Return")
            wait_for_window("Aster smoke submitted")
            assert server.form_query == {"q": ["original"]}, server.form_query
            print("GUI smoke passed: inline links, history, Reload, Stop, Reset and Enter submission")
        finally:
            browser.terminate()
            try:
                browser.wait(timeout=5)
            except subprocess.TimeoutExpired:
                browser.kill()
                browser.wait()
            server.shutdown()
            worker.join(timeout=5)


if __name__ == "__main__":
    main()
