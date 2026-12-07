"""Run with python tests/wine_install.py target/release/xpm as a regular user."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from functools import partial


def check(xpm, tmp):
    commands = tmp / "bin"
    commands.mkdir()
    log = tmp / "wine.jsonl"
    stub = tmp / "wine-stub"
    stub.write_text(f"""#!{sys.executable}
import json, os, pathlib, sys
with open(os.environ["WINE_LOG"], "a") as f:
    print(json.dumps([sys.argv[1:], os.getcwd(), os.environ["WINEPREFIX"]]), file=f)
sys.exit(int(os.environ.get("WINE_EXIT", 0)))
""")
    stub.chmod(0o755)
    # Simulate installing missing Wine without touching the host's pacman database.
    sudo = commands / "sudo"
    sudo.write_text(f"""#!{sys.executable}
import os, pathlib, sys
assert sys.argv[1:] == ["pacman", "-S", "--needed", "--noconfirm", "wine"]
pathlib.Path(os.environ["PATH"], "wine").symlink_to(os.environ["WINE_STUB"])
""")
    sudo.chmod(0o755)
    prefix = str(tmp / "custom prefix")
    env = dict(os.environ, HOME=str(tmp), PATH=str(commands), WINEPREFIX=prefix,
               WINE_STUB=str(stub), WINE_LOG=str(log))

    def run(*args, status=0, **overrides):
        result = subprocess.run([xpm, *args], cwd=tmp, env=env | overrides, text=True,
                                stdin=subprocess.DEVNULL, capture_output=True)
        assert result.returncode == status, (result.stdout, result.stderr)
        return result.stdout + result.stderr

    local = tmp / "Setup 'demo' @home.EXE"
    local.write_bytes(b"fixture")
    assert "Wine" in run("-Si", local.name)
    run("-S", local.name)  # no confirmation on noninteractive stdin
    assert not log.exists() and not (commands / "wine").exists()
    run("-S", local.name, "--noconfirm")
    assert json.loads(log.read_text()) == [[str(local)], str(tmp), prefix]
    assert local.read_bytes() == b"fixture"

    class Server(http.server.SimpleHTTPRequestHandler):
        requests = []

        def do_GET(self):
            Server.requests.append(self.path)
            super().do_GET()

        def log_message(self, *args):
            pass

    (tmp / "Setup.exe").write_bytes(b"remote")
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), partial(Server, directory=tmp)) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            path = "/Setup.exe?channel=user@stable"
            url = f"http://127.0.0.1:{server.server_port}{path}#download"
            run("-S", url, "--dry-run")
            run("-Si", url)
            assert not Server.requests
            assert "exit status: 7" in run("-S", url, "--noconfirm", WINE_EXIT="7", status=1)
            cached, = (tmp / ".cache/xpm/wine").rglob("Setup.exe")
            run("-S", url, "--noconfirm", "--keep")
            assert Server.requests == [path] and cached.read_bytes() == b"remote"
            run("-S", url, "--noconfirm", "--force")
            assert Server.requests == [path, path] and not cached.exists()
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
