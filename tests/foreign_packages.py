"""Run with python tests/foreign_packages.py target/release/xpm on Arch."""
import gzip
import http.server
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import threading
from functools import partial
from pathlib import Path


def tar(entries):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as out:
        for name, data in entries.items():
            item = tarfile.TarInfo(name)
            item.size = len(data)
            item.mode = 0o755 if "/bin/" in name or name.startswith("bin/") else 0o644
            out.addfile(item, io.BytesIO(data))
    return gzip.compress(buf.getvalue())


def check(xpm, tmp):
    root = tmp / "pacroot"
    db = root / "var/lib/pacman"
    db.mkdir(parents=True)
    shim = tmp / "sudo"
    shim.write_text('#!/bin/sh\n[ "$1" = pacman ] || exit 1\nshift\nexec fakeroot pacman --root "$TEST_ROOT" --dbpath "$TEST_ROOT/var/lib/pacman" "$@"\n')
    shim.chmod(0o755)
    env = dict(os.environ, HOME=str(tmp), PATH=f"{tmp}:{os.environ['PATH']}", TEST_ROOT=str(root))

    def run(*args, success=True):
        p = subprocess.run([xpm, *args], cwd=tmp, env=env, text=True, capture_output=True, stdin=subprocess.DEVNULL)
        assert (p.returncode == 0) == success, (p.stdout, p.stderr)
        return p.stdout + p.stderr

    package = "different 'filename'.DEB"
    (tmp / "debian-binary").write_bytes(b"2.0\n")
    (tmp / "control.tar.gz").write_bytes(tar({"./control": b"Package: two-part-name\nVersion: 2:1.2-3\nArchitecture: all\n"}))
    (tmp / "data.tar.gz").write_bytes(tar({"bin/demo": b"#!/bin/sh\necho ok\n", "usr/bin/second": b"2", "var/lib/demo/seed": b"data", "etc/demo.conf": b"config"}))
    subprocess.run(["ar", "rc", package, "debian-binary", "control.tar.gz", "data.tar.gz"], cwd=tmp, check=True)
    run("xconvert", package, "-o", "my output", "--dry-run")
    assert not (tmp / "my output").exists()
    run("xconvert", package, "-o", "my output", "--noconfirm")
    assert subprocess.check_output([root / "usr/bin/demo"], text=True).strip() == "ok"
    assert (root / "usr/bin/second").read_bytes() == b"2"
    assert (root / "var/lib/demo/seed").read_bytes() == b"data"
    pkg, = (tmp / "my output").glob("*.pkg.tar.zst")
    metadata = subprocess.check_output(["bsdtar", "-xOf", pkg, ".PKGINFO"], text=True)
    assert "pkgname = xpm-foreign-two-part-name" in metadata and "pkgver = 2:1.2.3-1" in metadata
    mtree = gzip.decompress(subprocess.check_output(["bsdtar", "-xOf", pkg, ".MTREE"]))
    assert b"./usr/bin/demo" in mtree and b"sha256digest=" in mtree
    assert "backup = etc/demo.conf" in metadata and "arch = any" in metadata

    apk = tmp / "sample.apk"
    apk.write_bytes(tar({".SIGN.test": b"fixture"}) + tar({".PKGINFO": b"pkgname = apk-demo\npkgver = 3.0-r2\narch = noarch\n", ".post-install": b"exit 1\n"}) + tar({"usr/share/apk-demo/data": b"hello"}))
    class Server(http.server.SimpleHTTPRequestHandler):
        gets = 0
        def do_GET(self):
            Server.gets += 1
            super().do_GET()
        def log_message(self, *args):
            pass
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), partial(Server, directory=tmp)) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        url = f"http://127.0.0.1:{server.server_port}/sample.apk"
        try:
            run("-S", url, "--keep", "--noconfirm")
            run("-S", url, "--noconfirm")
            assert Server.gets == 1
        finally:
            server.shutdown()
            thread.join()
    assert (root / "usr/share/apk-demo/data").read_bytes() == b"hello"
    assert not (root / ".post-install").exists()
    entries = json.loads((tmp / ".local/share/xpm/manifest.json").read_text())["installed"]
    assert {e["origin"] for e in entries} == {"debian->arch", "alpine->arch"}
    (tmp / "android.apk").write_bytes(b"PK\x03\x04")
    assert "Android APK" in run("-S", "./android.apk", success=False)
    (tmp / "bad.deb").write_bytes(b"broken")
    error = run("-S", "./bad.deb", success=False)
    assert "bad.deb" in error and "Debian archive" in error and "\x1b" not in error


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as area:
        check(Path(sys.argv[1]).resolve(), Path(area))
