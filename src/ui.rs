use std::io::{IsTerminal, Write};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

const HEADER: &str = "          ▀\n ▄   ▄  ▄▄▄    ▄ ▄▄\n  █▄█     █    █▀  █\n  ▄█▄     █    █   █\n ▄▀ ▀▄  ▄▄█▄▄  █   █";

pub struct Paint {
    pub mode: u8,
    pub primary: String,
    pub secondary: String,
    pub success: String,
    pub warn: String,
    pub error: String,
    pub muted: String,
    pub faint: String,
    pub reset: &'static str,
}

fn color_enabled(stderr: bool) -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if std::env::var("TERM").map(|t| t == "dumb").unwrap_or(false) {
        return false;
    }
    if stderr {
        std::io::stderr().is_terminal()
    } else {
        std::io::stdout().is_terminal()
    }
}

impl Paint {
    pub fn new(stderr: bool) -> Paint {
        let mode = if color_enabled(stderr) { 1 } else { 0 };
        let col = |ansi: &str| -> String {
            if mode == 0 {
                String::new()
            } else {
                ansi.to_string()
            }
        };
        Paint {
            mode,
            primary: col("\x1b[96m"),
            secondary: col("\x1b[94m"),
            success: col("\x1b[32m"),
            warn: col("\x1b[33m"),
            error: col("\x1b[31m"),
            muted: col("\x1b[37m"),
            faint: col(DIM),
            reset: if mode == 0 { "" } else { RESET },
        }
    }

    #[cfg(test)]
    pub fn plain() -> Paint {
        Paint {
            mode: 0,
            primary: String::new(),
            secondary: String::new(),
            success: String::new(),
            warn: String::new(),
            error: String::new(),
            muted: String::new(),
            faint: String::new(),
            reset: "",
        }
    }

    pub fn wrap(&self, code: &str, s: &str) -> String {
        if self.mode == 0 || code.is_empty() {
            s.to_string()
        } else {
            format!("{code}{s}{}", self.reset)
        }
    }

    pub fn bold(&self) -> &'static str {
        if self.mode == 0 {
            ""
        } else {
            BOLD
        }
    }

    pub fn header(&self) -> String {
        if self.mode == 0 {
            return HEADER.to_string();
        }
        let lines: Vec<&str> = HEADER.lines().collect();
        let n = lines.len().max(1);
        lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let code = if i * 2 < n {
                    &self.primary
                } else {
                    &self.secondary
                };
                format!("{code}{l}{}", self.reset)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn term_width_fd(fd: i32) -> usize {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return ws.ws_col as usize;
        }
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|w: &usize| *w > 0)
        .unwrap_or(80)
}

pub fn print_guarded(out: &str, err: bool) {
    let tty = if err {
        std::io::stderr().is_terminal()
    } else {
        std::io::stdout().is_terminal()
    };
    let guarded;
    let text: &str = if tty {
        guarded = format!("\x1b[?7l{out}\x1b[?7h");
        &guarded
    } else {
        out
    };
    if err {
        eprint!("{text}");
    } else {
        print!("{text}");
    }
    let _ = std::io::stdout().flush();
}

pub fn visible_width(s: &str) -> usize {
    let mut w = 0;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            match it.next() {
                Some('[') => {
                    for n in it.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut prev_esc = false;
                    for n in it.by_ref() {
                        if n == '\x07' || (prev_esc && n == '\\') {
                            break;
                        }
                        prev_esc = n == '\x1b';
                    }
                }
                _ => {}
            }
        } else {
            w += 1;
        }
    }
    w
}

pub fn fit(s: &str, width: usize, reset: &str) -> String {
    let vw = visible_width(s);
    if vw < width {
        return format!("{s}{:>width$}", "", width = width - vw);
    }
    if vw == width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut vis = 0;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            out.push(c);
            match it.peek() {
                Some(&'[') => {
                    out.push(it.next().unwrap());
                    for n in it.by_ref() {
                        out.push(n);
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(&']') => {
                    out.push(it.next().unwrap());
                    let mut prev_esc = false;
                    for n in it.by_ref() {
                        out.push(n);
                        if n == '\x07' || (prev_esc && n == '\\') {
                            break;
                        }
                        prev_esc = n == '\x1b';
                    }
                }
                _ => {}
            }
        } else if vis < width {
            out.push(c);
            vis += 1;
        }
    }
    out += reset;
    out
}

pub fn panel(p: &Paint, title: &str, right: &str, lines: &[String], width: usize) -> Vec<String> {
    let inner = width.saturating_sub(4);
    let right_owned;
    let right =
        if right.is_empty() || 3 + visible_width(title) + 1 + visible_width(right) + 3 < width {
            right
        } else {
            right_owned = String::new();
            &right_owned
        };
    let title_owned;
    let title = if visible_width(title) + 5 <= width {
        title
    } else {
        title_owned = fit(title, width.saturating_sub(5), "");
        title_owned.as_str()
    };
    let right_extra = if right.is_empty() {
        0
    } else {
        visible_width(right) + 3
    };
    let dashes = width.saturating_sub(3 + visible_width(title) + 1 + right_extra + 1);
    let b = p.bold();
    let r = p.reset;
    let right_part = if right.is_empty() {
        String::new()
    } else {
        format!("{} ─ ", p.wrap(&p.muted, right))
    };
    let mut out = vec![format!(
        "{}┌─ {b}{}{} {right_part}{}{}┐{}",
        p.faint,
        p.primary,
        title,
        p.faint,
        "─".repeat(dashes),
        r
    )];
    for line in lines {
        out.push(format!(
            "{}│{} {} {}│{}",
            p.faint,
            r,
            fit(line, inner, r),
            p.faint,
            r
        ));
    }
    out.push(format!(
        "{}└{}{}┘{}",
        p.faint,
        "─".repeat(width.saturating_sub(2)),
        p.faint,
        r
    ));
    out
}

pub fn wrap_desc(
    first: String,
    first_vis: usize,
    indent: usize,
    desc: &str,
    width: usize,
    reset: &str,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = first;
    let mut cur_vis = first_vis;
    let mut fresh_vis = first_vis;
    for word in desc.split_whitespace() {
        let mut rest = word;
        loop {
            let wl = rest.chars().count();
            if cur_vis + 1 + wl <= width {
                cur.push(' ');
                cur.push_str(rest);
                cur_vis += 1 + wl;
                break;
            }
            if cur_vis > fresh_vis {
                lines.push(fit(&cur, width, reset));
                cur = " ".repeat(indent);
                cur_vis = indent;
                fresh_vis = indent;
                continue;
            }
            let take = width.saturating_sub(cur_vis + 1);
            if take == 0 {
                break;
            }
            let cut = rest
                .char_indices()
                .nth(take)
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            cur.push(' ');
            cur.push_str(&rest[..cut]);
            lines.push(fit(&cur, width, reset));
            rest = &rest[cut..];
            cur = " ".repeat(indent);
            cur_vis = indent;
            fresh_vis = indent;
            if rest.is_empty() {
                break;
            }
        }
    }
    lines.push(fit(&cur, width, reset));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_width_skips_ansi_and_fit_pads_truncates() {
        assert_eq!(visible_width("\x1b[96mab\x1b[0mc"), 3);
        assert_eq!(
            visible_width("\x1b]8;;https://example.com\x07link\x1b]8;;\x07"),
            4
        );
        assert_eq!(visible_width(&fit("ab", 5, "")), 5);
        assert_eq!(visible_width(&fit("abcdef", 3, "")), 3);
        assert_eq!(
            visible_width(&fit("\x1b[31mabcdef\x1b[0m", 3, "\x1b[0m")),
            3
        );
    }

    #[test]
    fn panel_lines_are_exact_width() {
        let p = Paint::plain();
        for w in [20usize, 40, 80, 120] {
            let lines = panel(
                &p,
                "01 · HOSTS",
                "right info",
                &["x".into(), "longer line here".into()],
                w,
            );
            for l in &lines {
                assert_eq!(visible_width(l), w, "panel width {w}: {l:?}");
            }
        }
    }

    #[test]
    fn panel_drops_right_info_before_title() {
        let p = Paint::plain();
        let lines = panel(
            &p,
            "A VERY LONG TITLE HERE",
            "some right info",
            &["x".into()],
            20,
        );
        for l in &lines {
            assert_eq!(visible_width(l), 20, "{l:?}");
        }
        assert!(!lines[0].contains("some right info"), "{:?}", lines[0]);
    }

    #[test]
    fn plain_header_is_verbatim() {
        assert_eq!(Paint::plain().header(), HEADER);
    }

    #[test]
    fn wrap_desc_fits_width() {
        for w in [16usize, 30, 76] {
            let lines = wrap_desc(
                "  switch".into(),
                8,
                10,
                "build and activate the new configuration right now please",
                w,
                "",
            );
            for l in &lines {
                assert!(visible_width(l) <= w, "w={w}: {l:?}");
            }
        }
    }
}
