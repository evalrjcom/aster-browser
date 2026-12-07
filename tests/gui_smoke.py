"""Run under Xvfb with xdotool and a compiled Linux release executable."""

import contextlib
import http.server
import os
import select
import socket
import ssl
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/":
            title = "Aster smoke home"
            body = ("<a href='/next'>Open next page</a>"
                    "<script>document.title = 'Aster smoke revised home';</script>")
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
        elif self.path == "/choice":
            title = "Aster smoke choice"
            body = ("<form action='/result'><select name=choice>"
                    "<option value=a>A | B / C<option disabled value=blocked>Unavailable"
                    "<option value=b>A | B / C</select><button>Send</button></form>")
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
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        browser = subprocess.Popen(
            [str(Path(sys.argv[1]).resolve()), "--experimental-js",
             f"http://127.0.0.1:{server.server_port}/"],
            env=env,
        )
        try:
            window = wait_for_window("Aster smoke revised home")
            click(window, 22, 64)
            wait_for_window("Aster smoke next 1")
            click(window, 32, 24)
            wait_for_window("Aster smoke revised home")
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
            wait_for_window("Aster smoke revised home")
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
            click(window, 450, 24)
            xdotool("key", "ctrl+a")
            xdotool("type", f"http://127.0.0.1:{server.server_port}/choice")
            xdotool("key", "Return")
            wait_for_window("Aster smoke choice")
            click(window, 250, 88)  # Attempt to pick the disabled row first.
            xdotool("key", "Down")  # Skip the disabled row to the duplicate label.
            click(window, 250, 144)
            wait_for_window("Aster smoke submitted")
            assert server.form_query == {"choice": ["b"]}, server.form_query
            print("GUI smoke passed: links after a JS title change, history, Reload, Stop, Reset, Enter, and select options")
        finally:
            browser.terminate()
            try:
                browser.wait(timeout=5)
            except subprocess.TimeoutExpired:
                browser.kill()
                browser.wait()
            server.shutdown()
            worker.join(timeout=5)


def verify_tls(binary):
    with tempfile.TemporaryDirectory(prefix="aster-test-tls-") as tmp:
        work = Path(tmp)
        (work / "server.cnf").write_text(
            "basicConstraints=critical,CA:FALSE\n"
            "extendedKeyUsage=serverAuth\n"
            "subjectAltName=DNS:localhost\n"
        )

        def openssl(*args):
            subprocess.run(
                ["openssl", *args], cwd=work, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL, check=True, timeout=15,
            )

        openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=Aster smoke CA",
                "-addext", "basicConstraints=critical,CA:TRUE")
        openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
                "-out", "server.csr", "-subj", "/CN=localhost")
        openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey",
                "ca.key", "-CAcreateserial", "-days", "1", "-extfile", "server.cnf",
                "-out", "server.pem")
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(work / "server.pem", work / "server.key")
            server.socket = context.wrap_socket(server.socket, server_side=True)
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            env = dict(os.environ, NO_PROXY="localhost,127.0.0.1", no_proxy="localhost,127.0.0.1")
            trusted = dict(env, SSL_CERT_FILE=str(work / "ca.pem"))
            for host, cert_env, title in [
                ("localhost", trusted, "Aster smoke home"),
                ("localhost", env, "Error"),
                ("127.0.0.1", trusted, "Error"),
            ]:
                browser = subprocess.Popen(
                    [binary, f"https://{host}:{server.server_port}/"], env=cert_env,
                )
                try:
                    wait_for_window(title)
                finally:
                    browser.terminate()
                    browser.wait(timeout=5)
            server.shutdown()
            worker.join(timeout=5)
        print("TLS smoke passed: platform CA trusted, unknown CA and hostname mismatch rejected")


if __name__ == "__main__":
    main()
    verify_tls(str(Path(sys.argv[1]).resolve()))
