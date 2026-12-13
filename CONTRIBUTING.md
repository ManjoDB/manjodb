# Contributing to ManjoDB

Thank you for your interest. ManjoDB is at the **design stage**: the repository holds an architecture plan, research notes, brand files, and a build scaffold with placeholder code. Nothing has been released. That shapes what is most useful right now.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md). For security problems, do not open an issue; follow [SECURITY.md](SECURITY.md).

## What helps most today

- **Challenge the plan.** Read [`ManjoDB-Grand-Plan.md`](ManjoDB-Grand-Plan.md) and tell us where it is wrong, unclear, or too ambitious. The plan states its assumptions as hypotheses, and a good counterexample is a real contribution.
- **Correct the research.** The notes in [`research/`](research/) cite sources and mark what was not verified. Corrections, better sources, and missing competitors are welcome.
- **Test the query language on paper.** MQL is a candidate, not a settled design. If you write the example queries for your own use case and find they do not work, that is valuable evidence.
- **Share a real workload.** Dependency impact, data lineage, permission explanation, and similar relationship questions drive the design. A description of yours (without private data) helps decide what comes first.
- **Take part in the usability study** when it starts (plan, Appendix C).

## How to propose a change

1. **Open an issue first** for anything beyond a typo or a clear factual correction. Describe the problem before the solution.
2. **Keep pull requests small and focused**, one idea each, with a short explanation of why.
3. **Larger design changes go through an RFC**, as the plan describes (§29). The `rfcs/` directory does not exist yet. Until it does, discuss the proposal in an issue.

## Standards for documents

The documents follow rules that a contribution must keep:

- **Evidence rules.** Do not state a benchmark, a customer result, an adoption number, or an implementation status that does not exist. A claim about another system needs a source. A claim about ManjoDB is a *requirement* or a *hypothesis*, never a result.
- **Say what you did not verify.** Mark vendor claims, snippet-level facts, and anything unchecked as such.
- **One canonical answer.** Each design question has a home section in the plan. Link to it instead of restating it, and update every section a change affects, including examples.
- **Plain, precise language.** Avoid absolute words such as "fast", "safe", "scalable", or "production-ready" unless they are defined or measured.
- **Keep examples consistent with the current MQL grammar** (plan §8 and Appendix A).

## Commit messages

Use short, imperative subjects. When the monorepo exists, we expect conventional commits with the seam as the scope, for example `docs(spec): …` or `fix(mql): …` (see [`research/monorepo-structure.md`](research/monorepo-structure.md)).

## Licensing of contributions

ManjoDB is licensed under the [Apache License 2.0](LICENSE). Under Section 5 of that license, unless you state otherwise, any contribution you intentionally submit is licensed under the same terms. Do not submit anything you do not have the right to contribute.

**Sign-off.** We may adopt the Developer Certificate of Origin (a `Signed-off-by:` line on each commit). That decision is open (plan §29), and **sign-off is not required yet**. If it is adopted, it will be announced here before it applies.

## Code contributions

The repository is an Nx monorepo over a Cargo workspace ([RFC-0000](rfcs/0000-repository-layout.md)). The code is still placeholders; engine work starts at milestone M1 (plan §25).

**Setup.** Install Node.js 26, pnpm 12, and Rust through `rustup`. On Windows, also install the Visual Studio C++ build tools. Then run `pnpm install`.

| To | Run |
| --- | --- |
| Lint, test, and build everything, and check seam rules | `pnpm check` |
| Run only what your change affects | `pnpm exec nx affected -t lint test build` |
| Work on Rust alone | `cargo test`, `cargo clippy --workspace --all-targets` |

**Adding a crate.** Create `crates/<name>/` with a `Cargo.toml` that sets `[package.metadata.nx] tags = ["seam:engine", "type:crate"]` (use the seam it belongs to), then run `cargo check` to update `Cargo.lock`. Nx picks it up without further configuration. If the crate reads files outside its own folder, list them in `[package.metadata.nx] inputs`, or cached results can go stale.

**Seam rules** are in [`tools/boundaries.json`](tools/boundaries.json). A dependency on another seam's built output is declared with `implicitDependencies`.

## Getting help

Open an issue with your question. If it involves a private matter, such as a conduct concern, use the contact in the [Code of Conduct](CODE_OF_CONDUCT.md).
