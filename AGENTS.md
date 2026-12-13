# Agent Instructions

## Project overview

aubeshim is a small Rust command dispatcher. When installed as `bun`, `npm`,
`pnpm`, or `yarn` on PATH, it routes commands to `aube` where the command shape
is compatible and falls back to the real package manager otherwise.

## Conventions

- Single-binary Rust crate with most behavior in `src/lib.rs`.
- Keep dependencies minimal.
- Keep comments sparse and focused on non-obvious command compatibility.
- Prefer top-down control flow: caller first, then callees.
- When writing bash scripts: `#!/bin/bash`, 4 spaces for indentation, and
  fail-fast dependency checks.

## Dev loop

Run the normal Rust format, clippy, and test checks before handing off changes.

```sh
aube run hooks:check
```

The hook glob filters on changed files, so run the underlying checks directly
before a release:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Migration notes

When a project fails under `aube` or aubeshim after working with npm-style
hoisting, first check whether the project imports transitive dependencies that
are not declared in its own `package.json`. Prefer adding those direct
dependencies before reaching for a hoisted linker setting.

Use a hoisted linker profile as a compatibility fallback for projects whose
dependency trees are too messy to clean up quickly, especially Expo or React
Native apps. Prefer the aubeshim `hoisted` config globs so every package-manager
shim (not just npm) injects `AUBE_NODE_LINKER=hoisted` for matching trees. Keep
`aube.allowBuilds` separate from linker decisions: it handles lifecycle script
approval, while hoisting handles module resolution shape. Switching an existing
isolated install to hoisted usually needs a clean reinstall.

Treat lockfile ownership as a separate compatibility question. A hoisted aube
install can make a local project work while still writing a `package-lock.json`
that npm rejects or that a later frozen aube install cannot reproduce. For
projects with npm coworkers, verify `npm ci` after any aube-authored
`package-lock.json`, or keep npm responsible for writing the lockfile. If a
project is ready to lean fully into aube, consider importing to a native
`aube-lock.yaml` instead of mixing aube lockfile writes with npm workflows.

## Aube bug reports

Use `https://github.com/mwolson/tmp-aube-issues` for minimal public repros of
aube issues found while testing aubeshim migrations. The local checkout lives
under this repo's ignored `min-repros/` directory when present (nested git repo;
not part of the aubeshim commit history). Clone metadata is in `.gitclones`
(gitmodules-compatible keys: `path`, `url`, optional `branch` and `upstream`).
Refresh with `aube run up:git` or `aube run up`.

Before creating or updating a repro:

1. Retest with the current `aube --version` and record the exact version.
2. Check upstream aube issues, discussions, and pull requests for a matching
   report. Upstream accepts real-use bug reports in **GitHub Issues** (using
   `.github/ISSUE_TEMPLATE/bug.yml` with its four required sections) and uses
   Discussions for questions and ideas. Reports found by reading source code or
   asking an agent to search the codebase will be closed upstream; only report
   problems hit during real use. If an existing issue or discussion already
   covers the behavior, cite it instead of making a duplicate minimal repro
   unless the new case adds a clearly useful angle.
3. Read the relevant official docs to make sure the behavior is not intentional,
   especially:

   ```text
   https://aube.en.dev/package-manager/install.html
   https://aube.en.dev/package-manager/workspaces.html
   https://aube.en.dev/package-manager/lockfiles.html
   https://aube.en.dev/package-manager/node-modules.html
   ```

4. File new upstream bug reports as **GitHub Issues** in `aubepkg/aube` using
   the four sections from `.github/ISSUE_TEMPLATE/bug.yml`: "What were you
   trying to do when you hit this?", "What you ran", "What happened", and
   "Version". Use Discussions only for questions or design ideas.
5. End every upstream issue, discussion post, and comment with Mike's standard
   footer, set off by a horizontal rule (a blank line, `---`, a blank line), for
   example
   `Sent by Mike's agent (Claude Opus 5.5 in T3 Code, Claude Code harness)`. Do
   not name private projects (such as Alairo's repos) in public posts or repro
   cases; describe them generically.

When a maintainer asks for a test against an unreleased fix PR, use the PR's CI
artifact instead of building aube locally:

1. Find the PR's `ci` workflow run and confirm its `head_sha` matches the PR
   head. The `ci / build (ubuntu-latest)` job uploads an `aube-ubuntu-latest`
   artifact once it finishes, even while other jobs are still running.
2. Download it into the repro repo's ignored `tmp/`:

   ```sh
   gh run download <run-id> -R aubepkg/aube -n aube-ubuntu-latest \
       -D tmp/aube-pr<n>
   chmod +x tmp/aube-pr<n>/aube
   ```

   It is a debug build and reports a version like `2.6.1-DEBUG`.

3. Run the case with `AUBE_BIN=../tmp/aube-pr<n>/aube ./repro.sh`, then run it
   again with the released `aube` as a same-machine control. Report both results
   on the discussion with the PR head SHA. Leave the case under Open until a
   release ships the fix.

When an upstream issue or discussion is fixed:

1. Retest the minimal repro with the current `aube --version` and update the
   case list in the repro repo README (move Open to Fixed, record fix version
   and PR).
2. For GitHub Issues and discussions that upstream's `link-discussions` workflow
   already closed as `RESOLVED`, leave them closed without adding extra noise.
3. If an older discussion is still open after the fix ships, verify the repro on
   the shipping version, post a one-line confirmation comment (with Mike's
   footer), and close it as `RESOLVED` via GraphQL `closeDiscussion` (matching
   upstream's workflow instead of leaving it open with an Answer).

Repro conventions:

- Keep each case in its own directory with a short, descriptive name.
- Keep manifests as small as possible. Remove unrelated scripts, dev
  dependencies, tool config, app metadata, and private package names once the
  repro still triggers.
- Reduce dependencies aggressively. Keep removing package dependencies until the
  issue no longer reproduces, then keep the smallest dependency set that still
  makes the problem happen. If the lockfile shape matters, prune unrelated
  lockfile entries too while preserving the failing behavior.
- Preserve only the lockfile state needed to show the problem. If the repro
  depends on an intentionally stale lockfile, document that in the README or
  script output.
- For npm lockfile repros, make sure the pre-aube lockfile is a lockfile npm can
  actually produce or accept. Avoid hand-pruning `package-lock.json` into a
  state that makes aube fail but could not come from an npm workflow. Record the
  npm version and exact command arguments used to produce or validate the
  lockfile. If the current npm does not reproduce a real project's lock shape,
  try relevant older npm versions before giving up on minimization.
- Add or update the root README case list with the observed aube version for
  each issue, so later cases can be compared across releases.
- Include a `repro.sh` for each case. Use `#!/bin/bash`, `set -euo pipefail`,
  fail fast when required tools are missing, and use normal test semantics: exit
  zero when aube behaves correctly and non-zero when the issue is observed.
- Do not commit `node_modules` or generated runtime artifacts. Keep
  `node_modules/` ignored in the repro repo.
- Do not commit discussion drafts or report prose to the repro repo unless the
  user explicitly asks. Present draft upstream text in the chat as markdown
  blocks. Wrap the whole draft in four-backtick `markdown` fences so nested code
  blocks are preserved. Inside the draft, use list items for metadata such as
  repo and case, and use fenced code blocks for commands.

For lockfile reports, test the full lifecycle when relevant: the repair or
rewrite command, the resulting lockfile shape, a clean frozen aube install, and
the original package manager's response when compatibility is part of the claim.

## Releasing

1. Check for uncommitted changes and fetch tags:

   ```sh
   git status
   git fetch --tags
   ```

2. Run the full checks listed above. The pre-commit hook alone can skip Rust
   checks when the changed file set does not match its globs.

3. If the release changes the version, update `Cargo.toml` and `package.json`,
   run `cargo update -p aubeshim`, and commit the version bump separately with
   message `chore: bump version to <version>`.

4. Push `main`, create and push the release tag:

   ```sh
   git tag v<version>
   git push origin v<version>
   ```

5. Watch the tag-triggered `Publish` workflow. It builds release tarballs,
   creates a draft GitHub release, and publishes the crate:

   ```sh
   gh run list --limit 1
   gh run watch <run-id> --exit-status
   ```

6. If the workflow fails, fix `main`, delete the failed local and remote tag,
   retag the fixed commit, and push the tag again.

7. Review commits since the previous tag, update the draft release notes, then
   publish the draft release. Start with a short summary, group related changes
   under descriptive headings, and avoid a single generic `## Changes` section
   when the release has multiple themes. Put user-visible changes first and
   maintenance details afterward. Keep the "Full Changelog" link at the bottom
   when GitHub generated one. Do not include routine verification sections or
   lists of check commands in public release notes; report validation in the
   chat handoff instead.

8. Install the published release on all three of Mike's computers (`gamelin23`,
   `maxstudio26`, and `zbook26`) right away once the release is good: bump any
   `aubeshim` pin in `~/dotfiles/config/mise/config.toml` (if pinned), commit
   and push `~/dotfiles`, pull `~/dotfiles` on each host, run
   `MISE_MINIMUM_RELEASE_AGE=0 MISE_USE_VERSIONS_HOST=false mise upgrade aubeshim`
   (or `mise install aubeshim`), refresh shims with `aubeshim install --force`
   when shim layout changed, and verify `aubeshim --version` on every host.
   Report an unreachable host instead of skipping it.
