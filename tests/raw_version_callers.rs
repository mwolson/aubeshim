#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct VersionSandbox {
    dir: tempfile::TempDir,
}

impl VersionSandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let home = dir.path().join("home");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&home).unwrap();

        write_script(
            &bin.join("aube"),
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'aube 2.10.0'; else echo aube \"$@\"; fi\n",
        );
        write_script(
            &bin.join("real-pnpm"),
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ] || [ \"$1\" = \"-v\" ]; then echo '12.26.0'; else echo real-pnpm \"$@\"; fi\n",
        );
        symlink(env!("CARGO_BIN_EXE_aubeshim"), bin.join("pnpm")).unwrap();

        Self { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write_config(&self, content: &str) -> PathBuf {
        let path = self.path("config.toml");
        fs::write(&path, content).unwrap();
        path
    }

    fn write_caller_script(&self, rel: &str) -> PathBuf {
        let script = self.path(rel);
        if let Some(parent) = script.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let pnpm = self.path("bin/pnpm");
        write_script(
            &script,
            &format!(
                "#!/bin/sh\n\"{}\" \"$VERSION_FLAG\"\nstatus=$?\nexit $status\n",
                pnpm.display()
            ),
        );
        script
    }

    fn run_caller(
        &self,
        program: &Path,
        args: &[&str],
        flag: &str,
        config: Option<&Path>,
        envs: &[(&str, &str)],
    ) -> Output {
        let bin = self.path("bin");
        let config_path = config
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.path("missing-config.toml"));
        let output = Command::new(program)
            .args(args)
            .current_dir(self.path("home"))
            .env("VERSION_FLAG", flag)
            .env("AUBESHIM_AUBE", bin.join("aube"))
            .env("AUBESHIM_CONFIG", config_path)
            .env("AUBESHIM_REAL_PNPM", bin.join("real-pnpm"))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("home/.config"))
            .env_remove("AUBESHIM_DEBUG")
            .envs(envs.iter().copied())
            .output()
            .expect("run caller script");
        assert!(
            output.status.success(),
            "caller {} {args:?} failed: {:?}, stderr: {}",
            program.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

fn write_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn default_config_gives_vp_raw_version_and_keeps_hint_for_other_callers() {
    let sandbox = VersionSandbox::new();
    let vp = sandbox.write_caller_script("pkg/vite-plus/bin/vp");
    let other = sandbox.write_caller_script("pkg/other/bin/other-tool");

    for flag in ["--version", "-v"] {
        let vp_out = sandbox.run_caller(&vp, &["install", "--prod"], flag, None, &[]);
        assert_eq!(String::from_utf8(vp_out.stdout).unwrap(), "12.26.0\n");

        let other_out = sandbox.run_caller(&other, &[], flag, None, &[]);
        let other_stdout = String::from_utf8(other_out.stdout).unwrap();
        assert!(
            other_stdout.starts_with("12.26.0\n(shimmed by aubeshim v"),
            "expected shim hint for other-tool ({flag}), got: {other_stdout:?}"
        );
        assert!(
            other_stdout.contains("to aube v2.10.0)"),
            "expected aube version in hint, got: {other_stdout:?}"
        );
    }
}

#[test]
fn path_pattern_distinguishes_specific_vp_and_follows_bin_symlinks() {
    let sandbox = VersionSandbox::new();
    let vp_target = sandbox.write_caller_script("node_modules/.aube/vite-plus/bin/vp");
    let vp_link_dir = sandbox.path("node_modules/.bin");
    fs::create_dir_all(&vp_link_dir).unwrap();
    let vp_link = vp_link_dir.join("vp");
    symlink(&vp_target, &vp_link).unwrap();

    let unrelated_vp = sandbox.write_caller_script("unrelated/bin/vp");
    let config = sandbox.write_config("raw_version_callers = [\"*/vite-plus/bin/vp\"]\n");

    let linked_out = sandbox.run_caller(&vp_link, &["install"], "--version", Some(&config), &[]);
    assert_eq!(String::from_utf8(linked_out.stdout).unwrap(), "12.26.0\n");

    let unrelated_out =
        sandbox.run_caller(&unrelated_vp, &["install"], "--version", Some(&config), &[]);
    let unrelated_stdout = String::from_utf8(unrelated_out.stdout).unwrap();
    assert!(
        unrelated_stdout.contains("(shimmed by aubeshim v"),
        "expected unrelated/bin/vp to keep shim hint, got: {unrelated_stdout:?}"
    );
}

#[test]
fn cmdline_pattern_matches_specific_caller_arguments_and_brace_alternation() {
    let sandbox = VersionSandbox::new();
    let vp = sandbox.write_caller_script("pkg/vite-plus/bin/vp");
    let config =
        sandbox.write_config("raw_version_callers = [\"*vite-plus/bin/vp {install,add}{, *}\"]\n");

    for args in [
        &["install"][..],
        &["install", "--prod"][..],
        &["add", "react"][..],
    ] {
        let out = sandbox.run_caller(&vp, args, "--version", Some(&config), &[]);
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "12.26.0\n",
            "expected raw version for args={args:?}"
        );
    }

    for args in [&["build"][..], &["install-other"][..]] {
        let out = sandbox.run_caller(&vp, args, "--version", Some(&config), &[]);
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            stdout.contains("(shimmed by aubeshim v"),
            "expected non-matching args={args:?} to keep shim hint, got: {stdout:?}"
        );
    }
}

#[test]
fn empty_raw_version_callers_restores_hint_for_vp() {
    let sandbox = VersionSandbox::new();
    let vp = sandbox.write_caller_script("pkg/vite-plus/bin/vp");
    let config = sandbox.write_config("raw_version_callers = []\n");

    let out = sandbox.run_caller(&vp, &["install"], "--version", Some(&config), &[]);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with("12.26.0\n(shimmed by aubeshim v"),
        "expected shim hint when raw_version_callers = [], got: {stdout:?}"
    );
}

#[test]
fn debug_trace_logs_caller_and_matched_raw_version_pattern() {
    let sandbox = VersionSandbox::new();
    let vp = sandbox.write_caller_script("pkg/vite-plus/bin/vp");

    let out = sandbox.run_caller(
        &vp,
        &["install"],
        "--version",
        None,
        &[("AUBESHIM_DEBUG", "1")],
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();

    assert_eq!(stdout, "12.26.0\n");
    assert!(
        stderr.contains("matched raw_version_callers pattern vp"),
        "expected matched pattern in debug stderr, got:\n{stderr}"
    );
    assert!(
        stderr.contains("-> real pnpm:"),
        "expected raw real pnpm route in debug stderr, got:\n{stderr}"
    );
}
