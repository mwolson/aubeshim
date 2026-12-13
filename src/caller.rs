use crate::config::expand_home;
use anyhow::{bail, Context, Result};
use glob::{MatchOptions, Pattern};
use std::path::Path;

const MAX_BRACE_DEPTH: usize = 10;
const MAX_BRACE_EXPANSIONS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallerProcess {
    pub(crate) comm: Option<String>,
    pub(crate) exe: Option<String>,
    pub(crate) argv: Vec<String>,
    pub(crate) cmdline: String,
    pub(crate) resolved_script: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterpreterKind {
    BunOrDeno,
    Node,
    Python,
    RubyOrPerl,
    Shell,
}

pub(crate) fn validate_caller_pattern(pattern: &str) -> Result<()> {
    if pattern.trim().is_empty() {
        bail!("invalid raw_version_callers glob: pattern cannot be empty");
    }
    for expanded in expand_braces(pattern)? {
        if expanded.trim().is_empty() {
            bail!("invalid raw_version_callers glob `{pattern}`: expanded pattern cannot be empty");
        }
        compile_caller_glob(&expanded, pattern)?;
    }
    Ok(())
}

pub(crate) fn matching_caller_pattern<'a>(
    caller: &CallerProcess,
    patterns: &'a [String],
) -> Result<Option<&'a str>> {
    for pattern in patterns {
        if matches_caller_pattern(caller, pattern)? {
            return Ok(Some(pattern.as_str()));
        }
    }
    Ok(None)
}

pub(crate) fn detect_parent_process() -> Option<CallerProcess> {
    detect_parent_process_os().map(CallerProcess::with_resolved_script)
}

impl CallerProcess {
    pub(crate) fn from_parts(
        comm: Option<String>,
        exe: Option<String>,
        argv: Vec<String>,
        cmdline: Option<String>,
    ) -> Self {
        let cmdline = cmdline.unwrap_or_else(|| argv.join(" "));
        Self {
            comm,
            exe,
            argv,
            cmdline,
            resolved_script: None,
        }
    }

    fn with_resolved_script(mut self) -> Self {
        if let Some(script) = self.script_path() {
            let path = Path::new(script);
            if path.is_absolute() {
                if let Ok(canonical) = std::fs::canonicalize(path) {
                    let canonical = canonical.to_string_lossy().into_owned();
                    if canonical != script {
                        self.resolved_script = Some(canonical);
                    }
                }
            }
        }
        self
    }

    pub(crate) fn debug_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(comm) = self.comm.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("comm={comm}"));
        }
        if let Some(script) = self.script_path() {
            parts.push(format!("script={script}"));
        } else if let Some(exe) = self.exe.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("exe={exe}"));
        }
        if !self.cmdline.is_empty() {
            parts.push(format!("cmdline={:?}", self.cmdline));
        }
        if parts.is_empty() {
            "unknown".to_owned()
        } else {
            parts.join(" ")
        }
    }

    fn script_path(&self) -> Option<&str> {
        extract_command_and_script(&self.argv, self.exe.as_deref()).1
    }

    fn name_candidates(&self) -> Vec<&str> {
        let mut names = Vec::new();
        let (effective_cmd, script) = extract_command_and_script(&self.argv, self.exe.as_deref());

        if let Some(comm) = self.comm.as_deref().filter(|s| !s.is_empty()) {
            push_unique(&mut names, comm);
            if comm.contains('/') {
                if let Some(base) = path_basename(comm) {
                    push_unique(&mut names, strip_login_dash(base));
                }
            }
        }
        if let Some(exe) = self.exe.as_deref().and_then(path_basename) {
            push_unique(&mut names, exe);
        }
        if let Some(argv0) = self.argv.first().and_then(|s| path_basename(s)) {
            push_unique(&mut names, strip_login_dash(argv0));
        }
        if let Some(cmd) = effective_cmd.and_then(path_basename) {
            push_unique(&mut names, strip_login_dash(cmd));
        }
        if let Some(script) = script.and_then(path_basename) {
            push_unique(&mut names, script);
        }
        if let Some(resolved) = self.resolved_script.as_deref().and_then(path_basename) {
            push_unique(&mut names, resolved);
        }

        names
    }

    fn path_candidates(&self) -> Vec<&str> {
        let mut paths = Vec::new();
        let (effective_cmd, script) = extract_command_and_script(&self.argv, self.exe.as_deref());

        if let Some(exe) = self.exe.as_deref().filter(|s| !s.is_empty()) {
            push_unique(&mut paths, exe);
        }
        if let Some(comm) = self.comm.as_deref().filter(|s| s.contains('/')) {
            push_unique(&mut paths, comm);
        }
        if let Some(argv0) = self.argv.first().filter(|s| s.contains('/')) {
            push_unique(&mut paths, argv0.as_str());
        }
        if let Some(cmd) = effective_cmd.filter(|s| s.contains('/')) {
            push_unique(&mut paths, cmd);
        }
        if let Some(script) = script.filter(|s| !s.is_empty()) {
            push_unique(&mut paths, script);
        }
        if let Some(resolved) = self.resolved_script.as_deref().filter(|s| !s.is_empty()) {
            push_unique(&mut paths, resolved);
        }

        paths
    }
}

fn matches_caller_pattern(caller: &CallerProcess, raw_pattern: &str) -> Result<bool> {
    for expanded in expand_braces(raw_pattern)? {
        if matches_expanded_caller_pattern(caller, &expanded, raw_pattern)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn matches_expanded_caller_pattern(
    caller: &CallerProcess,
    expanded_pattern: &str,
    raw_pattern: &str,
) -> Result<bool> {
    let pattern = compile_caller_glob(expanded_pattern, raw_pattern)?;
    let options = caller_glob_match_options();

    if is_cmdline_pattern(expanded_pattern) {
        return Ok(!caller.cmdline.is_empty() && pattern.matches_with(&caller.cmdline, options));
    }

    if expanded_pattern.contains('/') {
        return Ok(caller
            .path_candidates()
            .into_iter()
            .any(|candidate| pattern.matches_with(candidate, options)));
    }

    Ok(caller
        .name_candidates()
        .into_iter()
        .any(|candidate| pattern.matches_with(candidate, options)))
}

fn compile_caller_glob(expanded_pattern: &str, raw_pattern: &str) -> Result<Pattern> {
    let expanded = if !is_cmdline_pattern(expanded_pattern) && expanded_pattern.contains('/') {
        expand_home(expanded_pattern)
    } else {
        expanded_pattern.to_owned()
    };
    Pattern::new(&expanded)
        .with_context(|| format!("invalid raw_version_callers glob `{raw_pattern}`"))
}

fn expand_braces(pattern: &str) -> Result<Vec<String>> {
    expand_braces_inner(pattern, pattern, 0)
}

fn expand_braces_inner(input: &str, raw_pattern: &str, depth: usize) -> Result<Vec<String>> {
    let Some(open) = find_top_level_open_brace(input, raw_pattern)? else {
        return Ok(vec![input.to_owned()]);
    };

    if depth >= MAX_BRACE_DEPTH {
        bail!(
            "invalid raw_version_callers glob `{raw_pattern}`: brace nesting exceeds {MAX_BRACE_DEPTH}"
        );
    }

    let (alternatives, close) = split_brace_group(input, open, raw_pattern)?;
    let prefix = &input[..open];
    let suffix = &input[close + 1..];

    let mut expanded_alts = Vec::new();
    for alt in alternatives {
        let parts = expand_braces_inner(alt, raw_pattern, depth + 1)?;
        if expanded_alts.len() + parts.len() > MAX_BRACE_EXPANSIONS {
            bail!(
                "invalid raw_version_callers glob `{raw_pattern}`: brace expansion exceeds {MAX_BRACE_EXPANSIONS} patterns"
            );
        }
        expanded_alts.extend(parts);
    }

    let expanded_suffixes = expand_braces_inner(suffix, raw_pattern, depth)?;
    if expanded_alts.len().saturating_mul(expanded_suffixes.len()) > MAX_BRACE_EXPANSIONS {
        bail!(
            "invalid raw_version_callers glob `{raw_pattern}`: brace expansion exceeds {MAX_BRACE_EXPANSIONS} patterns"
        );
    }

    let mut results = Vec::with_capacity(expanded_alts.len() * expanded_suffixes.len());
    for alt in &expanded_alts {
        for suf in &expanded_suffixes {
            let mut combined = String::with_capacity(prefix.len() + alt.len() + suf.len());
            combined.push_str(prefix);
            combined.push_str(alt);
            combined.push_str(suf);
            results.push(combined);
        }
    }
    Ok(results)
}

fn find_top_level_open_brace(input: &str, raw_pattern: &str) -> Result<Option<usize>> {
    let mut in_brackets = false;
    let mut escaped = false;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' if !in_brackets => in_brackets = true,
            ']' if in_brackets => in_brackets = false,
            '{' if !in_brackets => return Ok(Some(idx)),
            '}' if !in_brackets => {
                bail!("invalid raw_version_callers glob `{raw_pattern}`: unmatched `}}`");
            }
            _ => {}
        }
    }
    Ok(None)
}

fn split_brace_group<'a>(
    input: &'a str,
    open: usize,
    raw_pattern: &str,
) -> Result<(Vec<&'a str>, usize)> {
    let mut alternatives = Vec::new();
    let mut start = open + 1;
    let mut nested = 0usize;
    let mut in_brackets = false;
    let mut escaped = false;

    for (rel_idx, ch) in input[open + 1..].char_indices() {
        let idx = open + 1 + rel_idx;
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' if !in_brackets => in_brackets = true,
            ']' if in_brackets => in_brackets = false,
            '{' if !in_brackets => nested += 1,
            ',' if !in_brackets && nested == 0 => {
                alternatives.push(&input[start..idx]);
                start = idx + 1;
            }
            '}' if !in_brackets => {
                if nested == 0 {
                    alternatives.push(&input[start..idx]);
                    return Ok((alternatives, idx));
                }
                nested -= 1;
            }
            _ => {}
        }
    }

    bail!("invalid raw_version_callers glob `{raw_pattern}`: unclosed `{{`")
}

fn is_cmdline_pattern(pattern: &str) -> bool {
    pattern.chars().any(char::is_whitespace)
}

fn caller_glob_match_options() -> MatchOptions {
    MatchOptions {
        case_sensitive: true,
        require_literal_separator: false,
        require_literal_leading_dot: false,
    }
}

fn extract_command_and_script<'a>(
    argv: &'a [String],
    exe: Option<&'a str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let Some(argv0) = argv.first() else {
        return (None, None);
    };

    let mut idx = 0;
    if path_basename(argv0) == Some("env") {
        let Some(next_idx) = skip_env_prefix(argv) else {
            return (Some(argv0.as_str()), None);
        };
        idx = next_idx;
    }

    let cmd = argv[idx].as_str();
    let kind = interpreter_kind(cmd).or_else(|| {
        if idx == 0 {
            exe.and_then(interpreter_kind)
        } else {
            None
        }
    });

    let script = kind.and_then(|kind| extract_script_arg(kind, &argv[idx + 1..]));
    (Some(cmd), script)
}

fn skip_env_prefix(argv: &[String]) -> Option<usize> {
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if arg == "-S" || arg == "--split-string" || arg.starts_with("--split-string=") {
            return None;
        }
        if matches!(
            arg,
            "-u" | "-C"
                | "--unset"
                | "--chdir"
                | "--block-signal"
                | "--default-signal"
                | "--ignore-signal"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            i += 1;
            continue;
        }
        if is_env_assignment(arg) {
            i += 1;
            continue;
        }
        break;
    }
    (i < argv.len()).then_some(i)
}

fn is_env_assignment(arg: &str) -> bool {
    arg.find('=').is_some_and(|pos| pos > 0)
}

fn interpreter_kind(program: &str) -> Option<InterpreterKind> {
    let name = strip_login_dash(path_basename(program)?);
    if matches!(name, "node" | "nodejs") {
        return Some(InterpreterKind::Node);
    }
    if matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" | "fish"
    ) {
        return Some(InterpreterKind::Shell);
    }
    if is_python_name(name) {
        return Some(InterpreterKind::Python);
    }
    if matches!(name, "ruby" | "perl") {
        return Some(InterpreterKind::RubyOrPerl);
    }
    if matches!(name, "bun" | "deno") {
        return Some(InterpreterKind::BunOrDeno);
    }
    None
}

fn is_python_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("python") else {
        return false;
    };
    rest.is_empty() || rest.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
}

fn extract_script_arg(kind: InterpreterKind, args: &[String]) -> Option<&str> {
    match kind {
        InterpreterKind::Node => extract_node_script(args),
        InterpreterKind::Shell => extract_shell_script(args),
        InterpreterKind::Python => extract_python_script(args),
        InterpreterKind::RubyOrPerl => extract_ruby_or_perl_script(args),
        InterpreterKind::BunOrDeno => extract_bun_or_deno_script(args),
    }
}

fn extract_node_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return args.get(i + 1).map(String::as_str);
        }
        if matches!(
            arg,
            "-e" | "--eval" | "-p" | "--print" | "-c" | "--check" | "-i" | "--interactive"
        ) || arg.starts_with("--eval=")
            || arg.starts_with("--print=")
        {
            return None;
        }
        if matches!(
            arg,
            "-r" | "--require"
                | "--import"
                | "-C"
                | "--conditions"
                | "--loader"
                | "--experimental-loader"
                | "--env-file"
                | "--env-file-if-exists"
                | "--inspect-port"
                | "--redirect-warnings"
                | "--title"
                | "--input-type"
                | "--cpu-prof-dir"
                | "--cpu-prof-name"
                | "--heap-prof-dir"
                | "--heap-prof-name"
                | "--diagnostic-dir"
                | "--openssl-config"
                | "--test-name-pattern"
                | "--test-reporter"
                | "--test-reporter-destination"
                | "--watch-path"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn extract_shell_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return args.get(i + 1).map(String::as_str);
        }
        if arg == "--command" || arg.starts_with("--command=") {
            return None;
        }
        if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
            if arg[1..].contains('c') || arg[1..].contains('s') {
                return None;
            }
            if matches!(arg, "-o" | "-O") {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if matches!(arg, "+o" | "+O" | "--rcfile" | "--init-file") {
            i += 2;
            continue;
        }
        if arg.starts_with('-') || arg.starts_with('+') {
            i += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn extract_python_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return args.get(i + 1).map(String::as_str).filter(|s| *s != "-");
        }
        if arg == "-" {
            return None;
        }
        if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
            if arg[1..].contains('c') || arg[1..].contains('m') {
                return None;
            }
            if matches!(arg, "-W" | "-X") {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if arg == "--check-hash-based-pycs" {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn extract_ruby_or_perl_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return args.get(i + 1).map(String::as_str);
        }
        if matches!(arg, "-e" | "-E") {
            return None;
        }
        if matches!(arg, "-I" | "-r" | "-C" | "-F") {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn extract_bun_or_deno_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    let mut after_run = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return args.get(i + 1).map(String::as_str);
        }
        if matches!(arg, "-e" | "--eval" | "-p" | "--print")
            || arg.starts_with("--eval=")
            || arg.starts_with("--print=")
        {
            return None;
        }
        if matches!(
            arg,
            "--cwd" | "-c" | "--config" | "--env-file" | "--preload" | "-r" | "--conditions"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        if !after_run && arg == "run" {
            after_run = true;
            i += 1;
            continue;
        }
        if after_run || looks_like_script_path(arg) {
            return Some(arg);
        }
        return None;
    }
    None
}

fn looks_like_script_path(arg: &str) -> bool {
    arg.contains('/')
        || arg.ends_with(".js")
        || arg.ends_with(".mjs")
        || arg.ends_with(".cjs")
        || arg.ends_with(".ts")
        || arg.ends_with(".mts")
        || arg.ends_with(".cts")
        || arg.ends_with(".jsx")
        || arg.ends_with(".tsx")
}

fn path_basename(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    trimmed.rsplit('/').next().filter(|s| !s.is_empty())
}

fn strip_login_dash(name: &str) -> &str {
    name.strip_prefix('-').unwrap_or(name)
}

fn push_unique<'a>(list: &mut Vec<&'a str>, value: &'a str) {
    if !value.is_empty() && !list.contains(&value) {
        list.push(value);
    }
}

#[cfg(target_os = "linux")]
fn detect_parent_process_os() -> Option<CallerProcess> {
    let ppid = std::os::unix::process::parent_id();
    let proc_dir = format!("/proc/{ppid}");

    let comm = std::fs::read_to_string(format!("{proc_dir}/comm"))
        .ok()
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
        .filter(|s| !s.is_empty());

    let exe = std::fs::read_link(format!("{proc_dir}/exe"))
        .ok()
        .map(|path| {
            let text = path.to_string_lossy().into_owned();
            text.strip_suffix(" (deleted)").unwrap_or(&text).to_owned()
        })
        .filter(|s| !s.is_empty());

    let argv = std::fs::read(format!("{proc_dir}/cmdline"))
        .ok()
        .map(|bytes| parse_nul_cmdline(&bytes))
        .unwrap_or_default();

    if comm.is_none() && exe.is_none() && argv.is_empty() {
        return None;
    }

    Some(CallerProcess::from_parts(comm, exe, argv, None))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn detect_parent_process_os() -> Option<CallerProcess> {
    let ppid = std::os::unix::process::parent_id().to_string();
    let comm = run_ps_field(&ppid, "comm=");
    let args = run_ps_field(&ppid, "args=");

    if comm.is_none() && args.is_none() {
        return None;
    }

    let exe = comm.as_ref().filter(|value| value.contains('/')).cloned();
    let argv = args
        .as_deref()
        .map(|line| line.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();

    Some(CallerProcess::from_parts(comm, exe, argv, args))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn run_ps_field(ppid: &str, field: &str) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-ww", "-o", field, "-p", ppid])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(not(unix))]
fn detect_parent_process_os() -> Option<CallerProcess> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_nul_cmdline(bytes: &[u8]) -> Vec<String> {
    let mut parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home_dir;

    fn caller(comm: Option<&str>, exe: Option<&str>, argv: &[&str]) -> CallerProcess {
        CallerProcess::from_parts(
            comm.map(str::to_owned),
            exe.map(str::to_owned),
            argv.iter().map(|s| (*s).to_owned()).collect(),
            None,
        )
    }

    #[test]
    fn parses_linux_nul_separated_cmdline() {
        assert_eq!(
            parse_nul_cmdline(b"node\0/path/to/vite-plus/bin/vp\0install\0--prod\0"),
            vec!["node", "/path/to/vite-plus/bin/vp", "install", "--prod"]
        );
        assert!(parse_nul_cmdline(b"").is_empty());
        assert!(parse_nul_cmdline(b"\0\0").is_empty());
    }

    #[test]
    fn matches_linux_vite_plus_node_wrapper() {
        let proc = caller(
            Some("node-MainThread"),
            Some("/home/me/.local/share/mise/installs/node/26.14.0/bin/node"),
            &[
                "node",
                "/home/me/project/node_modules/.bin/../.aube/vite-plus@1.9.0/node_modules/vite-plus/bin/vp",
                "install",
                "--prod",
            ],
        );

        assert!(matches_caller_pattern(&proc, "vp").unwrap());
        assert!(matches_caller_pattern(&proc, "*/vite-plus/bin/vp").unwrap());
        assert!(matches_caller_pattern(&proc, "**/vite-plus/bin/vp").unwrap());
        assert!(matches_caller_pattern(&proc, "node */vite-plus/bin/vp *").unwrap());
        assert!(matches_caller_pattern(&proc, "*vite-plus/bin/vp install*").unwrap());
        assert!(!matches_caller_pattern(&proc, "corepack").unwrap());
        assert!(!matches_caller_pattern(&proc, "*/other/bin/vp").unwrap());
        assert!(!matches_caller_pattern(&proc, "node */vite-plus/bin/vp build*").unwrap());
    }

    #[test]
    fn matches_macos_vite_plus_node_wrapper() {
        let proc = CallerProcess::from_parts(
            Some("node".to_owned()),
            None,
            vec![
                "node".to_owned(),
                "/Users/me/project/node_modules/.bin/../.aube/vite-plus@1.9.0/node_modules/vite-plus/bin/vp".to_owned(),
                "install".to_owned(),
                "--prod".to_owned(),
            ],
            Some(
                "node /Users/me/project/node_modules/.bin/../.aube/vite-plus@1.9.0/node_modules/vite-plus/bin/vp install --prod"
                    .to_owned(),
            ),
        );

        assert!(matches_caller_pattern(&proc, "vp").unwrap());
        assert!(matches_caller_pattern(&proc, "*/vite-plus/bin/vp").unwrap());
        assert!(matches_caller_pattern(&proc, "node */vite-plus/bin/vp *").unwrap());
    }

    #[test]
    fn matches_native_binary_and_wildcard_patterns() {
        let proc = caller(
            Some("vp"),
            Some("/opt/homebrew/bin/vp"),
            &["/opt/homebrew/bin/vp", "install"],
        );

        assert!(matches_caller_pattern(&proc, "vp").unwrap());
        assert!(matches_caller_pattern(&proc, "v*").unwrap());
        assert!(matches_caller_pattern(&proc, "*").unwrap());
        assert!(matches_caller_pattern(&proc, "/opt/homebrew/bin/vp").unwrap());
        assert!(!matches_caller_pattern(&proc, "/usr/local/bin/vp").unwrap());
    }

    #[test]
    fn skips_node_and_env_flags_to_find_script() {
        let proc = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &[
                "/usr/bin/env",
                "NODE_ENV=production",
                "-u",
                "DEBUG",
                "node",
                "--enable-source-maps",
                "-r",
                "dotenv/config",
                "/srv/app/node_modules/vite-plus/bin/vp",
                "install",
            ],
        );

        assert_eq!(
            proc.script_path(),
            Some("/srv/app/node_modules/vite-plus/bin/vp")
        );
        assert!(matches_caller_pattern(&proc, "vp").unwrap());
        assert!(matches_caller_pattern(&proc, "*/vite-plus/bin/vp").unwrap());
    }

    #[test]
    fn does_not_treat_inline_shell_or_node_eval_as_script_name() {
        let bash_c = caller(
            Some("bash"),
            Some("/usr/bin/bash"),
            &["bash", "-c", "vp; pnpm --version"],
        );
        let bash_lc = caller(Some("bash"), Some("/usr/bin/bash"), &["bash", "-lc", "vp"]);
        let node_e = caller(Some("node"), Some("/usr/bin/node"), &["node", "-e", "vp"]);
        let login_zsh = caller(Some("zsh"), Some("/bin/zsh"), &["-zsh"]);

        assert!(!matches_caller_pattern(&bash_c, "vp").unwrap());
        assert!(!matches_caller_pattern(&bash_lc, "vp").unwrap());
        assert!(!matches_caller_pattern(&node_e, "vp").unwrap());
        assert!(!matches_caller_pattern(&login_zsh, "vp").unwrap());
        assert!(matches_caller_pattern(&login_zsh, "zsh").unwrap());
    }

    #[test]
    fn expands_tilde_in_caller_path_patterns() {
        let script = home_dir().join("bin/vp");
        let script_str = script.to_string_lossy().into_owned();
        let proc = caller(Some("sh"), Some("/bin/sh"), &["sh", &script_str]);

        assert!(matches_caller_pattern(&proc, "~/bin/vp").unwrap());
        assert!(matches_caller_pattern(&proc, "~/bin/*").unwrap());
        assert!(!matches_caller_pattern(&proc, "~/other/vp").unwrap());
    }

    #[test]
    fn matches_bun_and_python_scripts_without_matching_subcommands() {
        let bun_run = caller(
            Some("bun"),
            Some("/usr/local/bin/bun"),
            &[
                "bun",
                "run",
                "/repo/node_modules/vite-plus/bin/vp",
                "install",
            ],
        );
        let bun_install = caller(Some("bun"), Some("/usr/local/bin/bun"), &["bun", "install"]);
        let py_script = caller(
            Some("python3"),
            Some("/usr/bin/python3.12"),
            &["python3.12", "-u", "/opt/tools/helper.py"],
        );
        let py_module = caller(
            Some("python3"),
            Some("/usr/bin/python3.12"),
            &["python3.12", "-m", "vp"],
        );

        assert!(matches_caller_pattern(&bun_run, "vp").unwrap());
        assert!(!matches_caller_pattern(&bun_install, "install").unwrap());
        assert!(matches_caller_pattern(&py_script, "helper.py").unwrap());
        assert!(!matches_caller_pattern(&py_module, "vp").unwrap());
    }

    #[test]
    fn validates_caller_patterns() {
        assert!(validate_caller_pattern("vp").is_ok());
        assert!(validate_caller_pattern("{vp,corepack}").is_ok());
        assert!(validate_caller_pattern("*/vite-plus/bin/vp").is_ok());
        assert!(validate_caller_pattern("node */vite-plus/bin/vp {install,add,update}*").is_ok());
        assert!(validate_caller_pattern("*vite-plus/bin/vp install{, *}").is_ok());
        assert!(validate_caller_pattern("").is_err());
        assert!(validate_caller_pattern("   ").is_err());
        assert!(validate_caller_pattern("[").is_err());
        assert!(validate_caller_pattern("{vp,corepack").is_err());
        assert!(validate_caller_pattern("vp,corepack}").is_err());
        assert!(validate_caller_pattern("{vp,corepack}}").is_err());
        assert!(validate_caller_pattern("{,}").is_err());
        assert!(validate_caller_pattern("{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}").is_err());
    }

    #[test]
    fn expands_and_matches_fast_glob_style_braces() {
        assert_eq!(
            expand_braces("a{b,c{d,e}}f").unwrap(),
            vec!["abf", "acdf", "acef"]
        );
        assert_eq!(
            expand_braces("{a,b}-{c,d}").unwrap(),
            vec!["a-c", "a-d", "b-c", "b-d"]
        );
        assert_eq!(
            expand_braces("*vite-plus/bin/vp install{, *}").unwrap(),
            vec!["*vite-plus/bin/vp install", "*vite-plus/bin/vp install *"]
        );

        let vp_install_bare = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &["node", "/repo/node_modules/vite-plus/bin/vp", "install"],
        );
        let vp_install_prod = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &[
                "node",
                "/repo/node_modules/vite-plus/bin/vp",
                "install",
                "--prod",
            ],
        );
        let vp_install_other = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &["node", "/repo/node_modules/vite-plus/bin/vp", "install-foo"],
        );
        let vp_add = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &[
                "node",
                "/repo/node_modules/vite-plus/bin/vp",
                "add",
                "react",
            ],
        );
        let vp_build = caller(
            Some("node"),
            Some("/usr/bin/node"),
            &["node", "/repo/node_modules/vite-plus/bin/vp", "build"],
        );

        let pattern = "*vite-plus/bin/vp {install,add}{, *}";
        assert!(matches_caller_pattern(&vp_install_bare, pattern).unwrap());
        assert!(matches_caller_pattern(&vp_install_prod, pattern).unwrap());
        assert!(matches_caller_pattern(&vp_add, pattern).unwrap());
        assert!(!matches_caller_pattern(&vp_install_other, pattern).unwrap());
        assert!(!matches_caller_pattern(&vp_build, pattern).unwrap());

        let mixed = "{corepack,*/vite-plus/bin/vp}";
        assert!(matches_caller_pattern(&vp_build, mixed).unwrap());
    }
}
