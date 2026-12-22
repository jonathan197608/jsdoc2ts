# jsdoc2ts

Turn a corpus of **JSDoc-annotated plain JavaScript** into TypeScript with real types, then compile it into a
single-file executable — replacing an embedded `rquickjs` runtime with a native binary built by
`cargo jsdoc2ts build`.

The goal is not syntax conversion for its own sake: typed output is used as a *discipline mechanism* to normalise
JS coding style and eliminate latent bugs. Every place where a type cannot be proven is recorded in a debt ledger
rather than silently annotated with `any`.

- Design plan: [docs/IMPL_PLAN.md](https://github.com/jonathan197608/jsdoc2ts/blob/main/docs/IMPL_PLAN.md) (Chinese, v10.1)
- Typing rules: [docs/TYPING_DISCIPLINE.md](https://github.com/jonathan197608/jsdoc2ts/blob/main/docs/TYPING_DISCIPLINE.md) (Chinese, v2.5)
- Repository: <https://github.com/jonathan197608/jsdoc2ts>

## Layout

```
crates/jsdoc2ts            library: parse / evidence / 3 frozen checks / projection / report
crates/cargo-jsdoc2ts      cargo subcommand: analyze / apply / check / build / report
examples/jsdoc2ts.toml     config template (no real paths; copy and fill in)
```

This is a tool-only repository: **no corpus, no real schema, no internal paths**.

`oxc` types never leave the library crate.

## What runs today

```bash
cargo build

# copy the template and point it at your own corpus (the template has no real paths)
cp examples/jsdoc2ts.toml my.jsdoc2ts.toml

# full corpus: collect + parse + 3 frozen checks + slot analysis (read-only)
cargo jsdoc2ts analyze --config my.jsdoc2ts.toml \
  --json out/report.json --md out/MISSING_ANNOTATION.md

# debt ledger only
cargo jsdoc2ts report --config my.jsdoc2ts.toml --md out/MISSING_ANNOTATION.md

# emit TypeScript (inline annotations + import normalization + strip inlined JSDoc
# + generate _host.ts / _types.d.ts / tsconfig.json) and apply semantics-preserving
# mechanical fixes on the projection side (null guards / Date arithmetic); the JS
# corpus itself is never modified
cargo jsdoc2ts fix --config my.jsdoc2ts.toml

# debt baseline: write one (it belongs to the corpus repo), then point [gate] baseline at it;
# every key may only go down (format: docs/BASELINE.md)
cargo jsdoc2ts baseline --config my.jsdoc2ts.toml --out baseline.json

# full pipeline: analyze gate -> fix -> bun fmt -> bun x tsc (type acceptance)
cargo jsdoc2ts transpile --config my.jsdoc2ts.toml

# per-file acceptance: judge only by this file's tsc result
cargo jsdoc2ts transpile --config my.jsdoc2ts.toml --file js/sync

# --write-back: also write those mechanical fixes back into the JS corpus
cargo jsdoc2ts fix --config my.jsdoc2ts.toml --write-back
```

Measured on the re-synced 431-file corpus (historical snapshot: the `build`
subcommand still existed then and has since been removed):

```
files=431 parsed_ok=431 parse_fail=0 | specifiers=1137 bare=1137 relative=0 builtin=0 alias_resolved=1137
slots: fns=2640 (exported=558 async=962) | slots=5583 jsdoc=1651 (29.6%) inferred=1174 any=2758 (49.4%)
  decl : fns=1234 slots=3148 jsdoc=1606 (51.0%) inferred=214 any=1328 (42.2%)
  arrow: fns=1406 slots=2435 jsdoc=45 (1.8%) inferred=960 any=1430 (58.7%)
projection: calls=274 parsed=274 shapes=274 fields=1130 dynamic=5 unresolved=12 (missing_field=12)
apply: files=431 annotations=4420 projected=261 imports=1137 jsdoc_removed=679 typedef_docs_kept=61 entry=415 missing_types=4 errors=0
  bun fmt --no-script --ignore-path <.fmtignore> dev/out/ts → passes=2, "All 437 files are formatted."
  bun build dev/out/ts/_entry.ts --target=bun      → exit 0, 421 modules / 2.46 MB
  bun build … --compile --outfile dev/out/app      → exit 0, app.exe 159.6 MB, 208 ms cold start
  bun build … --compile --aot                      → exit 1 (`--aot` implies `--check`: 1,729 diagnostics)
  bun x tsc -p dev/out/ts/tsconfig.json            → 1,737 diagnostics (TS2339 828 / TS7053 303 / TS2551 91 …), all corpus-semantic
  cargo jsdoc2ts transpile                         → exit 0 (fix / fmt / tsc all ok)
  cargo jsdoc2ts build                             → exit 0, binary produced
```

Under `strict`, any **frozen check** hit exits with code 1; `--mode loose` downgrades to warnings only.
`missing_annotation` and the projection ledger are deliberately *not* fatal: they are a work list, and the
budget may only go down over time.

## Implemented / not yet implemented

- Implemented: config + corpus + 3 frozen checks + report; JSDoc scan → slot enumeration → local inference →
  R19′/R27′/R30′ rules → debt ledger; GraphQL SDL parsing and L4 projection (call site → selection set →
  shape table for the root variable, aliases preserved); R42′ error governance (boundary normalization,
  per-function `ErrorSummary`, protocol consumption sites, severity-graded `non_error_throw`); and the
  `apply` codemod (inline slot annotations, explicit `any` on arrow params, alias imports → relative
  specifiers, strip inlined JSDoc, emit `_host.ts` / `_entry.ts` / `_types.d.ts` / `tsconfig.json`).
- Implemented (cont.): `check` / `build` orchestration (analyze gate -> apply -> `bun fmt` ->
  `bun build [--compile]`, including Windows `bun.cmd` resolution and absolute-path handling). Commands are
  calibrated against the bun 1.5.0 docs: `bun fmt` needs `--ignore-path` (it skips `.gitignore`d files) and
  `--no-script`; only `bun fmt --check` has a usable exit-code contract (0 clean / 1 dirty / 2 error) and
  directory mode needs two passes; `--aot` (not `--compile`) is what implies a type check.
- Implemented (cont.): L4 projection at call sites (261 of 274 variables get the SDL-derived shape;
  dynamic selections, drifted fields and shapes over 600 chars are skipped) and dotted `@typedef`
  keys nested into objects (the main source of `TS2339`).
- Implemented (cont.): `baseline.json` assertions (`baseline` subcommand to write it, `[gate] baseline` to
  compare; every key may only go down, only debt is baselined, a differing `corpus_rev` marks the file stale
  instead of failing), `@throws` vs `ErrorSummary` disjointness (`throws_mismatch`: declared with a message but
  observed without one -> block; declared non-`Error` but observed `Error`-shaped -> warn), and the schema
  edge cases (fragments / `... on` / one-line SDL / `input` / `union`).
- Implemented (cont.): multi-operation documents (anonymous selection sets and named operations are both
  recognized; with more than one, the operation is chosen by the literal `operationName` passed as the second
  argument at the call site, and an unnamed choice is reported as unresolved instead of guessing).
- Not yet: the dual-arch image; `--aot` does not pass (`bun build --compile --aot` runs a type check and the
  remaining 1,737 corpus-semantic diagnostics stop it, so `[build] aot` defaults to false and uses `--compile`).

## Requirements

Rust **1.97.1**, pinned by `rust-toolchain.toml` (same toolchain locally and in CI; 1.98+ is intentionally unused),
`oxc = 0.158.0` (the newest release that builds on 1.97), and `bun 1.5.0` (only needed by `build`).

## Development

```bash
cargo test            # schema parsing + L4 projection
cargo build --bins
```

This repository contains **no corpus and no real schema**. Test SDL comes from exactly two places:
the `JSDOC2TS_SCHEMA` env var (point it at your own SDL), or the synthetic fixture at
`crates/jsdoc2ts/tests/fixtures/schema.graphql` (the default, and what CI uses; unrelated to any real schema).

## Release

```bash
git tag v0.1.2 && git push origin v0.1.2
```

`.github/workflows/release.yml` then verifies that the tag matches the workspace version, runs the test suite,
packs the library, publishes `jsdoc2ts`, waits for the registry index to catch up (retry loop), and publishes
`cargo-jsdoc2ts`. It requires the repository secret `CARGO_REGISTRY_TOKEN`.

## License

MIT
