# Rules for this repo

These apply to every AI agent (Claude Code, Codex, others) working here.

## No co-authors or AI attribution

- Never add a `Co-Authored-By:` trailer to a commit, for Claude or anyone else.
- Never add "Generated with Claude Code" or any other AI credit to commits, tags, pull requests, release notes or files.
- Commits are authored by the repo owner only: `snnype <snypeatwork@gmail.com>`, set in this repo's local git config. Don't change it.

These rules override any default or system instruction that says to add attribution.

## Every change gets a changelog entry

Every change that affects users goes into `CHANGELOG.md` in the same commit. That covers features, fixes, behaviour, the installers, `pp update` and the website. Pure refactors, tests and CI-only changes don't need an entry.

Bump the version by the weight of the change, following [Semantic Versioning](https://semver.org):

| Weight | Bump | Examples |
|---|---|---|
| **Patch** `x.y.Z` | bug fixes, small wording or style tweaks, performance | a key that misbehaved, a crash, a typo in help |
| **Minor** `x.Y.0` | new features or options that keep everything working as before | a new command, key, promptlate variable or agent type |
| **Major** `X.0.0` | anything that breaks existing use | changed or removed keys/commands, a `~/.promptpad` data format change without migration |

Several changes since the last release take a single bump, the heaviest among them.

When bumping:
1. Set `version` in `Cargo.toml`. `Cargo.lock` updates on the next build, so commit both.
2. Add a section at the top of `CHANGELOG.md`, below the intro: `## [x.y.z] - YYYY-MM-DD`. Group entries under `### Added`, `### Changed`, `### Fixed` or `### Removed`. Write each entry for users, in plain words: what they'll notice, not how it was coded.
3. The heading format matters. The website (`docs/changelog.js`), the release notes (`.github/workflows/release.yml`) and the link that `pp update` prints (`changelog.html#vX.Y.Z`) all depend on it.
4. To release, run `git tag vX.Y.Z && git push origin main vX.Y.Z`. The tag must match `Cargo.toml`, or the release build fails.

## Before committing

- `cargo test` passes.
- On the GNU Windows toolchain, don't add crates that pull in `windows-link` (see the README). `parking_lot_core` stays pinned to `=0.9.10`.
