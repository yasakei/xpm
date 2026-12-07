//! Private compatibility libraries are packages. Pacman owns their files and dependency edges.
use crate::{convert, pacman_cmd, registry::Registry, ui, Cli};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Deserialize, Serialize)]
pub struct Module {
    pub name: String,
    #[serde(skip)]
    supplied: bool,
    version: String,
    arch: String,
    #[serde(default, skip_serializing)]
    source: String,
    sha256: String,
    library_dir: PathBuf,
    libraries: Vec<String>,
}

#[derive(Deserialize)]
struct Catalog {
    module: Vec<Module>,
}

pub fn catalog(local: &[PathBuf]) -> Result<Vec<Module>> {
    let mut catalog: Catalog = toml::from_str(include_str!("../registry/modules.toml"))?;
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".config/xpm/modules.toml");
        match fs::read_to_string(&path) {
            Ok(text) => catalog.module.extend(
                toml::from_str::<Catalog>(&text)
                    .context("parse ~/.config/xpm/modules.toml")?
                    .module,
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e).context("read ~/.config/xpm/modules.toml"),
        }
    }
    // Pacman's file list also respects installations under an alternate root.
    let installed = Command::new("pacman").arg("-Qq").output()?;
    if installed.status.success() {
        for id in std::str::from_utf8(&installed.stdout)?
            .lines()
            .filter(|s| is_module(s))
        {
            let files = Command::new("pacman").args(["-Qlq", "--", id]).output()?;
            let suffix = Path::new("usr/lib/xpm/modules")
                .join(id)
                .join("module.toml");
            if let Some(file) = std::str::from_utf8(&files.stdout)?
                .lines()
                .map(Path::new)
                .find(|p| p.ends_with(&suffix))
            {
                let module: Module = toml::from_str(&fs::read_to_string(file)?)?;
                ensure!(
                    module.id() == id,
                    "invalid installed module metadata for {id}"
                );
                catalog.module.push(module);
            }
        }
    }
    for m in &catalog.module {
        ensure!(
            convert::valid_name(&m.name)
                && m.sha256.len() == 64
                && m.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && !m.libraries.is_empty()
                && m.libraries
                    .iter()
                    .all(|s| convert::valid_name(s) && s.contains(".so"))
                && m.library_dir
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "invalid module definition for {}",
            m.name
        );
    }
    let mut supplied = local
        .iter()
        .map(|p| Module::from_deb(p))
        .collect::<Result<Vec<_>>>()?;
    supplied.extend(catalog.module);
    Ok(supplied)
}

pub fn select<'a>(
    catalog: &'a [Module],
    dependency: &str,
    arch: &str,
    native: bool,
) -> Option<&'a Module> {
    catalog
        .iter()
        .find(|m| (m.supplied || !native) && m.matches(dependency, arch))
}

impl Module {
    fn from_deb(file: &Path) -> Result<Self> {
        let source = file
            .canonicalize()
            .with_context(|| format!("open module {}", file.display()))?;
        let pkg = convert::Package::read(&source)?;
        ensure!(
            pkg.os == "debian",
            "--module-deb expects a Debian library package"
        );
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("root");
        fs::create_dir(&root)?;
        pkg.extract(&source, scratch.path(), &root)?;
        let mut library_dir = None;
        let mut libraries = BTreeSet::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let path = item.path();
                let rel = path.strip_prefix(&root)?;
                if rel.starts_with("usr/share/doc") || rel.starts_with("usr/share/lintian") {
                    continue;
                }
                let kind = item.file_type()?;
                if kind.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let filename = item.file_name();
                let name = filename.to_str().context("non-UTF8 library name")?;
                ensure!(
                    rel.starts_with("usr/lib") && (name.ends_with(".so") || name.contains(".so.")),
                    "{} also ships /{}. Private modules support shared libraries only",
                    pkg.name,
                    rel.display()
                );
                if kind.is_symlink() {
                    continue;
                }
                ensure!(kind.is_file(), "unsupported module file {}", rel.display());
                let soname = patchelf(&["--print-soname"], &path)?.trim().to_owned();
                ensure!(
                    convert::valid_name(&soname)
                        && soname.contains(".so")
                        && dir.join(&soname).canonicalize()? == path,
                    "cannot locate SONAME {soname:?} for {}",
                    rel.display()
                );
                let parent = dir.strip_prefix(&root)?;
                ensure!(
                    library_dir.as_deref().is_none_or(|d: &Path| d == parent),
                    "module libraries must share one directory"
                );
                library_dir = Some(parent.to_owned());
                libraries.insert(soname);
            }
        }
        let mut digest = Sha256::new();
        io::copy(&mut fs::File::open(&source)?, &mut digest)?;
        Ok(Self {
            name: pkg.name,
            supplied: true,
            version: pkg.upstream_version,
            arch: pkg.arch,
            source: source.to_str().context("non-UTF8 module path")?.to_owned(),
            sha256: format!("{:x}", digest.finalize()),
            libraries: libraries.into_iter().collect(),
            library_dir: library_dir.context("the module contains no shared libraries")?,
        })
    }

    pub fn id(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(self.sha256.as_bytes());
        digest.update(self.library_dir.as_os_str().as_encoded_bytes());
        for lib in self.libraries.iter().collect::<BTreeSet<_>>() {
            digest.update([0]);
            digest.update(lib.as_bytes());
        }
        format!("xpm-module-{}-{:x}", self.name, digest.finalize())
    }

    pub fn matches(&self, dep: &str, arch: &str) -> bool {
        if self.arch != arch {
            return false;
        }
        dep.split('|').any(|alt| {
            let alt = alt.trim();
            let (name, condition) = alt.split_once('(').unwrap_or((alt, ""));
            if name.trim().trim_end_matches(":any") != self.name {
                return false;
            }
            if !alt.contains('(') {
                return true;
            }
            let Some(bound) = condition.strip_suffix(')') else {
                return false;
            };
            let mut terms = bound.split_whitespace();
            let (Some(op), Some(version), None) = (terms.next(), terms.next(), terms.next()) else {
                return false;
            };
            let cmp = deb_version::compare_versions(&self.version, version);
            match op {
                ">=" => cmp.is_ge(),
                "<=" => cmp.is_le(),
                "=" => cmp.is_eq(),
                ">>" => cmp.is_gt(),
                "<<" => cmp.is_lt(),
                _ => false,
            }
        })
    }

    fn stage(&self, original: &Path, dependencies: &[&Module]) -> Result<()> {
        let id = self.id();
        let dest = tempfile::tempdir_in(original.parent().context("missing stage parent")?)?;
        let libraries = dest.path().join("usr/lib/xpm/modules").join(&id);
        fs::create_dir_all(&libraries)?;
        let root = original.canonicalize()?;
        for soname in &self.libraries {
            let src = root
                .join(&self.library_dir)
                .join(soname)
                .canonicalize()
                .with_context(|| format!("locate {soname}"))?;
            ensure!(
                src.starts_with(&root) && src.is_file(),
                "invalid module library {soname}"
            );
            let target = libraries.join(soname);
            fs::copy(src, &target)?;
            ensure!(
                patchelf(&["--print-soname"], &target)?.trim() == soname,
                "unexpected SONAME for {soname}"
            );
        }
        let copyright = root
            .join("usr/share/doc")
            .join(&self.name)
            .join("copyright");
        if copyright.is_file() {
            let src = copyright.canonicalize()?;
            ensure!(src.starts_with(&root), "invalid module copyright path");
            let doc = dest.path().join("usr/share/doc").join(id);
            fs::create_dir_all(&doc)?;
            fs::copy(src, doc.join("copyright"))?;
        }
        fs::write(libraries.join("module.toml"), toml::to_string(self)?)?;
        let mut links = dependencies.to_vec();
        links.push(self);
        link(dest.path(), &links)?;
        fs::remove_dir_all(original)?;
        fs::rename(dest.path(), original)?;
        Ok(())
    }
}

pub fn archives(
    modules: &[&Module],
    catalog: &[Module],
    out: &Path,
    reg: &Registry,
    cli: &Cli,
) -> Result<Vec<(String, PathBuf)>> {
    let mut build = Build {
        catalog,
        out,
        reg,
        cli,
        active: BTreeSet::new(),
        done: BTreeSet::new(),
        archives: Vec::new(),
    };
    for module in modules {
        build.add(module)?;
    }
    Ok(build.archives)
}

struct Build<'a> {
    catalog: &'a [Module],
    out: &'a Path,
    reg: &'a Registry,
    cli: &'a Cli,
    active: BTreeSet<String>,
    done: BTreeSet<String>,
    archives: Vec<(String, PathBuf)>,
}

impl Build<'_> {
    fn add(&mut self, module: &Module) -> Result<()> {
        let id = module.id();
        if self.done.contains(&id) {
            return Ok(());
        }
        ensure!(
            self.active.insert(id.clone()),
            "cyclic private module dependency at {}",
            module.name
        );
        if Command::new("pacman")
            .args(["-Qq", "--", &id])
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == id)
        {
            ui::info(&format!("Reusing installed module {}", module.name));
        } else {
            let snapshot = tempfile::Builder::new().suffix(".deb").tempfile()?;
            if module.source.starts_with("https://") {
                crate::with_cached_download(&module.source, "modules", self.cli, |file| {
                    Ok(fs::copy(file, snapshot.path())?)
                })?;
            } else {
                ensure!(
                    Path::new(&module.source).is_absolute(),
                    "module source must be an HTTPS URL or an absolute path"
                );
                fs::copy(&module.source, snapshot.path())?;
            }
            let mut digest = Sha256::new();
            io::copy(&mut fs::File::open(snapshot.path())?, &mut digest)?;
            ensure!(
                format!("{:x}", digest.finalize()) == module.sha256,
                "checksum mismatch for module {}",
                module.name
            );
            let pkg = convert::Package::read(snapshot.path())?;
            ensure!(
                pkg.os == "debian"
                    && pkg.name == module.name
                    && pkg.upstream_version == module.version
                    && pkg.arch == module.arch,
                "module metadata does not match {}",
                module.name
            );
            let mut deps = BTreeSet::new();
            let mut private = BTreeMap::new();
            for (original, name, known) in self.reg.translate_all(pkg.os, &pkg.deps) {
                if let Some(child) = select(self.catalog, &original, &pkg.arch, known) {
                    deps.insert(child.id());
                    private.insert(child.id(), child);
                } else {
                    ensure!(
                        known,
                        "module {} needs a compatible package for {original}",
                        module.name
                    );
                    deps.insert(name);
                }
            }
            let children: Vec<_> = private.into_values().collect();
            for child in &children {
                self.add(child)?;
            }
            let archive = pkg
                .assemble(
                    snapshot.path(),
                    self.out,
                    &deps,
                    &id,
                    |stage| module.stage(stage, &children),
                    |_| true,
                )?
                .context("module build cancelled")?;
            self.archives.push((id.clone(), archive));
        }
        self.active.remove(&id);
        self.done.insert(id);
        Ok(())
    }
}

fn patchelf(args: &[&str], path: &Path) -> Result<String> {
    let out = Command::new("patchelf")
        .args(args)
        .arg(path)
        .output()
        .context("private modules require patchelf (install with xpm -S patchelf)")?;
    ensure!(
        out.status.success(),
        "patchelf {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?)
}

pub fn link(stage: &Path, modules: &[&Module]) -> Result<()> {
    if modules.is_empty() {
        return Ok(());
    }
    let mut owners = BTreeMap::new();
    for m in modules {
        for lib in &m.libraries {
            ensure!(
                owners.insert(lib.as_str(), m.id()).is_none(),
                "multiple private modules supply {lib}"
            );
        }
    }
    let mut dirs = vec![stage.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let mut header = [0; 18];
            let mut file = fs::File::open(&path)?;
            if let Err(err) = file.read_exact(&mut header) {
                if err.kind() == io::ErrorKind::UnexpectedEof {
                    continue;
                }
                return Err(err.into());
            }
            if &header[..4] != b"\x7fELF"
                || !matches!(&header[16..18], [2, 0] | [3, 0] | [0, 2] | [0, 3])
            {
                continue;
            }
            // Static executables have no dynamic section. readelf also handles PIEs and plugins.
            let out = Command::new("readelf")
                .env("LC_ALL", "C")
                .args(["-dW", "--"])
                .arg(&path)
                .output()
                .context("inspect ELF dependencies (requires binutils)")?;
            ensure!(
                out.status.success(),
                "cannot inspect ELF file {}",
                path.display()
            );
            let depth = dir.strip_prefix(stage)?.components().count();
            for line in std::str::from_utf8(&out.stdout)?
                .lines()
                .filter(|l| l.contains("(NEEDED)"))
            {
                let Some((_, tail)) = line.split_once('[') else {
                    continue;
                };
                let Some(lib) = tail.strip_suffix(']') else {
                    continue;
                };
                if let Some(id) = owners.get(lib) {
                    let private = format!(
                        "$ORIGIN/{}usr/lib/xpm/modules/{id}/{lib}",
                        "../".repeat(depth)
                    );
                    patchelf(&["--replace-needed", lib, &private], &path)?;
                }
            }
        }
    }
    Ok(())
}

// Ask pacman about installed dependency edges immediately before the removal transaction.
fn installed_field(name: &str, field: &str) -> Option<Vec<String>> {
    let out = Command::new("pacman")
        .env("LC_ALL", "C")
        .args(["-Qi", "--", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&out.stdout).ok()?;
    let mut lines = text.lines();
    let (_, value) = lines
        .by_ref()
        .filter_map(|l| l.split_once(':'))
        .find(|(key, _)| key.trim() == field)?;
    Some(
        std::iter::once(value)
            .chain(lines.take_while(|l| l.starts_with(char::is_whitespace)))
            .flat_map(str::split_whitespace)
            .filter(|s| *s != "None")
            .map(str::to_owned)
            .collect(),
    )
}

pub fn removable(targets: &[String]) -> BTreeSet<String> {
    let mut pending: Vec<String> = targets
        .iter()
        .filter(|t| t.starts_with("xpm-foreign-") || is_module(t))
        .cloned()
        .collect();
    let mut candidates = BTreeMap::new();
    while let Some(pkg) = pending.pop() {
        for dep in installed_field(&pkg, "Depends On").unwrap_or_default() {
            if is_module(&dep) && !candidates.contains_key(&dep) {
                if let Some(users) = installed_field(&dep, "Required By") {
                    pending.push(dep.clone());
                    candidates.insert(dep, users);
                }
            }
        }
    }
    exclusive_to(&candidates, targets)
}

pub fn verify_links<'a>(package: &str, modules: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut modules = modules.peekable();
    if modules.peek().is_some() {
        let deps = installed_field(package, "Depends On")
            .context("verify installed private dependencies")?;
        ensure!(
            modules.all(|m| deps.contains(m)),
            "pacman did not install {package} with the selected modules"
        );
    }
    Ok(())
}

pub fn removal_plan(args: &[String], targets: &[String]) -> Vec<String> {
    let out = Command::new("pacman")
        .args(args)
        .args(["--print", "--print-format", "%n", "--"])
        .args(targets)
        .output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect(),
        _ => targets.to_vec(),
    }
}

// For updates or partial transactions prune only modules involved in this operation.
// --unneeded lets libalpm recheck reverse dependencies under its transaction lock.
pub fn prune(ids: &BTreeSet<String>) -> Result<()> {
    let candidates = ids
        .iter()
        .filter_map(|id| Some((id.clone(), installed_field(id, "Required By")?)))
        .collect();
    let unused = exclusive_to(&candidates, &[]);
    if !unused.is_empty() {
        let mut args = vec![
            "-R".into(),
            "--unneeded".into(),
            "--noconfirm".into(),
            "--".into(),
        ];
        args.extend(unused);
        pacman_cmd::pacman(&args, false)?;
    }
    Ok(())
}

fn exclusive_to(
    candidates: &BTreeMap<String, Vec<String>>,
    targets: &[String],
) -> BTreeSet<String> {
    let mut removable: BTreeSet<_> = candidates.keys().cloned().collect();
    loop {
        let keep: Vec<_> = removable
            .iter()
            .filter(|m| {
                candidates[*m]
                    .iter()
                    .any(|user| !targets.contains(user) && !removable.contains(user))
            })
            .cloned()
            .collect();
        if keep.is_empty() {
            break;
        }
        for id in keep {
            removable.remove(&id);
        }
    }
    removable.retain(|m| !targets.contains(m));
    removable
}

fn is_module(name: &str) -> bool {
    name.starts_with("xpm-module-")
        && name.rsplit_once('-').is_some_and(|(_, hash)| {
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
        })
}
