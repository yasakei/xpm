use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn kind_of(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "deb" => "debian",
        "rpm" => "fedora",
        "apk" => "alpine",
        _ => "unknown",
    }
}

fn checked(cmd: &mut Command, step: &str) -> Result<Output> {
    let output = cmd
        .output()
        .with_context(|| format!("{step} (requires bsdtar from libarchive)"))?;
    ensure!(
        output.status.success(),
        "{step}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

fn member(path: &Path, entry: &str, file: Option<&File>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("bsdtar");
    cmd.arg("-xOf").arg(path).arg("--").arg(entry);
    if let Some(file) = file {
        cmd.stdout(file.try_clone()?);
    }
    Ok(checked(&mut cmd, &format!("read {entry} from {}", path.display()))?.stdout)
}

fn field<'a>(lines: &'a str, key: &str, separator: &str) -> Result<&'a str> {
    lines
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(separator).map(str::trim))
        .filter(|s| !s.is_empty())
        .with_context(|| format!("package metadata is missing {key}"))
}

pub struct Package {
    pub os: &'static str,
    pub name: String,
    version: String,
    pub upstream_version: String,
    pub arch: String,
    pub deps: Vec<String>,
    epoch: Option<u32>,
    data_member: Option<String>,
}

impl Package {
    pub fn read(file: &Path) -> Result<Self> {
        let os = kind_of(file);
        let mut reader = BufReader::new(File::open(file)?);
        let mut data_member = None;
        let (name, version, arch, deps) = match os {
            "debian" => {
                let list = checked(
                    Command::new("bsdtar").arg("-tf").arg(file),
                    "read Debian archive directory",
                )?;
                let names = String::from_utf8(list.stdout)?;
                let find = |prefix: &str| {
                    names
                        .lines()
                        .find(|s| {
                            *s == prefix
                                || s.strip_prefix(prefix).is_some_and(|s| s.starts_with('.'))
                        })
                        .with_context(|| format!("Debian archive is missing {prefix}"))
                };
                data_member = Some(find("data.tar")?.to_owned());
                let tmp = tempfile::NamedTempFile::new()?;
                member(file, find("control.tar")?, Some(tmp.as_file()))?;
                let list = checked(
                    Command::new("bsdtar").arg("-tf").arg(tmp.path()),
                    "list Debian control archive",
                )?;
                let names = String::from_utf8(list.stdout)?;
                let control = names
                    .lines()
                    .find(|s| s.trim_start_matches("./") == "control")
                    .context("missing Debian control file")?;
                let control = String::from_utf8(member(tmp.path(), control, None)?)?
                    .replace("\r\n", "\n")
                    .replace("\n ", " ")
                    .replace("\n\t", " ");
                let deps = ["Pre-Depends", "Depends"]
                    .into_iter()
                    .filter_map(|k| field(&control, k, ":").ok())
                    .flat_map(|s| s.split(','))
                    .map(|s| s.trim().to_string())
                    .collect();
                (
                    field(&control, "Package", ":")?.into(),
                    field(&control, "Version", ":")?.to_owned(),
                    field(&control, "Architecture", ":")?.into(),
                    deps,
                )
            }
            "fedora" => {
                let h = rpm::PackageMetadata::parse(&mut reader).context("read RPM header")?;
                ensure!(
                    !h.is_source_package(),
                    "expected a binary RPM; this is a source RPM"
                );
                let epoch = h.get_epoch().unwrap_or(0);
                let ver = format!("{}-{}", h.get_version()?, h.get_release()?);
                let ver = if epoch == 0 {
                    ver
                } else {
                    format!("{epoch}:{ver}")
                };
                let provides: BTreeSet<_> = h.get_provides()?.into_iter().map(|d| d.name).collect();
                let deps = h
                    .get_requires()?
                    .into_iter()
                    .map(|d| d.name)
                    .filter(|n| !n.starts_with("rpmlib(") && !provides.contains(n))
                    .collect();
                (
                    h.get_name()?.to_owned(),
                    ver,
                    h.get_arch()?.to_owned(),
                    deps,
                )
            }
            "alpine" => {
                let magic = reader.fill_buf()?;
                ensure!(
                    !magic.starts_with(b"PK"),
                    "this is an Android APK. xpm converts Alpine Linux packages"
                );
                ensure!(
                    magic.starts_with(&[0x1f, 0x8b]),
                    "expected a gzip-based Alpine v2 APK; this APK format is unsupported"
                );
                let output = checked(
                    Command::new("bsdtar")
                        .args(["--ignore-zeros", "-xOf"])
                        .arg(file)
                        .arg(".PKGINFO"),
                    "read Alpine .PKGINFO",
                )?;
                let info = String::from_utf8(output.stdout)?;
                let deps = info
                    .lines()
                    .filter_map(|s| s.strip_prefix("depend = "))
                    .map(str::to_owned)
                    .collect();
                (
                    field(&info, "pkgname", " = ")?.into(),
                    field(&info, "pkgver", " = ")?.into(),
                    field(&info, "arch", " = ")?.into(),
                    deps,
                )
            }
            _ => bail!("expected a Debian .deb, RPM .rpm, or Alpine .apk file"),
        };
        let name = name.to_ascii_lowercase();
        ensure!(valid_name(&name), "invalid package name {name:?}");
        let upstream_version = version;
        let (epoch, version) = match upstream_version.split_once(':') {
            Some((epoch, ver)) => (
                Some(epoch.parse::<u32>().context("invalid version epoch")?),
                ver,
            ),
            None => (None, upstream_version.as_str()),
        };
        let version = version.replace('-', ".").replace('~', "_");
        ensure!(
            version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".+_".contains(&c))
                && !version.is_empty(),
            "invalid package version {version:?}"
        );
        let arch = match arch.as_str() {
            "all" | "noarch" => "any",
            "amd64" => "x86_64",
            "arm64" => "aarch64",
            "armhf" => "armv7h",
            "i386" | "i486" | "i586" => "i686",
            a => a,
        }
        .to_owned();
        ensure!(valid_name(&arch), "invalid package architecture {arch:?}");
        Ok(Self {
            os,
            name,
            version,
            upstream_version,
            epoch: epoch.filter(|&e| e != 0),
            arch,
            deps,
            data_member,
        })
    }

    pub fn arch_version(&self) -> String {
        let epoch = self.epoch.map(|v| format!("{v}:")).unwrap_or_default();
        format!("{epoch}{}-1", self.version)
    }

    pub fn filename(&self, name: &str) -> String {
        format!("{name}-{}-1-{}.pkg.tar.zst", self.version, self.arch)
    }

    pub fn extract(&self, file: &Path, scratch: &Path, stage: &Path) -> Result<()> {
        let archive = if let Some(data) = &self.data_member {
            let path = scratch.join("data.tar");
            member(file, data, Some(&File::create(&path)?))?;
            path
        } else {
            file.to_owned()
        };
        let mut cmd = Command::new("bsdtar");
        if self.os == "alpine" {
            cmd.arg("--ignore-zeros");
        }
        checked(
            cmd.args(["--no-same-owner", "--no-acls", "--no-xattrs", "-xf"])
                .arg(archive)
                .arg("-C")
                .arg(stage),
            "extract package payload",
        )?;
        for (from, to) in [
            ("bin", "usr/bin"),
            ("sbin", "usr/bin"),
            ("lib", "usr/lib"),
            ("lib64", "usr/lib"),
            ("usr/sbin", "usr/bin"),
            ("usr/lib64", "usr/lib"),
        ] {
            // Never traverse a payload symlink while merging directories.
            if stage.join("usr").is_symlink() {
                bail!("cannot merge payload through a symlink at usr");
            }
            let src = stage.join(from);
            if src.is_symlink() {
                let target = fs::read_link(&src)?;
                if target == Path::new(to)
                    || target == Path::new("/").join(to)
                    || src.parent() == Some(stage.join("usr").as_path())
                        && target == Path::new(to).file_name().unwrap()
                {
                    fs::remove_file(&src)?;
                } else {
                    bail!("unexpected layout: {from} points to {}", target.display());
                }
            } else if src.exists() {
                fs::create_dir_all(stage.join("usr"))?;
                merge(&src, &stage.join(to)).with_context(|| format!("merge {from} into {to}"))?;
            }
        }
        Ok(())
    }

    pub fn assemble(
        &self,
        file: &Path,
        out: &Path,
        deps: &BTreeSet<String>,
        name: &str,
        prepare: impl FnOnce(&Path) -> Result<()>,
        approve: impl FnOnce(&[String]) -> bool,
    ) -> Result<Option<PathBuf>> {
        fs::create_dir_all(out)?;
        let out = out.canonicalize()?;
        let tmp = tempfile::Builder::new().prefix(".xpm-").tempdir_in(&out)?;
        let stage = tmp.path().join("root");
        fs::create_dir(&stage)?;
        self.extract(file, tmp.path(), &stage)?;
        prepare(&stage)?;
        let mut roots = Vec::new();
        for entry in fs::read_dir(&stage)? {
            let entry = entry?;
            if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                roots.push(entry.file_name());
            }
        }
        roots.sort();
        let mut files = Vec::new();
        let mut size = 0;
        let mut backups = Vec::new();
        for root in &roots {
            inventory(
                &stage,
                &PathBuf::from(root),
                &mut files,
                &mut size,
                &mut backups,
            )?;
        }
        let date = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let mut info = format!("pkgname = {name}\npkgver = {}\npkgdesc = Converted {} package {}\narch = {}\nsize = {size}\nbuilddate = {date}\npackager = xpm\n",self.arch_version(),self.os,self.name,self.arch);
        for dep in deps {
            info.push_str(&format!("depend = {dep}\n"));
        }
        for backup in backups {
            info.push_str(&format!("backup = {backup}\n"));
        }
        fs::write(tmp.path().join(".PKGINFO"), &info)?;
        files.sort();
        if !approve(&files) {
            return Ok(None);
        }
        let dest = out.join(self.filename(name));
        let archive = tmp.path().join("package");
        let pack = |options: &[&str], output: &Path, metadata: &[&str]| -> Result<()> {
            let mut cmd = Command::new("bsdtar");
            cmd.args([
                "--uid", "0", "--gid", "0", "--uname", "root", "--gname", "root",
            ])
            .args(options)
            .arg("-cf")
            .arg(output)
            .arg("-C")
            .arg(tmp.path())
            .args(metadata)
            .arg("-C")
            .arg(&stage);
            for name in &roots {
                if matches!(name.as_encoded_bytes().first(), Some(b'-' | b'@')) {
                    cmd.arg(Path::new(".").join(name));
                } else {
                    cmd.arg(name);
                }
            }
            checked(
                &mut cmd,
                &format!(
                    "write {}",
                    output.file_name().unwrap_or_default().to_string_lossy()
                ),
            )?;
            Ok(())
        };
        pack(
            &[
                "--gzip",
                "--format=mtree",
                "--options=!all,use-set,type,uid,gid,mode,time,size,link,sha256",
            ],
            &tmp.path().join(".MTREE"),
            &[".PKGINFO"],
        )?;
        pack(&["--zstd"], &archive, &[".PKGINFO", ".MTREE"])?;
        let lock = File::open(&out)?;
        lock.lock()?;
        fs::write(tmp.path().join("FILES.remapped.txt"), files.join("\n"))?;
        fs::rename(
            tmp.path().join("FILES.remapped.txt"),
            out.join("FILES.remapped.txt"),
        )?;
        fs::rename(tmp.path().join(".PKGINFO"), out.join("PKGINFO.synthesized"))?;
        fs::rename(archive, &dest)?;
        Ok(Some(dest))
    }
}

pub fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+-._@".contains(&c))
}

fn merge(from: &Path, to: &Path) -> Result<()> {
    match fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(fs::rename(from, to)?),
        Err(e) => return Err(e.into()),
        Ok(m) => ensure!(
            m.is_dir() && fs::symlink_metadata(from)?.is_dir(),
            "payload paths conflict at {}",
            to.display()
        ),
    }
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        merge(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(fs::remove_dir(from)?)
}

fn inventory(
    stage: &Path,
    rel: &Path,
    files: &mut Vec<String>,
    size: &mut u64,
    backups: &mut Vec<String>,
) -> Result<()> {
    let path = stage.join(rel);
    let meta = fs::symlink_metadata(&path)?;
    let name = rel.to_str().context("non-UTF-8 package path")?.to_owned();
    ensure!(
        !name.contains(['\n', '\r']),
        "unsupported newline in package path"
    );
    files.push(name.clone());
    if meta.is_dir() {
        for entry in fs::read_dir(&path)? {
            inventory(stage, &rel.join(entry?.file_name()), files, size, backups)?;
        }
    } else if meta.is_file() {
        *size += meta.len();
        if rel.starts_with("etc") {
            backups.push(name);
        }
    } else {
        ensure!(
            meta.is_symlink(),
            "unsupported special file in package: {name}"
        );
    }
    Ok(())
}

pub fn download_pool(url: &str, dest: &Path) -> Result<u64> {
    let tmp =
        tempfile::NamedTempFile::new_in(dest.parent().context("missing download directory")?)?;
    let bytes = crate::ui::fetch_url(url, tmp.path(), &crate::source::asset_filename(url))?;
    tmp.persist(dest)?;
    Ok(bytes)
}
