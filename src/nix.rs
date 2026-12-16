use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn which(cmd: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(cmd);
        if let Ok(meta) = std::fs::metadata(&cand) {
            if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                return Some(cand);
            }
        }
    }
    None
}

/// Input names declared in <root>/flake.lock, if readable.
pub fn flake_inputs(root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(root.join("flake.lock")) else {
        return Vec::new();
    };
    let Ok(lock) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(inputs) = lock["nodes"]["root"]["inputs"].as_object() else {
        return Vec::new();
    };
    inputs.keys().cloned().collect()
}

/// `--inputs-from <root>` only when the flake actually declares a
/// `nixpkgs` input to pin against; otherwise bare refs resolve via
/// the registry, like plain `nix run nixpkgs#<pkg>`.
pub fn inputs_from_args(root: Option<&Path>) -> Vec<String> {
    match root {
        Some(r) if flake_inputs(r).iter().any(|i| i == "nixpkgs") => {
            vec!["--inputs-from".into(), r.to_string_lossy().into_owned()]
        }
        _ => Vec::new(),
    }
}

pub fn search_packages(root: Option<&Path>) -> Result<serde_json::Value, String> {
    let mut args: Vec<String> = vec!["search".into(), "--json".into()];
    args.extend(inputs_from_args(root));
    args.push("nixpkgs".into());
    args.push("^".into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = Command::new("nix")
        .args(&refs)
        .current_dir(root.unwrap_or(Path::new(".")))
        .output()
        .map_err(|e| format!("cannot run nix: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("nix search failed");
        return Err(format!("nix search failed: {}", msg.trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cannot parse nix search output: {e}"))
}

pub fn eval_drvpath(root: &Path, host: &str) -> Result<(), String> {
    let attr = format!(r#".#nixosConfigurations."{host}".config.system.build.toplevel.drvPath"#);
    let status = Command::new("nix")
        .args(["eval", "--raw", &attr])
        .current_dir(root)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("cannot run nix: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("evaluation of host '{host}' failed"))
    }
}

pub fn run_status(program: &str, args: &[&str], cwd: &Path) -> Result<i32, String> {
    let status = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .status()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    Ok(status.code().unwrap_or(1))
}

pub fn exec(program: &str, args: &[String], cwd: &Path) -> String {
    let err = Command::new(program).args(args).current_dir(cwd).exec();
    format!("cannot run {program}: {err}")
}

/// Run a command inheriting stderr (and stdin) while capturing stdout.
/// Returns (exit code, stdout bytes). Used for `rom`/`nix build
/// --print-out-paths`, where stdout must stay machine-readable.
pub fn run_capture_stdout(
    program: &str,
    args: &[String],
    cwd: &Path,
) -> Result<(i32, Vec<u8>), String> {
    use std::io::Read;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    let mut out = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut out);
    }
    let status = child
        .wait()
        .map_err(|e| format!("cannot wait for {program}: {e}"))?;
    Ok((status.code().unwrap_or(1), out))
}

fn find_in(path_var: &std::ffi::OsStr, cmd: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_var) {
        let cand = dir.join(cmd);
        if let Ok(meta) = std::fs::metadata(&cand) {
            if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                return Some(cand);
            }
        }
    }
    None
}

/// First elevation program on PATH, in nh's probe order.
pub fn find_elevation_in(path_var: &std::ffi::OsStr) -> Option<PathBuf> {
    ["doas", "sudo", "run0", "pkexec"]
        .iter()
        .find_map(|name| find_in(path_var, name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elevation {
    Root,
    Program(PathBuf),
}

/// Resolve elevation and, for sudo/doas, authenticate now so the following
/// elevated command(s) start with a fresh timestamp.
pub fn prepare_elevation() -> Result<Elevation, String> {
    if unsafe { libc::geteuid() } == 0 {
        return Ok(Elevation::Root);
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return Err("no PATH to find an elevation program (sudo/run0/doas/pkexec)".into());
    };
    let Some(prog) = find_elevation_in(&path_var) else {
        return Err(
            "no elevation program found (tried doas, sudo, run0, pkexec); \
             run as root or install sudo"
                .into(),
        );
    };
    match prog.file_name().and_then(|n| n.to_str()) {
        Some("sudo") => {
            let st = Command::new(&prog)
                .arg("-v")
                .status()
                .map_err(|e| format!("cannot run {}: {e}", prog.display()))?;
            if !st.success() {
                return Err("sudo authentication failed".into());
            }
        }
        Some("doas") => {
            let st = Command::new(&prog)
                .arg("true")
                .status()
                .map_err(|e| format!("cannot run {}: {e}", prog.display()))?;
            if !st.success() {
                return Err("doas authentication failed".into());
            }
        }
        _ => {}
    }
    Ok(Elevation::Program(prog))
}

/// (program, args) to spawn for running `target` under `elev`.
pub fn elevation_argv(elev: &Elevation, target: &Path, args: &[String]) -> (String, Vec<String>) {
    match elev {
        Elevation::Root => (target.to_string_lossy().into_owned(), args.to_vec()),
        Elevation::Program(prog) => {
            let mut argv: Vec<String> = Vec::new();
            // ponytail: run0 needs --pty-late or it chowns the user's tty to root
            if prog.file_name().and_then(|n| n.to_str()) == Some("run0") {
                argv.push("--pty-late".into());
            }
            argv.push(target.to_string_lossy().into_owned());
            argv.extend(args.iter().cloned());
            (prog.to_string_lossy().into_owned(), argv)
        }
    }
}

pub fn run_elevated(
    elev: &Elevation,
    target: &Path,
    args: &[String],
    cwd: &Path,
) -> Result<i32, String> {
    let (prog, argv) = elevation_argv(elev, target, args);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    run_status(&prog, &refs, cwd)
}

/// Remove files in one elevated `rm` invocation (absolute rm from PATH).
pub fn remove_files_elevated(elev: &Elevation, paths: &[PathBuf]) -> Result<i32, String> {
    if paths.is_empty() {
        return Ok(0);
    }
    let rm = which("rm").unwrap_or_else(|| PathBuf::from("rm"));
    let mut args: Vec<String> = vec!["--".into()];
    args.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
    run_elevated(elev, &rm, &args, Path::new("."))
}

/// argv registering `toplevel` as a new system profile generation.
pub fn set_system_profile_args(toplevel: &Path) -> Vec<String> {
    vec![
        "-p".into(),
        system_profile_dir()
            .join("system")
            .to_string_lossy()
            .into_owned(),
        "--set".into(),
        toplevel.to_string_lossy().into_owned(),
    ]
}

/// argv switching the system profile to an existing generation.
pub fn switch_generation_args(number: u64) -> Vec<String> {
    vec![
        "-p".into(),
        system_profile_dir()
            .join("system")
            .to_string_lossy()
            .into_owned(),
        "--switch-generation".into(),
        number.to_string(),
    ]
}

pub fn set_system_profile(elev: &Elevation, toplevel: &Path, cwd: &Path) -> Result<i32, String> {
    let prog = which("nix-env").unwrap_or_else(|| PathBuf::from("nix-env"));
    run_elevated(elev, &prog, &set_system_profile_args(toplevel), cwd)
}

pub fn switch_system_generation(elev: &Elevation, number: u64, cwd: &Path) -> Result<i32, String> {
    let prog = which("nix-env").unwrap_or_else(|| PathBuf::from("nix-env"));
    run_elevated(elev, &prog, &switch_generation_args(number), cwd)
}

pub fn toplevel_attr(host: &str) -> String {
    format!(r#".#nixosConfigurations."{host}".config.system.build.toplevel"#)
}

/// argv for `rom build <attr> -- --print-out-paths <extra>`.
pub fn rom_build_args(attr: &str, extra: &[String]) -> Vec<String> {
    let mut argv = vec![
        "build".to_string(),
        attr.to_string(),
        "--".to_string(),
        "--print-out-paths".to_string(),
    ];
    argv.extend(extra.iter().cloned());
    argv
}

/// argv for `nix build <attr> --print-out-paths <extra>`.
pub fn nix_build_args(attr: &str, extra: &[String]) -> Vec<String> {
    let mut argv = vec![
        "build".to_string(),
        attr.to_string(),
        "--print-out-paths".to_string(),
    ];
    argv.extend(extra.iter().cloned());
    argv
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generation {
    pub number: u64,
    /// The `system-<n>-link` (or `<base>-<n>-link`) symlink.
    pub link: PathBuf,
    /// Canonical target of `link`.
    pub target: PathBuf,
    /// Link mtime as epoch seconds.
    pub modified: u64,
    pub current: bool,
    pub nixos_version: String,
}

pub fn epoch_secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "YYYY-MM-DD HH:MM" in local time.
pub fn format_local(secs: u64) -> String {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return secs.to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

/// Parse `<base>-<digits>-link` into (base, number).
pub fn parse_generation_link(name: &str) -> Option<(String, u64)> {
    let stem = name.strip_suffix("-link")?;
    let (base, num) = stem.rsplit_once('-')?;
    if base.is_empty() {
        return None;
    }
    num.parse::<u64>().ok().map(|n| (base.to_string(), n))
}

/// Is `gen` the generation `dir/base` currently points at?
/// (Re-reads the symlink; used again just before deletion.)
pub fn is_current_now(dir: &Path, base: &str, gen: &Generation) -> bool {
    let Ok(target) = std::fs::read_link(dir.join(base)) else {
        return false;
    };
    let gen_name = gen.link.file_name().and_then(|n| n.to_str());
    target.file_name().and_then(|n| n.to_str()) == gen_name && gen_name.is_some()
}

/// All generations of profile `dir/base`, ascending by number.
pub fn list_profile_generations(dir: &Path, base: &str) -> Vec<Generation> {
    let prefix = format!("{base}-");
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(num) = rest.strip_suffix("-link") else {
            continue;
        };
        let Ok(number) = num.parse::<u64>() else {
            continue;
        };
        let Ok(target) = std::fs::canonicalize(&path) else {
            continue;
        };
        let modified = path
            .symlink_metadata()
            .and_then(|m| m.modified())
            .map(epoch_secs)
            .unwrap_or(0);
        let nixos_version = std::fs::read_to_string(target.join("nixos-version"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let current = std::fs::read_link(dir.join(base))
            .ok()
            .and_then(|t| t.file_name().map(|n| n.to_string_lossy().into_owned()))
            .as_deref()
            == Some(name);
        out.push(Generation {
            number,
            link: path,
            target,
            modified,
            current,
            nixos_version,
        });
    }
    out.sort_by_key(|g| g.number);
    out
}

pub fn system_profile_dir() -> PathBuf {
    PathBuf::from("/nix/var/nix/profiles")
}

pub fn list_system_generations() -> Vec<Generation> {
    list_profile_generations(&system_profile_dir(), "system")
}

#[derive(Debug, Clone)]
pub struct CleanProfile {
    pub dir: PathBuf,
    pub base: String,
    pub generations: Vec<Generation>,
}

fn profile_bases(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let is_link = path
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(target) = std::fs::read_link(&path) else {
            continue;
        };
        let Some(tname) = target.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some((base, _)) = parse_generation_link(tname) {
            if base == name {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out
}

fn xdg_profiles_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("XDG_STATE_HOME") {
        if !v.is_empty() {
            return Some(PathBuf::from(v).join("nix").join("profiles"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("nix")
            .join("profiles"),
    )
}

/// Every profile (system, per-user, current user's XDG) with generations.
pub fn discover_clean_profiles() -> Vec<CleanProfile> {
    let mut dirs: Vec<PathBuf> = vec![system_profile_dir()];
    let per_user = system_profile_dir().join("per-user");
    if let Ok(rd) = std::fs::read_dir(&per_user) {
        for entry in rd.flatten() {
            if entry.path().is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    if let Some(xdg) = xdg_profiles_dir() {
        dirs.push(xdg);
    }
    let mut out = Vec::new();
    for dir in dirs {
        for base in profile_bases(&dir) {
            let generations = list_profile_generations(&dir, &base);
            if !generations.is_empty() {
                out.push(CleanProfile {
                    dir: dir.clone(),
                    base,
                    generations,
                });
            }
        }
    }
    out
}

/// Parse durations like `7d`, `4d`, `12h`, `1w2d`, or bare seconds.
pub fn parse_duration(s: &str) -> Result<u64, String> {
    let err = || format!("invalid duration '{s}' (try 7d, 4d, 12h, 30m)");
    if s.is_empty() {
        return Err(err());
    }
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let mut total: u64 = 0;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            let mult: u64 = match c {
                's' => 1,
                'm' => 60,
                'h' => 3_600,
                'd' => 86_400,
                'w' => 604_800,
                'y' => 31_536_000,
                _ => return Err(err()),
            };
            let n: u64 = num.parse().map_err(|_| err())?;
            total = total
                .checked_add(n.checked_mul(mult).ok_or_else(err)?)
                .ok_or_else(err)?;
            num.clear();
        }
    }
    if !num.is_empty() {
        return Err(err());
    }
    Ok(total)
}

/// Generations to delete: everything except the newest `keep`
/// (at least 1), the current generation, and anything at most
/// `keep_since` seconds old at `now`.
pub fn plan_deletions(
    gens: &[Generation],
    keep: usize,
    keep_since: Option<u64>,
    now: u64,
) -> Vec<Generation> {
    let keep = keep.max(1);
    let mut desc: Vec<&Generation> = gens.iter().collect();
    desc.sort_by_key(|g| std::cmp::Reverse(g.number));
    let kept: Vec<u64> = desc.iter().take(keep).map(|g| g.number).collect();
    let mut out: Vec<Generation> = Vec::new();
    for g in gens {
        if g.current || kept.contains(&g.number) {
            continue;
        }
        if let Some(since) = keep_since {
            if now.saturating_sub(g.modified) <= since {
                continue;
            }
        }
        out.push(g.clone());
    }
    out.sort_by_key(|g| g.number);
    out
}

pub fn git_info(root: &Path) -> Option<(String, bool)> {
    let branch_out = Command::new("git")
        .args([
            "-C",
            &root.to_string_lossy()[..],
            "branch",
            "--show-current",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !branch_out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&branch_out.stdout)
        .trim()
        .to_string();
    let status_out = Command::new("git")
        .args(["-C", &root.to_string_lossy()[..], "status", "--porcelain"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let dirty = !status_out.stdout.is_empty();
    Some((branch, dirty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("xin-test-{}-nix-{tag}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_exe(dir: &Path, name: &str) {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn elevation_probe_order_and_missing() {
        let root = temp_root("elev");
        let bindir = root.join("bin");
        std::fs::create_dir_all(&bindir).unwrap();
        // only sudo + run0 present: sudo wins after absent doas
        fake_exe(&bindir, "sudo");
        fake_exe(&bindir, "run0");
        let path_var = std::env::join_paths([&bindir]).unwrap();
        assert_eq!(find_elevation_in(&path_var), Some(bindir.join("sudo")));
        // doas beats sudo
        fake_exe(&bindir, "doas");
        assert_eq!(find_elevation_in(&path_var), Some(bindir.join("doas")));
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let empty_var = std::env::join_paths([&empty]).unwrap();
        assert_eq!(find_elevation_in(&empty_var), None);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn elevation_argv_run0_pty_and_root() {
        let target = Path::new("/nix/store/x-system/bin/switch-to-configuration");
        let args = vec!["switch".to_string()];
        let (prog, argv) = elevation_argv(
            &Elevation::Program(PathBuf::from("/run/bin/run0")),
            target,
            &args,
        );
        assert_eq!(prog, "/run/bin/run0");
        assert_eq!(argv[0], "--pty-late");
        assert!(argv[1].ends_with("switch-to-configuration"));
        assert_eq!(argv[2], "switch");
        let (prog, argv) = elevation_argv(&Elevation::Root, target, &args);
        assert!(prog.ends_with("switch-to-configuration"));
        assert_eq!(argv, vec!["switch".to_string()]);
    }

    #[test]
    fn system_profile_argv() {
        let profile = "/nix/var/nix/profiles/system";
        assert_eq!(
            set_system_profile_args(Path::new("/nix/store/x-system")),
            vec!["-p", profile, "--set", "/nix/store/x-system"]
        );
        assert_eq!(
            switch_generation_args(281),
            vec!["-p", profile, "--switch-generation", "281"]
        );
    }

    #[test]
    fn inputs_from_args_only_when_nixpkgs_input_declared() {
        let root = temp_root("inputsfrom");
        assert!(inputs_from_args(Some(&root)).is_empty());
        assert!(inputs_from_args(None).is_empty());
        std::fs::write(
            root.join("flake.lock"),
            r#"{"nodes":{"root":{"inputs":{"nixpkgs":"nixpkgs"}}}}"#,
        )
        .unwrap();
        assert_eq!(
            inputs_from_args(Some(&root)),
            vec!["--inputs-from", &root.to_string_lossy()]
        );
        std::fs::write(
            root.join("flake.lock"),
            r#"{"nodes":{"root":{"inputs":{"nixpkgs-unstable":"nixpkgs"}}}}"#,
        )
        .unwrap();
        assert!(inputs_from_args(Some(&root)).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn build_argv_shapes() {
        let attr = toplevel_attr("desktop");
        assert_eq!(
            attr,
            r#".#nixosConfigurations."desktop".config.system.build.toplevel"#
        );
        let extra = vec!["--impure".to_string()];
        assert_eq!(
            rom_build_args(&attr, &extra),
            vec![
                "build",
                attr.as_str(),
                "--",
                "--print-out-paths",
                "--impure"
            ]
        );
        assert_eq!(
            nix_build_args(&attr, &extra),
            vec!["build", attr.as_str(), "--print-out-paths", "--impure"]
        );
    }

    fn gen(number: u64, modified: u64, current: bool) -> Generation {
        Generation {
            number,
            link: PathBuf::from(format!("system-{number}-link")),
            target: PathBuf::from(format!("/nix/store/x-system-{number}")),
            modified,
            current,
            nixos_version: String::new(),
        }
    }

    #[test]
    fn plan_deletions_keep_current_and_since() {
        let now = 1_000_000;
        // ages: gen1 oldest (600s) .. gen6 newest (100s); current = gen2
        let gens: Vec<Generation> = (1..=6)
            .map(|n| gen(n, now - (7 - n) * 100, n == 2))
            .collect();
        // keep newest 2 (6,5) + current (2); delete 1,3,4
        let del: Vec<u64> = plan_deletions(&gens, 2, None, now)
            .iter()
            .map(|g| g.number)
            .collect();
        assert_eq!(del, vec![1, 3, 4]);
        // keep-since 250s also keeps gen5 (200s) + gen6 (100s); delete 1,3,4
        let del: Vec<u64> = plan_deletions(&gens, 1, Some(250), now)
            .iter()
            .map(|g| g.number)
            .collect();
        assert_eq!(del, vec![1, 3, 4]);
        // keep=0 still keeps newest + current
        let del: Vec<u64> = plan_deletions(&gens, 0, None, now)
            .iter()
            .map(|g| g.number)
            .collect();
        assert_eq!(del, vec![1, 3, 4, 5]);
    }

    #[test]
    fn parse_duration_cases() {
        assert_eq!(parse_duration("7d").unwrap(), 7 * 86_400);
        assert_eq!(parse_duration("12h").unwrap(), 12 * 3_600);
        assert_eq!(parse_duration("1w2d").unwrap(), 9 * 86_400);
        assert_eq!(parse_duration("90m").unwrap(), 90 * 60);
        assert_eq!(parse_duration("300").unwrap(), 300);
        assert!(parse_duration("").is_err());
        assert!(parse_duration("4x").is_err());
        assert!(parse_duration("d").is_err());
        assert!(parse_duration("7d5").is_err());
    }

    #[test]
    fn list_generations_parses_links_and_current() {
        use std::os::unix::fs::symlink;
        let root = temp_root("gens");
        for n in [1u64, 2, 3] {
            let target = root.join(format!("store-{n}"));
            std::fs::create_dir_all(&target).unwrap();
            std::fs::write(target.join("nixos-version"), format!("27.05.{n}\n")).unwrap();
            symlink(&target, root.join(format!("system-{n}-link"))).unwrap();
        }
        symlink("system-2-link", root.join("system")).unwrap();
        let gens = list_profile_generations(&root, "system");
        assert_eq!(
            gens.iter().map(|g| g.number).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(gens[1].current && !gens[0].current && !gens[2].current);
        assert_eq!(gens[2].nixos_version, "27.05.3");
        assert!(is_current_now(&root, "system", &gens[1]));
        assert!(!is_current_now(&root, "system", &gens[0]));
        // profile bases discovery also sees `system`
        assert_eq!(profile_bases(&root), vec!["system".to_string()]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn parse_generation_link_cases() {
        assert_eq!(
            parse_generation_link("system-279-link"),
            Some(("system".to_string(), 279))
        );
        assert_eq!(
            parse_generation_link("home-manager-12-link"),
            Some(("home-manager".to_string(), 12))
        );
        assert_eq!(parse_generation_link("system-link"), None);
        assert_eq!(parse_generation_link("foo"), None);
        assert_eq!(parse_generation_link("-3-link"), None);
    }
}
