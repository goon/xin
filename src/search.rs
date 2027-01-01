use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::ui::{self, panel, Paint};
use crate::{err_line, nix, usage_line_err};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    attr: String,
    name: String,
    version: String,
    description: String,
}

fn parse_search_hits(value: &serde_json::Value) -> Vec<SearchHit> {
    let Some(obj) = value.as_object() else {
        return Vec::new();
    };
    let mut hits: Vec<SearchHit> = obj
        .iter()
        .map(|(attr, v)| {
            let name = v
                .get("pname")
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    attr.rsplit('.')
                        .next()
                        .unwrap_or(attr)
                        .trim_matches('"')
                        .to_string()
                });
            SearchHit {
                attr: attr.clone(),
                name,
                version: v
                    .get("version")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                description: v
                    .get("description")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            }
        })
        .collect();
    hits.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.attr.cmp(&b.attr))
    });
    hits
}

fn filter_hits(hits: &[SearchHit], query: &str, limit: Option<usize>) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let mut all: Vec<usize> = (0..hits.len()).collect();
        if let Some(n) = limit {
            all.truncate(n);
        }
        return all;
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut scored: Vec<(u8, String, usize)> = Vec::new();
    for (i, h) in hits.iter().enumerate() {
        let name = h.name.to_lowercase();
        let desc = h.description.to_lowercase();
        if !terms.iter().all(|t| name.contains(t) || desc.contains(t)) {
            continue;
        }
        let score = if name == q {
            0
        } else if name.starts_with(&q) {
            1
        } else if name.contains(&q) {
            2
        } else if terms.iter().all(|t| name.contains(t)) {
            3
        } else {
            4
        };
        scored.push((score, name, i));
    }
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| hits[a.2].attr.cmp(&hits[b.2].attr))
    });
    let mut out: Vec<usize> = scored.into_iter().map(|(_, _, i)| i).collect();
    if let Some(n) = limit {
        out.truncate(n);
    }
    out
}

fn attr_ref(attr: &str) -> String {
    let mut parts = attr.splitn(3, '.');
    if parts.next() == Some("legacyPackages") {
        let _system = parts.next();
        if let Some(rest) = parts.next() {
            return rest.to_string();
        }
    }
    attr.to_string()
}

fn highlight_styled(text: &str, query: &str, p: &Paint, base: &str) -> String {
    if p.mode == 0 {
        return text.to_string();
    }
    // ASCII-only folding keeps byte offsets aligned with `text`.
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if terms.is_empty() {
        if base.is_empty() {
            return text.to_string();
        }
        return format!("{base}{text}{}", p.reset);
    }
    let lower = text.to_ascii_lowercase();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for term in &terms {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(term.as_str()) {
            let s = from + pos;
            let e = s + term.len();
            spans.push((s, e));
            from = e;
        }
    }
    if spans.is_empty() {
        if base.is_empty() {
            return text.to_string();
        }
        return format!("{base}{text}{}", p.reset);
    }
    spans.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in spans {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }
    let mut out = String::new();
    out.push_str(base);
    let mut pos = 0;
    for (s, e) in merged {
        let Some(before) = text.get(pos..s) else {
            return text.to_string();
        };
        let Some(hit) = text.get(s..e) else {
            return text.to_string();
        };
        out.push_str(before);
        out.push_str(&p.primary);
        out.push_str(hit);
        out.push_str(p.reset);
        out.push_str(base);
        pos = e;
    }
    let Some(tail) = text.get(pos..) else {
        return text.to_string();
    };
    out.push_str(tail);
    out.push_str(p.reset);
    out
}

fn wrap_text(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut rest = word;
        while !rest.is_empty() {
            let sep = usize::from(!cur.is_empty());
            let avail = max.saturating_sub(cur.chars().count() + sep);
            if rest.chars().count() <= avail {
                if sep == 1 {
                    cur.push(' ');
                }
                cur.push_str(rest);
                rest = "";
            } else if cur.is_empty() {
                let cut = rest
                    .char_indices()
                    .nth(max)
                    .map(|(i, _)| i)
                    .unwrap_or(rest.len());
                lines.push(rest[..cut].to_string());
                rest = &rest[cut..];
            } else {
                lines.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[derive(Clone, Debug, PartialEq)]
struct MetaInfo {
    homepage: String,
    license: String,
    maintainers: String,
    platforms: String,
}

fn parse_meta(v: &serde_json::Value) -> MetaInfo {
    let get = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    MetaInfo {
        homepage: get("homepage"),
        license: get("license"),
        maintainers: get("maintainers"),
        platforms: get("platforms"),
    }
}

const META_APPLY: &str = r#"m: {
  homepage = if m ? homepage then (if builtins.isList m.homepage then builtins.concatStringsSep " " m.homepage else toString m.homepage) else "";
  license = if m ? license && m.license != null then (if builtins.isList m.license then builtins.concatStringsSep ", " (map (l: l.spdxId or l.shortName or "") m.license) else (m.license.spdxId or m.license.shortName or "")) else "";
  platforms = if m ? platforms then builtins.concatStringsSep ", " m.platforms else "";
  maintainers = if m ? maintainers then builtins.concatStringsSep ", " (map (x: x.github or x.name or "") m.maintainers) else "";
}"#;

fn fetch_meta(root: Option<&Path>, attr: &str) -> Option<MetaInfo> {
    let installable = format!("nixpkgs#{}.meta", attr_ref(attr));
    let mut args: Vec<String> = vec!["eval".into(), "--json".into()];
    args.extend(nix::inputs_from_args(root));
    args.push("--apply".into());
    args.push(META_APPLY.into());
    args.push(installable);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = Command::new("nix")
        .args(&refs)
        .current_dir(root.unwrap_or(Path::new(".")))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    Some(parse_meta(&value))
}

struct MetaTracker {
    cache: HashMap<String, Option<MetaInfo>>,
    in_flight: HashSet<String>,
    wanted: Option<(String, Instant)>,
    tx: mpsc::Sender<(String, Option<MetaInfo>)>,
    rx: mpsc::Receiver<(String, Option<MetaInfo>)>,
}

impl MetaTracker {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        MetaTracker {
            cache: HashMap::new(),
            in_flight: HashSet::new(),
            wanted: None,
            tx,
            rx,
        }
    }

    fn want(&mut self, attr: Option<&str>) -> bool {
        let Some(attr) = attr else {
            return self.wanted.take().is_some();
        };
        if self.cache.contains_key(attr) || self.in_flight.contains(attr) {
            self.wanted = None;
            return false;
        }
        match &self.wanted {
            Some((a, _)) if a == attr => false,
            _ => {
                self.wanted = Some((
                    attr.to_string(),
                    Instant::now() + Duration::from_millis(180),
                ));
                true
            }
        }
    }

    fn tick(&mut self, root: Option<&Path>, now: Instant) -> bool {
        let mut changed = false;
        while let Ok((attr, res)) = self.rx.try_recv() {
            self.in_flight.remove(&attr);
            self.cache.insert(attr, res);
            changed = true;
        }
        if self.in_flight.len() < 2 && self.wanted.as_ref().is_some_and(|(_, due)| *due <= now) {
            if let Some((attr, _)) = self.wanted.take() {
                if !self.cache.contains_key(&attr) && !self.in_flight.contains(&attr) {
                    self.in_flight.insert(attr.clone());
                    let tx = self.tx.clone();
                    let root = root.map(|r| r.to_path_buf());
                    let attr_for_thread = attr.clone();
                    std::thread::spawn(move || {
                        let res = fetch_meta(root.as_deref(), &attr_for_thread);
                        let _ = tx.send((attr_for_thread, res));
                    });
                    changed = true;
                }
            }
        }
        changed
    }

    fn get(&self, attr: &str) -> Option<&MetaInfo> {
        self.cache.get(attr).and_then(|x| x.as_ref())
    }

    fn pending(&self, attr: &str) -> bool {
        self.in_flight.contains(attr) || self.wanted.as_ref().is_some_and(|(a, _)| a == attr)
    }

    fn busy(&self) -> bool {
        self.wanted.is_some() || !self.in_flight.is_empty()
    }
}

fn short_list(s: &str, max_items: usize) -> String {
    let items: Vec<&str> = s
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect();
    if items.len() <= max_items {
        items.join(", ")
    } else {
        format!("{}, …", items[..max_items].join(", "))
    }
}

const DETAIL_LINES: usize = 10;

fn result_rows(height: usize, detail_len: usize) -> usize {
    height.saturating_sub(7 + detail_len).max(1)
}

#[derive(Debug)]
struct Cols {
    name: usize,
    ver: usize,
    desc: usize,
}

fn cols_for(content_w: usize) -> Cols {
    let avail = content_w.saturating_sub(2);
    if avail >= 48 {
        let name = (avail * 32 / 100).clamp(14, 30);
        let ver = (avail / 5).clamp(6, 20).min(avail.saturating_sub(name + 3));
        let desc = avail.saturating_sub(name + 1 + ver + 2);
        Cols { name, ver, desc }
    } else if avail >= 24 {
        let ver = (avail / 3).clamp(5, 10);
        let name = avail.saturating_sub(ver + 1);
        Cols { name, ver, desc: 0 }
    } else {
        Cols {
            name: avail,
            ver: 0,
            desc: 0,
        }
    }
}

fn ellipsize(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    let head: String = text.chars().take(max - 1).collect();
    format!("{head}…")
}

fn fit_plain(text: &str, width: usize) -> String {
    let fit = ellipsize(text, width);
    let n = fit.chars().count();
    if n >= width {
        fit
    } else {
        format!("{fit}{}", " ".repeat(width - n))
    }
}

fn cache_file() -> Option<PathBuf> {
    let cache_home = match std::env::var("XDG_CACHE_HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            let home = std::env::var("HOME").ok()?;
            if home.is_empty() {
                return None;
            }
            PathBuf::from(home).join(".cache")
        }
    };
    Some(cache_home.join("xin").join("search-index.json"))
}

fn flake_stamp(root: Option<&Path>) -> String {
    let Some(root) = root else {
        return "nixpkgs-registry".into();
    };
    let lock = std::fs::read(root.join("flake.lock")).unwrap_or_default();
    let mut h: u64 = 14695981039346656037;
    for b in lock {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{}:{h:016x}", root.display())
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    stamp: String,
    hits: Vec<SearchHit>,
}

fn load_index(root: Option<&Path>, refresh: bool) -> Result<Vec<SearchHit>, String> {
    let stamp = flake_stamp(root);
    let path = cache_file();
    if !refresh {
        if let Some(path) = &path {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(cf) = serde_json::from_str::<CacheFile>(&text) {
                    if cf.stamp == stamp {
                        return Ok(cf.hits);
                    }
                }
            }
        }
    }
    let value = nix::search_packages(root)?;
    let hits = parse_search_hits(&value);
    if let Some(path) = &path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let cf = CacheFile {
            stamp,
            hits: hits.clone(),
        };
        if let Ok(json) = serde_json::to_vec(&cf) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }
    Ok(hits)
}

pub fn cmd(root: Option<&Path>, args: &[String], p: &Paint) -> i32 {
    let mut json = false;
    let mut refresh = false;
    let mut limit: Option<usize> = None;
    let mut terms: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-h" | "--help" => {
                println!(
                    "usage: xin search [term] [--json] [--limit N] [--refresh]\n\ninteractive package browser; --json for scripts"
                );
                return 0;
            }
            "--json" | "-j" => json = true,
            "--refresh" => refresh = true,
            "--limit" => {
                i += 1;
                match args.get(i).and_then(|n| n.parse::<usize>().ok()) {
                    Some(n) => limit = Some(n),
                    None => return usage_line_err("xin search --limit <N>"),
                }
            }
            _ if a.starts_with("--limit=") => match a["--limit=".len()..].parse::<usize>() {
                Ok(n) => limit = Some(n),
                Err(_) => return usage_line_err("xin search --limit <N>"),
            },
            _ if a.starts_with('-') => {
                return usage_line_err(&format!("xin search: unknown option {a}"));
            }
            _ => terms.push(a.clone()),
        }
        i += 1;
    }
    let query = terms.join(" ");
    if json || !std::io::stdout().is_terminal() {
        if query.trim().is_empty() {
            return usage_line_err("xin search <term> [--json] [--limit N]");
        }
        let hits = match load_index(root, refresh) {
            Ok(h) => h,
            Err(e) => {
                err_line(&e);
                return 1;
            }
        };
        let matches = filter_hits(&hits, &query, limit);
        let out: Vec<_> = matches
            .iter()
            .map(|&i| {
                let h = &hits[i];
                serde_json::json!({
                    "attr": h.attr,
                    "name": h.name,
                    "version": h.version,
                    "description": h.description,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
        );
        return if out.is_empty() { 1 } else { 0 };
    }
    run_tui(root, p, query, refresh, limit)
}

struct RawTerm {
    orig: libc::termios,
}

impl RawTerm {
    fn enter() -> Result<RawTerm, String> {
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig) } != 0 {
            return Err("input is not a terminal".to_string());
        }
        let mut raw = orig;
        raw.c_iflag &= !(libc::IGNBRK
            | libc::BRKINT
            | libc::PARMRK
            | libc::ISTRIP
            | libc::INLCR
            | libc::IGNCR
            | libc::ICRNL
            | libc::IXON);
        raw.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG | libc::IEXTEN);
        raw.c_cflag &= !(libc::CSIZE | libc::PARENB);
        raw.c_cflag |= libc::CS8;
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
            return Err("cannot enter raw terminal mode".to_string());
        }
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?1049h\x1b[?25l");
        let _ = out.flush();
        Ok(RawTerm { orig })
    }
}

impl Drop for RawTerm {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.orig);
        }
    }
}

fn poll_byte(timeout_ms: i32) -> Option<u8> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if rc <= 0 {
        return None;
    }
    let mut b = 0u8;
    let n = unsafe {
        libc::read(
            libc::STDIN_FILENO,
            &mut b as *mut u8 as *mut libc::c_void,
            1,
        )
    };
    if n == 1 {
        Some(b)
    } else {
        None
    }
}

fn parse_utf8(first: u8) -> Key {
    let len = if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else if first & 0xF8 == 0xF0 {
        4
    } else {
        return Key::Other;
    };
    let mut buf = vec![first];
    for _ in 1..len {
        match poll_byte(-1) {
            Some(b) => buf.push(b),
            None => return Key::Other,
        }
    }
    match std::str::from_utf8(&buf)
        .ok()
        .and_then(|s| s.chars().next())
    {
        Some(c) => Key::Char(c),
        None => Key::Other,
    }
}

fn parse_escape() -> Key {
    match poll_byte(30) {
        None => Key::Esc,
        Some(b'[') | Some(b'O') => {
            let mut seq = String::new();
            for _ in 0..8 {
                match poll_byte(30) {
                    Some(c) => {
                        seq.push(c as char);
                        if (0x40..=0x7e).contains(&c) {
                            break;
                        }
                    }
                    None => break,
                }
            }
            match seq.as_str() {
                "A" => Key::Up,
                "B" => Key::Down,
                "5~" => Key::PageUp,
                "6~" => Key::PageDown,
                "H" | "1~" | "7~" => Key::Home,
                "F" | "4~" | "8~" => Key::End,
                _ => Key::Other,
            }
        }
        Some(_) => Key::Esc,
    }
}

#[derive(Debug, PartialEq)]
enum Key {
    Char(char),
    Backspace,
    Enter,
    Esc,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    CtrlC,
    CtrlU,
    CtrlR,
    CtrlS,
    CtrlP,
    CtrlN,
    Other,
}

fn key_from_byte(b: u8) -> Key {
    match b {
        3 => Key::CtrlC,
        8 | 127 => Key::Backspace,
        10 | 13 => Key::Enter,
        14 => Key::CtrlN,
        16 => Key::CtrlP,
        18 => Key::CtrlR,
        19 => Key::CtrlS,
        21 => Key::CtrlU,
        27 => parse_escape(),
        b if (0x20..0x7f).contains(&b) => Key::Char(b as char),
        b if b >= 0x80 => parse_utf8(b),
        _ => Key::Other,
    }
}

fn read_key_timeout(timeout_ms: i32) -> Option<Key> {
    poll_byte(timeout_ms).map(key_from_byte)
}

struct App {
    query: String,
    matches: Vec<usize>,
    selected: usize,
    offset: usize,
    visible_rows: usize,
}

impl App {
    fn recompute(&mut self, hits: &[SearchHit], limit: Option<usize>) {
        self.matches = filter_hits(hits, &self.query, limit);
        self.selected = 0;
        self.offset = 0;
    }

    fn move_by(&mut self, delta: isize) {
        if self.matches.is_empty() {
            self.selected = 0;
            return;
        }
        let n = self.matches.len() as isize;
        self.selected = (self.selected as isize + delta).clamp(0, n - 1) as usize;
    }

    fn set_selected(&mut self, idx: usize) {
        if !self.matches.is_empty() {
            self.selected = idx.min(self.matches.len() - 1);
        }
    }
}

fn term_height(fd: i32) -> usize {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_row > 0 {
            return ws.ws_row as usize;
        }
    }
    24
}

fn draw_loading(p: &Paint, width: usize, frame: usize) {
    let glyphs = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let spin = glyphs[frame % glyphs.len()];
    let line = format!(
        "{}{}{} {}loading nixpkgs…{}",
        p.primary, spin, p.reset, p.muted, p.reset
    );
    let out = panel(p, "SEARCH", "", &[line], width);
    let text = format!("\x1b[H\x1b[2J\x1b[?7l{}\x1b[?7h", out.join("\n"));
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

fn render_search_row(h: &SearchHit, query: &str, cols: &Cols, selected: bool, p: &Paint) -> String {
    let marker = if selected { '›' } else { ' ' };
    let name_fit = fit_plain(&h.name, cols.name);
    let ver_fit = if cols.ver > 0 {
        fit_plain(&h.version, cols.ver)
    } else {
        String::new()
    };
    let desc_fit = if cols.desc > 0 {
        fit_plain(&h.description, cols.desc)
    } else {
        String::new()
    };
    let mut plain = String::new();
    plain.push(marker);
    plain.push(' ');
    plain.push_str(&name_fit);
    if cols.ver > 0 {
        plain.push(' ');
        plain.push_str(&ver_fit);
    }
    if cols.desc > 0 {
        plain.push_str("  ");
        plain.push_str(&desc_fit);
    }
    if selected {
        if p.mode != 0 {
            format!("\x1b[7m{plain}{}", p.reset)
        } else {
            plain
        }
    } else {
        let mut out = String::new();
        out.push_str("  ");
        out.push_str(&highlight_styled(&name_fit, query, p, p.bold()));
        if cols.ver > 0 {
            out.push(' ');
            out.push_str(&format!("{}{}{}", p.muted, ver_fit, p.reset));
        }
        if cols.desc > 0 {
            out.push_str("  ");
            out.push_str(&highlight_styled(&desc_fit, query, p, &p.muted));
        }
        out
    }
}

fn osc_link(text: &str, url: &str, p: &Paint) -> String {
    if p.mode == 0 || url.is_empty() {
        return text.to_string();
    }
    format!("\x1b]8;;{url}\x07{text}\x1b]8;;\x07")
}

fn styled_kv_label(label: &str, key_w: usize, p: &Paint) -> String {
    let padded = fit_plain(label, key_w);
    if p.mode != 0 {
        format!("{}{}{}", p.muted, padded, p.reset)
    } else {
        padded
    }
}

fn push_kv(
    info: &mut Vec<String>,
    label: &str,
    value: &str,
    key_w: usize,
    value_w: usize,
    p: &Paint,
    max_lines: usize,
) {
    let label_s = styled_kv_label(label, key_w, p);
    let lines = wrap_text(value, value_w);
    if lines.is_empty() {
        info.push(label_s);
        return;
    }
    for (i, line) in lines.iter().take(max_lines).enumerate() {
        let mut l = line.clone();
        if i + 1 == max_lines && lines.len() > max_lines {
            l.push('…');
        }
        if i == 0 {
            info.push(format!("{label_s} {l}"));
        } else {
            info.push(format!("{}{}", " ".repeat(key_w + 1), l));
        }
    }
}

fn build_detail_lines(
    p: &Paint,
    hit: Option<&SearchHit>,
    meta: Option<&MetaInfo>,
    pending: bool,
    query: &str,
    width: usize,
    capacity: usize,
) -> Vec<String> {
    if capacity == 0 {
        return Vec::new();
    }
    let inner = width.saturating_sub(4).max(1);
    let hint = if inner >= 70 {
        "↑↓ scroll · PgUp/PgDn · Enter print · Ctrl-R run · Ctrl-S shell · Esc quit"
    } else if inner >= 42 {
        "↑↓ scroll · Enter print · Ctrl-R run · Ctrl-S shell · Esc quit"
    } else {
        "Enter print · ^R run · ^S shell · Esc quit"
    };
    let mut hint_lines = wrap_text(hint, inner);
    if hint_lines.len() > 2 {
        hint_lines.truncate(2);
    }
    hint_lines.truncate(capacity);
    let info_cap = capacity.saturating_sub(hint_lines.len());
    let mut info: Vec<String> = Vec::new();
    if let Some(h) = hit {
        let ref_s = format!("nixpkgs#{}", attr_ref(&h.attr));
        if p.mode != 0 {
            info.push(p.wrap(&p.primary, &ref_s));
        } else {
            info.push(ref_s);
        }
        let mut name_line = highlight_styled(&h.name, query, p, p.bold());
        if !h.version.is_empty() {
            name_line.push_str(&format!(" {}{}{}", p.muted, h.version, p.reset));
        }
        info.push(name_line);
        info.push(String::new());
        let desc = if h.description.is_empty() {
            "(no description)"
        } else {
            h.description.as_str()
        };
        let max_desc = if info_cap >= 24 {
            4
        } else if info_cap >= 12 {
            3
        } else {
            2
        };
        let wrapped = wrap_text(desc, inner);
        for (i, line) in wrapped.iter().take(max_desc).enumerate() {
            let mut l = line.clone();
            if i + 1 == max_desc && wrapped.len() > max_desc {
                l.push('…');
            }
            info.push(l);
        }
        let key_w = 11.min(inner.saturating_sub(4)).max(1);
        let value_w = inner.saturating_sub(key_w + 1).max(1);
        push_kv(&mut info, "attr", &h.attr, key_w, value_w, p, 2);
        if let Some(m) = meta {
            let fields = [
                ("homepage", m.homepage.as_str()),
                ("license", m.license.as_str()),
                ("maintainers", m.maintainers.as_str()),
                ("platforms", m.platforms.as_str()),
            ];
            for (label, raw) in fields {
                let val = if label == "platforms" || label == "maintainers" {
                    short_list(raw, 4)
                } else {
                    raw.to_string()
                };
                if val.is_empty() {
                    continue;
                }
                if label == "homepage" && val.chars().count() <= value_w {
                    let label_s = styled_kv_label(label, key_w, p);
                    info.push(format!("{label_s} {}", osc_link(&val, &val, p)));
                } else {
                    push_kv(&mut info, label, &val, key_w, value_w, p, 2);
                }
            }
        } else if pending {
            info.push(format!("{}loading metadata…{}", p.muted, p.reset));
        }
    } else {
        info.push(format!("{}no package selected{}", p.muted, p.reset));
    }
    let mut out: Vec<String> = info.into_iter().take(info_cap).collect();
    if !out.is_empty() && out.len() + hint_lines.len() < capacity {
        out.push(String::new());
    }
    out.extend(hint_lines);
    out
}

fn draw_frame(
    p: &Paint,
    width: usize,
    height: usize,
    hits: &[SearchHit],
    app: &mut App,
    total: usize,
    meta: &MetaTracker,
) {
    let inner = width.saturating_sub(4);
    let query_display = if app.query.is_empty() {
        format!(
            "{} {}type to filter…{}",
            p.wrap(&p.primary, "▌"),
            p.muted,
            p.reset
        )
    } else {
        let avail = inner.saturating_sub(4);
        let chars: Vec<char> = app.query.chars().collect();
        let start = chars.len().saturating_sub(avail);
        format!(
            "{}{}",
            chars[start..].iter().collect::<String>(),
            p.wrap(&p.primary, "▌")
        )
    };
    let prompt = format!("{}>{} {}", p.primary, p.reset, query_display);
    let input_panel = panel(p, "SEARCH", &format!("{total} packages"), &[prompt], width);

    let matches_len = app.matches.len();
    if matches_len == 0 {
        app.selected = 0;
        app.offset = 0;
    }
    let hit = app.matches.get(app.selected).map(|&i| &hits[i]);
    let det_meta = hit.and_then(|h| meta.get(&h.attr));
    let det_pending = hit.is_some_and(|h| meta.pending(&h.attr));
    let detail_content = build_detail_lines(
        p,
        hit,
        det_meta,
        det_pending,
        &app.query,
        width,
        DETAIL_LINES,
    );
    let rows = result_rows(height, detail_content.len());
    app.visible_rows = rows;
    if matches_len > 0 {
        if app.selected < app.offset {
            app.offset = app.selected;
        }
        if app.selected >= app.offset + rows {
            app.offset = app.selected + 1 - rows;
        }
        let max_off = matches_len.saturating_sub(rows);
        if app.offset > max_off {
            app.offset = max_off;
        }
    }

    let res_inner = width.saturating_sub(4);
    let bar = matches_len > rows;
    let content_w = if bar {
        res_inner.saturating_sub(2)
    } else {
        res_inner
    };
    let cols = cols_for(content_w);
    let scrollbar = if bar {
        let thumb_size = (rows * rows / matches_len).clamp(1, rows);
        let max_off = matches_len.saturating_sub(rows);
        let thumb_top = (app.offset * (rows - thumb_size))
            .checked_div(max_off)
            .unwrap_or(0);
        Some((thumb_top, thumb_size))
    } else {
        None
    };

    let mut result_lines: Vec<String> = Vec::with_capacity(rows);
    if matches_len == 0 {
        result_lines.push(format!(
            "{}✗ no packages match '{}'{}",
            p.error,
            app.query.trim(),
            p.reset
        ));
        if rows > 1 {
            result_lines.push(format!(
                "{}Backspace to edit · Esc quit{}",
                p.muted, p.reset
            ));
        }
    } else {
        let end = (app.offset + rows).min(matches_len);
        for (r, pos) in (app.offset..end).enumerate() {
            let idx = app.matches[pos];
            let h = &hits[idx];
            let mut row = render_search_row(h, &app.query, &cols, pos == app.selected, p);
            if let Some((top, size)) = scrollbar {
                let (ch, accent) = if r >= top && r < top + size {
                    ("█", true)
                } else {
                    ("│", false)
                };
                let style = if accent { &p.primary } else { &p.muted };
                row.push(' ');
                row.push_str(&format!("{}{}{}", style, ch, p.reset));
            }
            result_lines.push(row);
        }
    }
    while result_lines.len() < rows {
        result_lines.push(String::new());
    }
    let results_right = if matches_len == 0 {
        "0 matches".to_string()
    } else {
        let start = app.offset + 1;
        let end = (app.offset + rows).min(matches_len);
        format!("{start}–{end} / {matches_len} matches")
    };
    let results_panel = panel(p, "RESULTS", &results_right, &result_lines, width);

    let detail_right = if matches_len > 0 {
        format!("{}/{}", app.selected + 1, matches_len)
    } else {
        String::new()
    };
    let detail_panel = panel(p, "PACKAGE", &detail_right, &detail_content, width);

    let mut lines: Vec<String> = Vec::with_capacity(height);
    lines.extend(input_panel);
    lines.extend(results_panel);
    lines.extend(detail_panel);
    lines.truncate(height);
    let text = format!("\x1b[H\x1b[2J\x1b[?7l{}\x1b[?7h", lines.join("\n"));
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

fn run_tui(
    root: Option<&Path>,
    p: &Paint,
    initial: String,
    refresh: bool,
    limit: Option<usize>,
) -> i32 {
    let term = match RawTerm::enter() {
        Ok(t) => t,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    let mut width = ui::term_width_fd(libc::STDOUT_FILENO).max(20);
    let mut height = term_height(libc::STDOUT_FILENO).max(17);
    let (load_tx, load_rx) = mpsc::channel();
    let root_for_load = root.map(|r| r.to_path_buf());
    std::thread::spawn(move || {
        let _ = load_tx.send(load_index(root_for_load.as_deref(), refresh));
    });
    let mut spinner = 0usize;
    let hits = loop {
        draw_loading(p, width, spinner);
        match load_rx.try_recv() {
            Ok(res) => break res,
            Err(mpsc::TryRecvError::Disconnected) => {
                break Err("index load failed".to_string());
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if let Some(key) = read_key_timeout(70) {
            if matches!(key, Key::Esc | Key::CtrlC) {
                drop(term);
                return 0;
            }
        }
        spinner = spinner.wrapping_add(1);
    };
    let hits = match hits {
        Ok(h) => h,
        Err(e) => {
            drop(term);
            err_line(&e);
            return 1;
        }
    };
    let total = hits.len();
    let mut app = App {
        query: initial,
        matches: Vec::new(),
        selected: 0,
        offset: 0,
        visible_rows: 1,
    };
    app.recompute(&hits, limit);
    let mut meta = MetaTracker::new();
    let mut dirty = true;
    loop {
        let cur_w = ui::term_width_fd(libc::STDOUT_FILENO).max(20);
        let cur_h = term_height(libc::STDOUT_FILENO).max(17);
        if (cur_w, cur_h) != (width, height) {
            width = cur_w;
            height = cur_h;
            dirty = true;
        }
        let selected_attr = app
            .matches
            .get(app.selected)
            .map(|&i| hits[i].attr.as_str());
        if meta.want(selected_attr) {
            dirty = true;
        }
        let now = Instant::now();
        if meta.tick(root, now) {
            dirty = true;
        }
        if dirty {
            draw_frame(p, width, height, &hits, &mut app, total, &meta);
            dirty = false;
        }
        let wait = if meta.busy() { 80 } else { 150 };
        let Some(key) = read_key_timeout(wait) else {
            continue;
        };
        match key {
            Key::Esc | Key::CtrlC => {
                drop(term);
                return 0;
            }
            Key::Enter => {
                if let Some(&i) = app.matches.get(app.selected) {
                    let name = attr_ref(&hits[i].attr);
                    drop(term);
                    println!("{name}");
                    return 0;
                }
            }
            Key::CtrlR => {
                if let Some(&i) = app.matches.get(app.selected) {
                    let name = attr_ref(&hits[i].attr);
                    drop(term);
                    return crate::cmd_run(root, &[name]);
                }
            }
            Key::CtrlS => {
                if let Some(&i) = app.matches.get(app.selected) {
                    let name = attr_ref(&hits[i].attr);
                    drop(term);
                    return crate::cmd_shell_cmd(root, &[name]);
                }
            }
            Key::Up | Key::CtrlP => {
                app.move_by(-1);
                dirty = true;
            }
            Key::Down | Key::CtrlN => {
                app.move_by(1);
                dirty = true;
            }
            Key::PageUp => {
                app.move_by(-(app.visible_rows.max(1) as isize));
                dirty = true;
            }
            Key::PageDown => {
                app.move_by(app.visible_rows.max(1) as isize);
                dirty = true;
            }
            Key::Home => {
                app.set_selected(0);
                dirty = true;
            }
            Key::End => {
                app.set_selected(app.matches.len().saturating_sub(1));
                dirty = true;
            }
            Key::Char(c) => {
                app.query.push(c);
                app.recompute(&hits, limit);
                dirty = true;
            }
            Key::Backspace => {
                if app.query.pop().is_some() {
                    app.recompute(&hits, limit);
                    dirty = true;
                }
            }
            Key::CtrlU => {
                if !app.query.is_empty() {
                    app.query.clear();
                    app.recompute(&hits, limit);
                    dirty = true;
                }
            }
            Key::Other => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_search_hits_strips_attr_and_defaults() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"legacyPackages.x86_64-linux.firefox":{"pname":"firefox","version":"1.0","description":"  Browser  "},"legacyPackages.x86_64-linux.zoom":{"version":"2.0"}}"#,
        )
        .unwrap();
        let hits = parse_search_hits(&v);
        assert_eq!(hits.len(), 2);
        let ff = hits.iter().find(|h| h.name == "firefox").unwrap();
        assert_eq!(ff.version, "1.0");
        assert_eq!(ff.description, "Browser");
        let zoom = hits.iter().find(|h| h.name == "zoom").unwrap();
        assert_eq!(zoom.attr, "legacyPackages.x86_64-linux.zoom");
        assert_eq!(zoom.description, "");
        assert!(parse_search_hits(&serde_json::json!([])).is_empty());
        assert!(parse_search_hits(&serde_json::json!(null)).is_empty());
    }

    #[test]
    fn highlight_is_case_insensitive_and_plain_mode_is_identity() {
        let p = Paint::new(false);
        assert_eq!(
            highlight_styled("Firefox", "fire", &Paint::plain(), ""),
            "Firefox"
        );
        if p.mode != 0 {
            let out = highlight_styled("FirefoxFox", "fox", &p, p.bold());
            assert!(out.contains("\x1b["), "{out}");
            assert!(ui::visible_width(&out) == "FirefoxFox".len(), "{out}");
        }
        let mut colored = Paint::plain();
        colored.mode = 1;
        colored.primary = "\x1b[96m".into();
        colored.reset = "\x1b[0m";
        let out = highlight_styled("İx", "x", &colored, "");
        assert!(out.contains("\x1b[96mx"), "{out}");
    }

    #[test]
    fn attr_ref_strips_legacy_prefix() {
        assert_eq!(
            attr_ref("legacyPackages.x86_64-linux.firefox-beta"),
            "firefox-beta"
        );
        assert_eq!(
            attr_ref("legacyPackages.x86_64-linux.gnome3.vala"),
            "gnome3.vala"
        );
        assert_eq!(attr_ref("other.attr"), "other.attr");
    }

    fn hit(name: &str, desc: &str) -> SearchHit {
        SearchHit {
            attr: format!("legacyPackages.x86_64-linux.{name}"),
            name: name.to_string(),
            version: "1.0".to_string(),
            description: desc.to_string(),
        }
    }

    #[test]
    fn filter_terms_rank_and_limit() {
        let hits = vec![
            hit("firefox", "web browser"),
            hit("firefox-esr", "web browser"),
            hit("browser-tool", "firefox helper"),
            hit("unrelated", "nothing"),
        ];
        assert_eq!(
            filter_hits(&hits, "firefox", None),
            vec![0, 1, 2],
            "name prefix/exact before description-only match"
        );
        assert_eq!(filter_hits(&hits, "web browser", None), vec![0, 1]);
        assert_eq!(filter_hits(&hits, "firefox helper", None), vec![2]);
        assert_eq!(filter_hits(&hits, "", Some(2)), vec![0, 1]);
        assert_eq!(filter_hits(&hits, "firefox", Some(1)), vec![0]);
        assert!(filter_hits(&hits, "zzz", None).is_empty());
    }

    #[test]
    fn wrap_text_breaks_on_words_and_long_tokens() {
        let lines = wrap_text("one two three four", 9);
        assert_eq!(lines, vec!["one two", "three", "four"]);
        let long = wrap_text("abcdefghij", 4);
        assert_eq!(long, vec!["abcd", "efgh", "ij"]);
        assert!(wrap_text("", 10).is_empty());
    }

    #[test]
    fn stacked_layout_rows_adapt_to_detail_height() {
        assert_eq!(result_rows(45, 9), 29);
        assert_eq!(result_rows(24, 8), 9);
        assert_eq!(result_rows(5, 10), 1);
    }

    #[test]
    fn columns_exactly_fill_content_width() {
        for w in [16usize, 24, 40, 60, 90] {
            let c = cols_for(w);
            let used = 2
                + c.name
                + if c.ver > 0 { 1 + c.ver } else { 0 }
                + if c.desc > 0 { 2 + c.desc } else { 0 };
            assert_eq!(used, w, "width {w}: {:?}", c);
        }
        assert_eq!(cols_for(40).desc, 0);
        assert!(cols_for(60).desc > 0);
    }

    #[test]
    fn ellipsize_and_fit_pad_exactly() {
        assert_eq!(ellipsize("hello", 5), "hello");
        assert_eq!(ellipsize("hello", 4), "hel…");
        assert_eq!(ellipsize("hello", 1), "…");
        assert_eq!(fit_plain("hi", 5).chars().count(), 5);
        assert_eq!(fit_plain("hello", 3), "he…");
    }

    #[test]
    fn meta_parse_and_list_shortening() {
        let v = serde_json::json!({
            "homepage": "https://x",
            "license": "",
            "maintainers": "a, b, c",
            "platforms": "p1, p2, p3, p4, p5"
        });
        let m = parse_meta(&v);
        assert_eq!(m.homepage, "https://x");
        assert_eq!(m.license, "");
        assert_eq!(short_list("a, b, c", 2), "a, b, …");
        assert_eq!(short_list("a, b", 2), "a, b");
        assert_eq!(short_list("", 2), "");
    }

    #[test]
    fn detail_lines_fill_capacity_and_show_meta() {
        let p = Paint::plain();
        let h = hit("helium", "The Helium Compiler");
        let meta = MetaInfo {
            homepage: "https://hackage.haskell.org/package/helium".into(),
            license: "MIT".into(),
            maintainers: "alice".into(),
            platforms: "x86_64-linux, aarch64-darwin".into(),
        };
        let lines = build_detail_lines(&p, Some(&h), Some(&meta), false, "hel", 60, 12);
        assert!(lines.len() <= 12, "{lines:?}");
        let joined = lines.join("\n");
        assert!(joined.contains("nixpkgs#helium"), "{joined}");
        assert!(joined.contains("homepage"), "{joined}");
        assert!(joined.contains("license"), "{joined}");
        assert!(joined.contains("MIT"), "{joined}");
        assert!(joined.contains("Enter print"), "{joined}");
        let narrow = build_detail_lines(&p, Some(&h), None, false, "hel", 40, 9);
        assert!(narrow.len() <= 9, "{narrow:?}");
    }

    #[test]
    fn search_rows_are_exact_width() {
        let p = Paint::plain();
        let h = hit("firefox", "web browser");
        let cols = cols_for(60);
        let selected = render_search_row(&h, "fire", &cols, true, &p);
        let plain = render_search_row(&h, "fire", &cols, false, &p);
        assert_eq!(ui::visible_width(&selected), 60);
        assert_eq!(ui::visible_width(&plain), 60);
        assert!(selected.starts_with('›'), "{selected:?}");
        assert!(plain.contains("firefox"), "{plain:?}");
    }
}
