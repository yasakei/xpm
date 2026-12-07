use anyhow::{anyhow, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    Official { name: String, version: Option<String> },
    Aur { name: String, version: Option<String> },
    Github { owner: String, repo: String, git_ref: Option<String> },
    Bitbucket { owner: String, repo: String, git_ref: Option<String> },
    Gitlab { host: String, path: String, git_ref: Option<String> },
    Codeberg { owner: String, repo: String, git_ref: Option<String> },
    Sourcehut { user: String, repo: String, git_ref: Option<String> },
    Url { url: String, git_ref: Option<String> },
    Debian { release: Option<String>, name: String, version: Option<String> },
    Fedora { release: Option<String>, name: String, version: Option<String> },
    LocalFile { path: String },
    Wine { installer: String, remote: bool },
}

impl Spec {
    pub fn origin(&self) -> &'static str {
        match self {
            Spec::Official { .. } => "repo",
            Spec::Aur { .. } => "aur",
            Spec::Github { .. }
            | Spec::Bitbucket { .. }
            | Spec::Gitlab { .. }
            | Spec::Codeberg { .. }
            | Spec::Sourcehut { .. }
            | Spec::Url { .. } => "src",
            Spec::Debian { .. } => "deb->arch",
            Spec::Fedora { .. } => "rpm->arch",
            Spec::LocalFile { .. } => "file",
            Spec::Wine { .. } => "wine",
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            Spec::Official { name, .. } => name.clone(),
            Spec::Aur { name, .. } => format!("aur:{name}"),
            Spec::Github { owner, repo, .. } => format!("gh:{owner}/{repo}"),
            Spec::Bitbucket { owner, repo, .. } => format!("bb:{owner}/{repo}"),
            Spec::Gitlab { host, path, .. } => format!("gl:{host}:{path}"),
            Spec::Codeberg { owner, repo, .. } => format!("cb:{owner}/{repo}"),
            Spec::Sourcehut { user, repo, .. } => format!("srht:{user}/{repo}"),
            Spec::Url { url, .. } => url.clone(),
            Spec::Debian { name, .. } => format!("deb:{name}"),
            Spec::Fedora { name, .. } => format!("fedora:{name}"),
            Spec::LocalFile { path } => path.clone(),
            Spec::Wine { installer, .. } => installer.clone(),
        }
    }

    pub fn short_name(&self) -> String {
        match self {
            Spec::Url { url, .. } | Spec::Wine { installer: url, remote: true } => url
                .split('?')
                .next()
                .unwrap_or(url)
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(url)
                .to_string(),
            _ => self.display_name(),
        }
    }
}

fn split_ver(s: &str) -> (String, Option<String>) {
    match s.rfind('=') {
        Some(i) => (s[..i].to_string(), Some(s[i + 1..].to_string())),
        None => (s.to_string(), None),
    }
}

fn split_ref(s: &str) -> (String, Option<String>) {
    match s.rfind('@') {
        Some(i) if i > 0 => (s[..i].to_string(), Some(s[i + 1..].to_string())),
        _ => (s.to_string(), None),
    }
}

fn split_release_path(s: &str) -> (Option<String>, String) {

    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() >= 2 {
        (Some(parts[0].to_string()), parts[1..].join("/"))
    } else {
        (None, s.to_string())
    }
}

pub fn parse(raw: &str) -> Result<Spec> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(anyhow!("empty package spec (hint: quote '$pkg'/'#pkg' so shell doesn't eat them)"));
    }

    if let Some(rest) = s.strip_prefix('%') {
        if rest.is_empty() {
            return Err(anyhow!("`%` needs a name: `%yay`"));
        }
        let (name, version) = split_ver(rest);
        return Ok(Spec::Aur { name, version });
    }
    if let Some(rest) = s.strip_prefix('@') {

        let (path, git_ref) = split_ref(rest);
        let mut it = path.splitn(2, '/');
        let owner = it.next().unwrap_or("").to_string();
        let repo = it.next().ok_or_else(|| anyhow!("`@{rest}` needs `owner/repo`"))?.to_string();
        if owner.is_empty() || repo.is_empty() {
            return Err(anyhow!("`@{rest}` needs `owner/repo`"));
        }
        return Ok(Spec::Github { owner, repo, git_ref });
    }
    if let Some(rest) = s.strip_prefix('$') {
        if rest.is_empty() {
            return Err(anyhow!("`$pkg` was empty — did shell expand it? quote: `'$pkg'` or use `deb:{rest}`"));
        }
        let (relpath, ver) = match rest.rfind('=') {
            Some(i) => (rest[..i].to_string(), Some(rest[i + 1..].to_string())),
            None => (rest.to_string(), None),
        };
        let (release, name) = split_release_path(&relpath);
        return Ok(Spec::Debian { release, name, version: ver });
    }
    if let Some(rest) = s.strip_prefix('#') {
        if rest.is_empty() {
            return Err(anyhow!("`#pkg` was empty — quote it: `'#pkg'` or use `fedora:`"));
        }
        let (relpath, ver) = match rest.rfind('=') {
            Some(i) => (rest[..i].to_string(), Some(rest[i + 1..].to_string())),
            None => (rest.to_string(), None),
        };
        let (release, name) = split_release_path(&relpath);
        return Ok(Spec::Fedora { release, name, version: ver });
    }

    if s.starts_with("https://") || s.starts_with("http://") || s.starts_with("ssh://") || s.starts_with("git@") {

        let http = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
        if http.and_then(|s| s.split(['?', '#']).next()?.split_once('/'))
            .is_some_and(|(_, path)| path.to_ascii_lowercase().ends_with(".exe")) {
            return Ok(Spec::Wine { installer: s.into(), remote: true });
        }
        if crate::source::url_kind(s) != crate::source::UrlKind::Git {
            return Ok(Spec::Url { url: s.to_string(), git_ref: None });
        }
        if (s.starts_with("https://") || s.starts_with("git@")) && s.rfind('@').map_or(false, |i| i > 8 && !s[..i].contains(' ') && !s.ends_with(".gz") && !s.ends_with(".xz") && !s.ends_with(".zst")) {

            let at = s.rfind('@').unwrap();
            let after = &s[at + 1..];
            if !after.contains('/') && !after.contains(':') && !after.is_empty() {
                return Ok(Spec::Url { url: s[..at].to_string(), git_ref: Some(after.to_string()) });
            }
        }
        return Ok(Spec::Url { url: s.to_string(), git_ref: None });
    }

    let path = std::path::Path::new(s);
    if (!s.contains(':') || path.is_file()) && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return Ok(Spec::Wine { installer: s.into(), remote: false });
    }
    if (!s.contains(':') || path.is_file()) && crate::release::is_release(s) {
        return Ok(Spec::LocalFile { path: s.to_string() });
    }
    if crate::convert::kind_of(std::path::Path::new(s)) != "unknown" || s.ends_with(".pkg.tar.zst") {
        return Ok(Spec::LocalFile { path: s.to_string() });
    }

    if let Some(rest) = s.strip_prefix("aur:") {
        let (name, version) = split_ver(rest);
        if name.is_empty() {
            return Err(anyhow!("`aur:` needs a name"));
        }
        return Ok(Spec::Aur { name, version });
    }
    if let Some(rest) = s.strip_prefix("gh:") {
        let (path, git_ref) = split_ref(rest);
        let mut it = path.splitn(2, '/');
        let (owner, repo) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
        if owner.is_empty() || repo.is_empty() {
            return Err(anyhow!("`gh:` needs `owner/repo`"));
        }
        return Ok(Spec::Github { owner, repo, git_ref });
    }
    if let Some(rest) = s.strip_prefix("bb:") {
        let (path, git_ref) = split_ref(rest);
        let mut it = path.splitn(2, '/');
        let (owner, repo) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
        if owner.is_empty() || repo.is_empty() {
            return Err(anyhow!("`bb:` needs `owner/repo`"));
        }
        return Ok(Spec::Bitbucket { owner, repo, git_ref });
    }
    if let Some(rest) = s.strip_prefix("gl:") {

        let (path, git_ref) = split_ref(rest);

        if let Some(colon) = path.find(':') {
            let (maybe_host, restp) = (&path[..colon], &path[colon + 1..]);
            if maybe_host.contains('.') && !restp.is_empty() {
                return Ok(Spec::Gitlab { host: maybe_host.to_string(), path: restp.to_string(), git_ref });
            }
        }
        return Ok(Spec::Gitlab { host: "gitlab.com".to_string(), path, git_ref });
    }
    if let Some(rest) = s.strip_prefix("cb:") {
        let (path, git_ref) = split_ref(rest);
        let mut it = path.splitn(2, '/');
        let (owner, repo) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
        if owner.is_empty() || repo.is_empty() {
            return Err(anyhow!("`cb:` needs `owner/repo`"));
        }
        return Ok(Spec::Codeberg { owner, repo, git_ref });
    }
    if let Some(rest) = s.strip_prefix("srht:") {
        let (path, git_ref) = split_ref(rest);
        let mut it = path.splitn(2, '/');
        let (user, repo) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
        if user.is_empty() || repo.is_empty() {
            return Err(anyhow!("`srht:` needs `~user/repo`"));
        }
        return Ok(Spec::Sourcehut { user, repo, git_ref });
    }
    for p in ["deb:", "debian:", "ubuntu:", "apt:"] {
        if let Some(rest) = s.strip_prefix(p) {
            let (relpath, version) = match rest.rfind('=') {
                Some(i) => (rest[..i].to_string(), Some(rest[i + 1..].to_string())),
                None => (rest.to_string(), None),
            };
            let (release, name) = split_release_path(&relpath);
            if name.is_empty() {
                return Err(anyhow!("`{p}` needs a package name"));
            }
            return Ok(Spec::Debian { release, name, version });
        }
    }
    for p in ["fedora:", "dnf:", "rpm:"] {
        if let Some(rest) = s.strip_prefix(p) {
            let (relpath, version) = match rest.rfind('=') {
                Some(i) => (rest[..i].to_string(), Some(rest[i + 1..].to_string())),
                None => (rest.to_string(), None),
            };
            let (release, name) = split_release_path(&relpath);
            if name.is_empty() {
                return Err(anyhow!("`{p}` needs a package name"));
            }
            return Ok(Spec::Fedora { release, name, version });
        }
    }

    if !s.contains("://") && !s.contains(' ') {
        if let Some(ci) = s.find(':') {
            let prefix = &s[..ci];
            let rest = &s[ci + 1..];
            let is_ident = !prefix.is_empty()
                && prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
                && !prefix.contains('/');
            if is_ident && !rest.is_empty() {
                const KNOWN: &[&str] = &[
                    "aur", "gh", "bb", "gl", "cb", "srht", "deb", "debian", "ubuntu", "apt",
                    "fedora", "dnf", "rpm",
                ];
                if !KNOWN.contains(&prefix) {
                    let hint = match prefix {
                        "git" | "github" => format!(
                            "did you mean `gh:{rest}` (github), `gl:{rest}` (gitlab), or a full URL `https://github.com/{rest}`?"
                        ),
                        "gitlab" => format!("did you mean `gl:{rest}`?"),
                        "bitbucket" | "bbq" => format!("did you mean `bb:{rest}`?"),
                        "codeberg" => format!("did you mean `cb:{rest}`?"),
                        "sourcehut" | "srht2" => format!("did you mean `srht:{rest}`?"),
                        "apt" => format!("`apt:` is valid — this error is a bug, please report it"),
                        _ => format!(
                            "valid prefixes: aur:, gh:, bb:, gl:, cb:, srht:, deb:, fedora: (or full https:// / git@ URL)"
                        ),
                    };
                    return Err(anyhow!("unknown source prefix `{prefix}:` — {hint}"));
                }
            }
        }
    }

    if s.contains('/') && !s.contains(' ') && !s.contains("://") {
        let (path, git_ref) = split_ref(s);
        let segs: Vec<&str> = path.split('/').collect();
        if segs.len() == 2 && !segs[0].is_empty() && !segs[1].is_empty() && !s.ends_with('/') {
            return Ok(Spec::Github {
                owner: segs[0].to_string(),
                repo: segs[1].to_string(),
                git_ref,
            });
        }
    }

    let (name, version) = split_ver(s);
    if name.is_empty() {
        return Err(anyhow!("empty package name"));
    }
    Ok(Spec::Official { name, version })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigils() {
        assert_eq!(parse("%yay").unwrap(), Spec::Aur { name: "yay".into(), version: None });
        assert_eq!(
            parse("@u/r@v1").unwrap(),
            Spec::Github { owner: "u".into(), repo: "r".into(), git_ref: Some("v1".into()) }
        );
        assert_eq!(
            parse("$curl").unwrap(),
            Spec::Debian { release: None, name: "curl".into(), version: None }
        );
        assert_eq!(
            parse("#htop").unwrap(),
            Spec::Fedora { release: None, name: "htop".into(), version: None }
        );
    }

    #[test]
    fn prefixes() {
        assert_eq!(parse("aur:yay").unwrap(), Spec::Aur { name: "yay".into(), version: None });
        assert_eq!(
            parse("gh:a/b@main").unwrap(),
            Spec::Github { owner: "a".into(), repo: "b".into(), git_ref: Some("main".into()) }
        );
        assert_eq!(
            parse("gl:grp/proj").unwrap(),
            Spec::Gitlab { host: "gitlab.com".into(), path: "grp/proj".into(), git_ref: None }
        );
        assert_eq!(
            parse("gl:example.com:grp/proj").unwrap(),
            Spec::Gitlab { host: "example.com".into(), path: "grp/proj".into(), git_ref: None }
        );
        assert_eq!(
            parse("deb:jammy/htop").unwrap(),
            Spec::Debian { release: Some("jammy".into()), name: "htop".into(), version: None }
        );
        assert_eq!(
            parse("fedora:40/ripgrep").unwrap(),
            Spec::Fedora { release: Some("40".into()), name: "ripgrep".into(), version: None }
        );
        assert!(matches!(parse("https://github.com/a/b").unwrap(), Spec::Url { .. }));
        assert!(matches!(parse("./foo.deb").unwrap(), Spec::LocalFile { .. }));
        assert_eq!(
            parse("vim").unwrap(),
            Spec::Official { name: "vim".into(), version: None }
        );
    }

    #[test]
    fn release_files_and_urls() {
        for file in ["Example.AppImage", "./Mixed Case.APPIMAGE", "/tmp/tool.tar.gz", "dist/tool.tgz"] {
            assert_eq!(parse(file).unwrap(), Spec::LocalFile { path: file.into() });
        }
        let url = "https://example.org/Example-1.2.AppImage?channel=a@b#download";
        assert_eq!(parse(url).unwrap(), Spec::Url { url: url.into(), git_ref: None });
        assert_eq!(crate::release::package_name(url).unwrap(), "example");
        assert!(matches!(parse("gh:owner/tool.tar.gz").unwrap(), Spec::Github { .. }));
    }

    #[test]
    fn unknown_prefix() {
        assert!(parse("git:paru").is_err());
        assert!(parse("git:paru/paru").is_err());
        assert!(parse("github:u/r").is_err());

        assert!(matches!(parse("gh:u/r").unwrap(), Spec::Github { .. }));
        assert!(matches!(parse("gl:g/p").unwrap(), Spec::Gitlab { .. }));
    }
}
