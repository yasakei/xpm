use rpm::{Dependency, FileOptions, PackageBuilder};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

#[test]
fn resolves_rpm_requirements_before_writing_the_arch_package() {
    let tmp = tempfile::tempdir().unwrap();
    let pacman = tmp.path().join("pacman");
    fs::write(
        &pacman,
        r#"#!/bin/sh
case "$1" in
    -T) [ "$3" = python-requests ];;
    -Sddp)
        case "$6" in
            python-gobject|xorg-server-xvfb) echo "$6";;
            editor-capability) echo 'test-editor editor-capability=1';;
            group-only) echo 'group-member other-capability';;
            *) exit 1;;
        esac;;
    -F)
        case "$4" in
            usr/lib/libexample.so.1) printf 'extra\0example\0001\0%s\n' "$4";;
            usr/share/pkgconfig/example.pc) printf 'extra\0example-devel\0001\0%s\n' "$4";;
            usr/bin/ambiguous) printf 'extra\0%s\0001\0usr/bin/ambiguous\n' first second;;
            *) exit 1;;
        esac;;
    *) exit 1;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        tmp.path().display(),
        std::env::var("PATH").unwrap()
    );
    let rpm = tmp.path().join("test.rpm");
    let write_rpm = |names: &[&str]| {
        let mut builder = PackageBuilder::new("example", "1.0", "MIT", "noarch", "fixture");
        builder
            .with_file_contents("fixture", FileOptions::new("/usr/share/example/data"))
            .unwrap();
        for &name in names {
            builder.requires(Dependency::any(name));
        }
        builder.build().unwrap().write_file(&rpm).unwrap();
    };
    write_rpm(&[
        "python3-gobject",
        "xorg-x11-server-Xvfb",
        "python3dist(requests)",
        "libexample.so.1()(64bit)",
        "pkgconfig(example)",
        "editor-capability",
    ]);

    let convert = |out: &str| {
        Command::new(env!("CARGO_BIN_EXE_xpm"))
            .args(["xconvert", "test.rpm", "-o", out])
            .env("PATH", &path)
            .env("HOME", tmp.path())
            .current_dir(tmp.path())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let result = convert("built");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let info = fs::read_to_string(tmp.path().join("built/PKGINFO.synthesized")).unwrap();
    for name in [
        "python-gobject",
        "xorg-server-xvfb",
        "python-requests",
        "example",
        "example-devel",
        "editor-capability",
    ] {
        assert!(
            info.lines().any(|line| line == format!("depend = {name}")),
            "{info}"
        );
    }
    write_rpm(&["group-only", "python3-doesnt-exist", "/bin/ambiguous"]);
    let result = convert("unresolved");
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    for name in ["group-only", "python3-doesnt-exist", "/bin/ambiguous"] {
        assert!(error.contains(name), "{error}");
    }
    assert!(!tmp.path().join("unresolved").exists());
}
