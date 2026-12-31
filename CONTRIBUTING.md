# Contributing to agy-cli-tools

Thank you for your interest in contributing to `agy-cli-tools`.

## Development Setup

Requirements:
- Rust toolchain (`cargo` / `rustc`, edition 2021)
- [Bun](https://bun.sh/) (for building the embedded `web/` dashboard)

```bash
git clone https://github.com/Mgrsc/agy-cli-tools.git
cd agy-cli-tools
(cd web && bun install --frozen-lockfile && bun run build)
cargo test --workspace
```

## Verification Before Opening a PR

Run all checks locally before submitting:

```bash
(cd web && bun run build)
cargo test --workspace
cargo clippy --workspace --all-targets
```

- Keep `crates/agy-statusline` dependency-light (`serde`, `serde_json`, `unicode-width` only) to preserve sub-5 ms execution time.
- Route all sensitive/state file writes in `crates/agy-tools` through `fs_atomic`.
- Never commit OAuth secrets, API tokens, or personal machine paths.
- When changing user-facing CLI flags, environment variables, or configuration keys, update both [README.md](./README.md) and [README.zh-CN.md](./README.zh-CN.md).

## Commit Style

Use [Conventional Commits](https://www.conventionalcommits.org/):

- `feat(<scope>): <subject>`
- `fix(<scope>): <subject>`
- `perf(<scope>): <subject>`
- `docs(<scope>): <subject>`
- `refactor(<scope>): <subject>`
- `ci(<scope>): <subject>`

## License

By contributing, you agree that your contributions will be licensed under the [Apache-2.0 License](./LICENSE).
