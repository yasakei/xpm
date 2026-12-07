"""Run with python tests/debian_env.py target/release/xpm on a Docker-enabled Arch host."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(xpm, tmp):
    env = dict(os.environ, XDG_DATA_HOME=str(tmp / "data"))

    def run(*args, success=True):
        p = subprocess.run([xpm, *args], env=env, capture_output=True, text=True,
                           stdin=subprocess.DEVNULL)
        assert (p.returncode == 0) == success, (p.stdout, p.stderr)
        return p.stdout + p.stderr

    def deb(name, dependency=None):
        root = tmp / name
        control = root / "DEBIAN"
        control.mkdir(parents=True)
        fields = (f"Package: {name}\nVersion: 1\nArchitecture: all\n"
                  "Maintainer: xpm <xpm@example.test>\nDescription: functional fixture\n")
        if dependency:
            fields += f"Depends: {dependency}\n"
        (control / "control").write_text(fields)
        postinst = control / "postinst"
        postinst.write_text(f"#!/bin/sh\nmkdir -p /var/lib/xpm-test\ntouch /var/lib/xpm-test/{name}\n")
        postinst.chmod(0o755)
        archive = tmp / f"{name}.deb"
        subprocess.run(["dpkg-deb", "--build", "--root-owner-group", root, archive], check=True)
        return archive

    suite = "bookworm"
    flags = ["--debian-env", suite, "--noconfirm"]
    leaf = deb("xpm-test-module")
    apps = [deb("xpm-test-one", leaf.stem), deb("xpm-test-two", leaf.stem)]
    container = run("env", "list", suite, "--dry-run").split()[-1]
    label = f"io.xpm.environment={container}"

    def instances():
        return subprocess.check_output(["docker", "ps", "-aq", "--filter", f"label={label}"], text=True).split()

    assert not instances()
    try:
        run("-S", apps[0], "--module-deb", leaf, *flags, "--dry-run")
        assert not instances()
        run("-S", apps[0], "--module-deb", leaf, *flags)
        run("-S", apps[1], *flags)
        assert len(instances()) == 1
        assert subprocess.check_output(["docker", "inspect", "-f", "{{.State.Running}}", container], text=True).strip() == "false"
        run("env", "run", suite, "--", "test", "-f", "/var/lib/xpm-test/xpm-test-module")
        run("-R", leaf.stem, *flags, success=False)
        run("-R", apps[0].stem, *flags)
        query = ["env", "run", suite, "--", "dpkg-query", "-W", "-f=${db:Status-Status}", leaf.stem]
        assert run(*query).strip() == "installed"
        run("-R", apps[1].stem, *flags)
        run("env", "run", suite, "--", "sh", "-ec",
            'test "$(dpkg-query -W -f=\'${db:Status-Status}\' xpm-test-module 2>/dev/null)" != installed')
        run("env", "run", suite, "--", "test", "-f", "/var/lib/xpm-test/xpm-test-module")
        assert not run("env", "list", suite).strip()
    finally:
        for container_id in instances():
            subprocess.run(["docker", "rm", "-f", container_id], check=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
