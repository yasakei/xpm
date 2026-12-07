"""Exercise private DEB modules in a disposable pacman root (run as a regular user)."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from foreign_packages import tar


def check(xpm, tmp):
    root = tmp / "pacroot"
    (root / "var/lib/pacman").mkdir(parents=True)
    commands = tmp / "commands"
    commands.mkdir()
    for name, body in {
        "sudo": '[ "$1" = pacman ] || exit 1\nshift\nexec fakeroot pacman "$@"',
        "pacman": 'exec /usr/bin/pacman --root "$ROOT" --dbpath "$ROOT/var/lib/pacman" "$@"',
    }.items():
        cmd = commands / name
        cmd.write_text("#!/bin/sh\n" + body + "\n")
        cmd.chmod(0o755)
    env = dict(os.environ, HOME=str(tmp), PATH=f"{commands}:{os.environ['PATH']}", ROOT=str(root))

    def run(*args, ok=True):
        p = subprocess.run([xpm, *args], env=env, cwd=tmp, stdin=subprocess.DEVNULL,
                           capture_output=True, text=True)
        assert (p.returncode == 0) == ok, (p.stdout, p.stderr)
        return p.stdout + p.stderr

    def deb(name, depends, member, file, version="1.0-1"):
        (tmp / "debian-binary").write_bytes(b"2.0\n")
        control = f"Package: {name}\nVersion: {version}\nArchitecture: amd64\n"
        if depends:
            control += f"Depends: {depends}\n"
        (tmp / "control.tar.gz").write_bytes(tar({"./control": control.encode()}))
        (tmp / "data.tar.gz").write_bytes(tar({member: (tmp / file).read_bytes()}))
        path = tmp / f"{name}.deb"
        subprocess.run(["ar", "rc", path, "debian-binary", "control.tar.gz", "data.tar.gz"], cwd=tmp, check=True)
        return path

    def cc(output, code, *flags):
        subprocess.run(["cc", "-x", "c", "-", "-x", "none", *flags, "-o", output], cwd=tmp,
                       input=code, text=True, check=True)

    first, second = "libxpmtestleaf.so.1", "libxpmtestparent.so.1"
    cc(first, "int leaf(void){return 42;}", "-shared", "-fPIC", f"-Wl,-soname,{first}")
    cc(second, "int leaf(void);int answer(void){return leaf();}", "-shared", "-fPIC",
       f"-Wl,-soname,{second}", first)
    cc("app", "int answer(void);int main(void){return answer()!=42;}", second, "-Wl,-rpath-link,.")
    leaf = deb("libxpmtestleaf1", "", "usr/lib/" + first, first)
    parent = deb("libxpmtestparent1", "libxpmtestleaf1 (>= 1.0)", "usr/lib/" + second, second)
    apps = [deb(name, "libxpmtestparent1 (= 1.0-1)", "usr/bin/" + name, "app") for name in ["app-one", "app-two"]]
    flags = ["--module-deb", parent, "--module-deb", leaf, "--noconfirm"]
    run("-S", apps[0], "--noconfirm", ok=False)
    incompatible = deb("future-app", "libxpmtestparent1 (>= 2)", "usr/bin/future-app", "app")
    run("-S", incompatible, *flags, ok=False)
    assert not (root / "usr/lib/xpm").exists()
    run("-S", apps[0], *flags)
    subprocess.run([root / "usr/bin/app-one"], check=True)
    private = root / "usr/lib/xpm/modules"
    assert len(list(private.iterdir())) == 2
    assert not (root / "usr/lib" / first).exists() and not (root / "usr/lib" / second).exists()
    saved = [(p, p.read_bytes()) for p in (parent, leaf)]
    for path, _ in saved:
        path.unlink()
    assert "Reusing installed module" in run("-S", apps[1], "--with-modules", "--noconfirm")
    run("-R", "xpm-foreign-app-one", "--noconfirm")
    subprocess.run([root / "usr/bin/app-two"], check=True)
    assert len(list(private.iterdir())) == 2
    run("-R", "xpm-foreign-app-two", "--noconfirm")
    assert not list(private.glob("*"))
    assert not list((root / "var/lib/pacman/local").glob("xpm-module-*"))

    for path, data in saved:
        path.write_bytes(data)
    run("-S", apps[0], *flags)
    cc("app", "int main(void){return 0;}")
    updated = deb("app-one", "", "usr/bin/app-one", "app", version="2.0-1")
    run("-S", updated, "--noconfirm")
    subprocess.run([root / "usr/bin/app-one"], check=True)
    assert not list(private.glob("*"))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
