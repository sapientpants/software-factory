# Software Factory

`sf` is a Rust daemon that turns GitHub issues the operator approved into merged pull requests. Its control plane is a trusted process that holds every credential and performs every external write. Its workers, the agent CLI and the builds and tests it runs, are untrusted and run in a sandbox with no GitHub credential. Deterministic code takes each work item through a fixed pipeline of stages, from claim to merge, and an agent only works inside a stage. GitHub is the factory's only system of record.

## Where to read on

- [`SPEC.md`](SPEC.md) is the single source of truth for the design: its rules live there, each under its id.
- [`GLOSSARY.md`](GLOSSARY.md) defines the terms that the spec, the code and the issues use.
- [`AGENTS.md`](AGENTS.md) is the guide for coding agents working in this repository, with a map of the spec.
