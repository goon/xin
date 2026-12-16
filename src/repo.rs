use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn is_flake_root(dir: &Path) -> bool {
    dir.join("flake.nix").is_file()
}

fn absolutize(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSource {
    Flag,
    Saved,
    System,
    Walkup,
}

impl RepoSource {
    pub fn label(&self) -> &'static str {
        match self {
            RepoSource::Flag => "--repo",
            RepoSource::Saved => "saved",
            RepoSource::System => "system",
            RepoSource::Walkup => "walk-up",
        }
    }
}

pub struct ResolvedRepo {
    pub root: PathBuf,
    pub source: RepoSource,
}

pub fn saved_repo_file() -> PathBuf {
    let config_home = match std::env::var("XDG_CONFIG_HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        }
    };
    config_home.join("xin").join("repo")
}

pub fn load_saved_repo() -> Option<PathBuf> {
    load_saved_at(&saved_repo_file())
}

/// Declarative system-wide repo written by the NixOS module
/// (`programs.xin.repo`); lower precedence than a per-user saved repo.
pub fn system_repo_file() -> PathBuf {
    PathBuf::from("/etc/xin/repo")
}

pub fn load_system_repo() -> Option<PathBuf> {
    load_saved_at(&system_repo_file())
}

fn load_saved_at(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let path = PathBuf::from(text.trim());
    (!path.as_os_str().is_empty()).then_some(path)
}

pub fn save_repo(root: &Path) -> Result<PathBuf, String> {
    save_repo_at(&saved_repo_file(), root)
}

fn save_repo_at(file: &Path, root: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(file, format!("{}\n", root.display()))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(file.to_path_buf())
}

pub fn clear_saved_repo() -> Result<bool, String> {
    clear_saved_at(&saved_repo_file())
}

fn clear_saved_at(file: &Path) -> Result<bool, String> {
    if file.exists() {
        std::fs::remove_file(file).map_err(|e| format!("cannot remove {}: {e}", file.display()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    if p == "~" {
        PathBuf::from(home)
    } else if let Some(rest) = p.strip_prefix("~/") {
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(p)
    }
}

pub fn validate_repo(path: &Path) -> Result<PathBuf, String> {
    let mut dir = absolutize(path);
    loop {
        if is_flake_root(&dir) {
            return Ok(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    Err(format!(
        "{} is not inside a flake (no flake.nix at or above it)",
        path.display()
    ))
}

pub fn find_candidate() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if is_flake_root(&dir) {
            return Some(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            if bin.file_name().map(|n| n == "bin").unwrap_or(false) {
                if let Some(pkg) = bin.parent().map(Path::to_path_buf) {
                    if is_flake_root(&pkg) {
                        return Some(pkg);
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_with(
    explicit: Option<&Path>,
    saved: Option<PathBuf>,
    system: Option<PathBuf>,
    candidate: Option<PathBuf>,
) -> Result<ResolvedRepo, String> {
    if let Some(p) = explicit {
        let root = absolutize(p);
        if is_flake_root(&root) {
            return Ok(ResolvedRepo {
                root,
                source: RepoSource::Flag,
            });
        }
        return Err(format!("--repo {} has no flake.nix", root.display()));
    }
    if let Some(saved) = saved {
        let root = absolutize(&saved);
        if is_flake_root(&root) {
            return Ok(ResolvedRepo {
                root,
                source: RepoSource::Saved,
            });
        }
        return Err(format!(
            "saved repo {} has no flake.nix (stale declaration? run: xin repo set <path>)",
            root.display()
        ));
    }
    if let Some(system) = system {
        let root = absolutize(&system);
        if is_flake_root(&root) {
            return Ok(ResolvedRepo {
                root,
                source: RepoSource::System,
            });
        }
        return Err(format!(
            "system repo {} has no flake.nix (fix programs.xin.repo or remove {})",
            root.display(),
            system_repo_file().display()
        ));
    }
    if let Some(candidate) = candidate {
        if is_flake_root(&candidate) {
            return Ok(ResolvedRepo {
                root: candidate,
                source: RepoSource::Walkup,
            });
        }
    }
    Err(format!(
        "no repo declared yet; run xin repo set <path> to save one to {}",
        saved_repo_file().display()
    ))
}

pub fn resolve_repo(explicit: Option<&Path>) -> Result<ResolvedRepo, String> {
    resolve_with(
        explicit,
        load_saved_repo(),
        load_system_repo(),
        find_candidate(),
    )
}

pub fn parse_host_names(json: &str) -> Vec<String> {
    match serde_json::from_str::<Vec<String>>(json) {
        Ok(mut v) => {
            v.sort();
            v.dedup();
            v
        }
        Err(_) => Vec::new(),
    }
}

/// Host names are the keys of the flake's `nixosConfigurations`
/// output — the one place every NixOS flake must declare them.
/// `attrNames` does not force the configuration bodies, so this is
/// cheap. Any failure (no such output, broken flake) yields empty.
pub fn discover_hosts(root: &Path) -> Vec<String> {
    let out = Command::new("nix")
        .args([
            "eval",
            "--json",
            ".#nixosConfigurations",
            "--apply",
            "cfg: builtins.attrNames cfg",
        ])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => parse_host_names(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

pub fn hostname() -> Option<String> {
    let s = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    let name = s.trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("xin-test-{}-{tag}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(root: &Path, rel: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    fn fixture(tag: &str) -> PathBuf {
        let root = temp_root(tag);
        touch(&root, "flake.nix");
        touch(&root, "hosts/desktop/default.nix");
        root
    }

    #[test]
    fn parse_host_names_sorts_dedups_and_tolerates_garbage() {
        assert_eq!(
            parse_host_names(r#"["sandbox","desktop","desktop"]"#),
            vec!["desktop", "sandbox"]
        );
        assert!(parse_host_names("not json").is_empty());
        assert!(parse_host_names("{}").is_empty());
        assert!(parse_host_names("[]").is_empty());
    }

    #[test]
    fn resolve_explicit_validates_flake() {
        let root = fixture("resolve");
        assert_eq!(resolve_repo(Some(&root)).unwrap().root, root);
        let bad = root.join("nope");
        assert!(resolve_repo(Some(&bad)).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_order_flag_saved_system_walkup() {
        let root = fixture("a");
        let other = fixture("b");
        let r = resolve_with(
            Some(&root),
            Some(other.clone()),
            Some(other.clone()),
            Some(other.clone()),
        )
        .unwrap();
        assert_eq!((r.root, r.source), (root.clone(), RepoSource::Flag));
        let r = resolve_with(
            None,
            Some(other.clone()),
            Some(root.clone()),
            Some(root.clone()),
        )
        .unwrap();
        assert_eq!((r.root, r.source), (other.clone(), RepoSource::Saved));
        let r = resolve_with(None, None, Some(other.clone()), Some(root.clone())).unwrap();
        assert_eq!((r.root, r.source), (other.clone(), RepoSource::System));
        let r = resolve_with(None, None, None, Some(root.clone())).unwrap();
        assert_eq!((r.root, r.source), (root.clone(), RepoSource::Walkup));
        let e = resolve_with(None, None, None, None).err().unwrap();
        assert!(e.contains("no repo declared"), "{e}");
        for d in [&root, &other] {
            std::fs::remove_dir_all(d).ok();
        }
    }

    #[test]
    fn resolve_stale_saved_is_an_error_not_a_fallback() {
        let root = fixture("stale");
        let stale = root.join("gone");
        let e = resolve_with(None, Some(stale), None, Some(root.clone()))
            .err()
            .unwrap();
        assert!(e.contains("xin repo set"), "{e}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_stale_system_is_an_error_not_a_fallback() {
        let root = fixture("stale-sys");
        let stale = root.join("gone");
        let e = resolve_with(None, None, Some(stale), Some(root.clone()))
            .err()
            .unwrap();
        assert!(e.contains("programs.xin.repo"), "{e}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn validate_repo_walks_up_from_subdir() {
        let root = fixture("val");
        let sub = root.join("hosts/desktop");
        assert_eq!(validate_repo(&sub).unwrap(), root);
        let outside = temp_root("val-outside");
        assert!(validate_repo(&outside.join("no/such/place")).is_err());
        std::fs::remove_dir_all(&outside).ok();
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn saved_repo_round_trip() {
        let root = fixture("save");
        let file = root.join("cfg/xin/repo");
        assert!(load_saved_at(&file).is_none());
        save_repo_at(&file, &root).unwrap();
        assert_eq!(load_saved_at(&file), Some(root.clone()));
        assert!(clear_saved_at(&file).unwrap());
        assert!(!clear_saved_at(&file).unwrap());
        std::fs::remove_dir_all(&root).ok();
    }
}
