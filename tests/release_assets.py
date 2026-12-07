"""Arch integration test. Run with python tests/release_assets.py target/release/xpm."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import threading
from collections import Counter
from functools import partial


def check(xpm, tmp):
    home, dist, commands = (tmp / name for name in ("home", "dist", "commands"))
    for directory in (home, dist, commands):
        directory.mkdir()
    # Install into a disposable pacman database and root. Its dependency DB starts empty.
    pacroot = tmp / "pacroot"
    (pacroot / "var/lib/pacman").mkdir(parents=True)
    sudo = commands / "sudo"
    sudo.write_text('#!/bin/sh\n[ "$1" = pacman ] && [ "$2" = -U ] && [ "$3" = --noconfirm ] && exec fakeroot pacman --root "$XPM_TEST_ROOT" --dbpath "$XPM_TEST_ROOT/var/lib/pacman" -Udd --noconfirm "$4"\n')
    sudo.chmod(0o755)
    env = dict(os.environ, HOME=str(home), XPM_TEST_ROOT=str(pacroot), PATH=f"{commands}:{os.environ['PATH']}")
    app = dist / "Example-1.2.AppImage"
    app.write_bytes(Path("/usr/bin/true").read_bytes())
    bundle = tmp / "bundle's files"
    bundle.mkdir()
    tool = bundle / "tool"
    tool.write_text("#!/bin/sh\nexit 0\n")
    tool.chmod(0o755)
    (bundle / "assets").mkdir()
    (bundle / "assets/resource").write_text("needed at runtime")
    archive = dist / "tool-1.2.tar.gz"
    with tarfile.open(archive, "w:gz") as out:
        out.add(bundle, arcname=bundle.name)

    requests = Counter()

    class Handler(http.server.SimpleHTTPRequestHandler):
        def do_GET(self):
            requests[self.path] += 1
            super().do_GET()

        def log_message(self, *args):
            pass

    def run(*args):
        subprocess.run([xpm, *args], env=env, check=True, cwd=tmp)

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=dist)) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_port}"
            for item in (app, archive):
                url = f"{base}/{item.name}?channel=test@stable"
                run("-S", url, "--dry-run")
                assert not requests
                run("from-source", url)
                run("-S", url, "--keep", "--noconfirm")
                assert requests == {f"/{item.name}?channel=test@stable": 1}, requests
                requests.clear()
        finally:
            server.shutdown()
            thread.join()

    # Build a source archive through the local-file entry point.
    (bundle / "Makefile").write_text('all:\n\tcp tool built\ninstall:\n\tinstall -Dm755 built "$(DESTDIR)/usr/bin/from-source"\n')
    local = tmp / "local source-2.0.tgz"
    with tarfile.open(local, "w:gz") as out:
        out.add(bundle, arcname="upstream")
    run("-S", str(local), "--keep", "--noconfirm")
    run("-S", str(app), "--keep", "--noconfirm")
    assert local.exists() and app.exists()
    assert os.access(pacroot / "usr/bin/example", os.X_OK)
    assert (pacroot / "usr/bin/example").read_bytes() == app.read_bytes()
    assert (pacroot / "usr/bin/tool").readlink() == Path("/opt/tool/tool")
    assert (pacroot / "opt/tool/assets/resource").read_text() == "needed at runtime"
    subprocess.run([pacroot / "usr/bin/from-source"], check=True)
    installed = json.loads((home / ".local/share/xpm/manifest.json").read_text())["installed"]
    installed = [entry for entry in installed if Path(entry["arch_pkg"]).is_file()]
    assert len(installed) == 4
    for entry in installed:
        pkg = Path(entry["arch_pkg"])
        files = subprocess.check_output(["bsdtar", "-tf", pkg], text=True).splitlines()
        if "AppImage" in entry["spec"]:
            assert "usr/bin/example" in files
            assert subprocess.check_output(["bsdtar", "-xOf", pkg, "usr/bin/example"]) == app.read_bytes()
        elif entry["origin"] == "src":
            assert "usr/bin/from-source" in files
        else:
            assert {"usr/bin/tool", "opt/tool/tool", "opt/tool/assets/resource"}.issubset(files)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
