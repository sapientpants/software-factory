# AGENTS.md

This file guides coding agents that work in this repository.

## What this repository is

`sapientpants/sf-scratch`, the scratch repository of the software factory (`sapientpants/software-factory`). Probes of GitHub and development builds of `sf` run against it, and the factory's test issues are filed here. Nothing here is a product: a change is right when it does what its issue asks, and the checks below pass.

It holds one crate, `sf-scratch`, a library with no dependencies, in `src/lib.rs`.

## How work is done here

- Run every check below before you finish. CI runs the same list, and the factory's verify runs the first four:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets --locked -- -D warnings
  cargo nextest run --workspace --locked
  cargo test --doc --workspace --locked
  cargo deny --locked --offline check advisories
  ```

- Add no dependency. The checks run without network access, and the lockfile holds this crate alone.
- Keep the toolchain that `rust-toolchain.toml` names.
- Give every public item a doc comment, every public function an example that runs as a doc test, and every behaviour a unit test in its module.
- Leave `.factory/` as it is unless the issue asks for a change there: it holds the factory's policy for this repository. Leave `.github/` as it is too: it holds the CI workflow.
