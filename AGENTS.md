# numero

Numero is a text calculator for Linux and macOS that copies the behaviour of Numi 3.35. Stack: a Rust workspace, the app on GPUI Kit, JavaScript extensions on QuickJS, a Nix dev shell. `README.md` lists the crates under Layout.

Read before you change anything:

- `GLOSSARY.md`: the domain's words. Use them in code, docs and prompts.
- `docs/adr/`: the load-bearing decisions. A change that contradicts one adds an ADR that supersedes it.
- `.ensemblr-factory/verify.md`: the checks a change passes before it is done.
- `docs/numi-spec.md` for engine behaviour, `docs/numi-spec-ui.md` for the app's: what Numi does is the default. A deliberate difference goes under "Deliberate deviations from Numi" in `docs/numi-spec.md`, and each oracle row it moves into `ALLOWED` in `crates/numero-engine/tests/oracle.rs`.

## Gates

Each command checks and changes no file. Rows with `local` run on this machine, through Ensemblr's compute queue; rows with `CI` run in the repo's own CI, on Linux and macOS.

| Gate | Command | Where |
| --- | --- | --- |
| format | `nix develop -c just fmt-check` | local, CI |
| lint | `nix develop -c just clippy` | local, CI |
| test | `nix develop -c just test` | local, CI |
| build | `nix develop -c cargo build --release --locked -p numero-app -p numero-cli` | local, CI |

## Working here

- `just`, `cargo-nextest` and the pinned toolchain live in the dev shell: prefix every command with `nix develop -c`.
- One test: `nix develop -c cargo nextest run -p <crate> <name>`.
- Start the app with `NUMERO_NO_SINGLE_INSTANCE=1` to run your build beside a Numero that is already open. Without it, the launch hands over to the open one and exits.
- There is no capture script, and the pinned `gpui-kit` has no `driver` feature. For a UI change, start the app and capture its window with the system's tool: `screencapture` on macOS, the desktop's own on Linux.
- `gpui-kit` and `gpui-component` are pinned to one version. Bump both together, as a change of its own.

## Conventions

- `.env.example` lists every environment variable the app reads. Secrets come from Infisical, Ensemblr Secret rows or CI variables, never from a file.
- A dev server binds `${ENSEMBLR_PORT:-<framework default>}`.
- Commit messages are `<type>: <description>`. Commits and change requests carry no AI attribution.

## Factory

This repo follows the ensemblr-factory repo contract: pack `gpui-desktop`, base branch `master`.

| File | Holds |
| --- | --- |
| `.ensemblr-factory/verify.md` | the verify checklist and the visual matrix |
| `.ensemblr/settings.toml` | setup and run scripts, the automations with their ready markers, the tracker scope |
| `.out-of-scope/<slug>.md` | one rejected idea per file; read before proposing one |

A `.out-of-scope/` file:

```markdown
# <Title of the rejected idea>

**Decision:** <one sentence>
**Why:**
- <reason>
**Rejected in:** <item ref or change request>
```
