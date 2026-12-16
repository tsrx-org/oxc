# Dependency and toolchain upgrade policy

Installed artifacts are insulated from upstream churn: the official OXC
workspace engine closure is pinned to one commit and compiled into the native
binaries; remaining registry dependencies are locked separately.
Official npm tools and Vite+ are exercised at explicit supported versions. An
upstream release never changes an already-installed OXC for TSRX binary.
This is artifact immutability, not automatic compatibility with arbitrary
future OXC revisions. Adopting a new revision is a deliberate OXC for TSRX
release that may require adapter changes and always requires full qualification.

## Current frozen set

As of 2026-09-18, the release candidate is qualified against:

- official OXC commit
  `5a6e37e5cf895143a5b34050c50109c46e2ae96a` (crates v0.150.0) across twelve direct adapter Git
  dependencies, with their canonical workspace closure resolved from the same
  source and commit;
- official Oxlint 1.83.0;
- official Oxfmt 0.68.0;
- `oxlint-tsgolint` 7.0.2009 (raised from 7.0.2002 on 2026-12-15);
- Vite+ 1.5.1 as the tested minimum supported release; and
- Vite+ 1.10.0 as the pinned current release (raised on 2026-12-15).

The lanes moved from Vite+ 0.3.2 and 0.3.3 on 2026-12-15 because of two high
advisories published 2026-12-01 against `vite-plus` and fixed in 1.5.1:

- [GHSA-p79r-mf8q-r78h](https://github.com/advisories/GHSA-p79r-mf8q-r78h)
  (0.3.3 to 1.5.0): `vp env use --no-install` passes a version string from the
  registry to a shell.
- [GHSA-5qr3-w62x-jmwx](https://github.com/advisories/GHSA-5qr3-w62x-jmwx)
  (up to 1.5.0): Vite+ downloads and runs its pinned pnpm from the registry the
  project's `.npmrc` names, without checking a digest, on any `vp` command
  after a fresh install, including `vp lint`.

Neither is accepted. 1.5.1, the first release without them, is the floor.
Earlier floors were set the same way: every Vite+ release up to and including
0.3.1 carries the critical advisory
[GHSA-g8mr-85jm-7xhm](https://github.com/advisories/GHSA-g8mr-85jm-7xhm). The
supported lanes and the clean-install consumer fail on any high or critical
`npm audit` finding, which keeps an advisory like these from passing quietly.

[`tests/packaging/audit-policy.mjs`](../../tests/packaging/audit-policy.mjs)
holds the reviewed exceptions, by URL, and is empty. The one it held,
[GHSA-587h-7wmj-h5pm](https://github.com/advisories/GHSA-587h-7wmj-h5pm)
against `launch-editor` in every Vite+ up to 1.0.0, retired when the lanes
moved past 1.1.0.

The `oxlint-tsgolint` pin moved with the lanes. Official Oxlint 1.97.0, which
Vite+ 1.10.0 depends on, requires `oxlint-tsgolint` 7.0.2008 or later as a
peer. With the older pin at the top of `node_modules`, npm installs a second
Oxlint inside `node_modules/vite-plus/node_modules`, which Vite+ 1.10 resolves
before the project's own copy and which `oxc-tsrx setup` does not replace, so
`vp lint` silently skipped `.tsrx` files. The native adapter still accepts any
7.0 release from 7.0.2002 on.

Vite+ 1.x requires Node 22.18 or later (`^22.18.0 || ^24.11.0 || >=26.0.0`).
This package still supports `^20.19.0 || >=22.12.0`, so the Vite+ lanes run on
Node 24, and the product-floor jobs on Node 20.19.0 and 22.12.0 run
`pnpm run test:floor`, which is `pnpm test` without the two files that drive
the installed Vite+ (`tests/vite/vite-plus-commands.test.mjs` and
`tests/vite/vite-plus-type-aware.test.mjs`). Vite+ 1.x also stopped passing the
project's `vite.config` to Oxlint with `-c`, and the canonical Oxlint this
package delegates ordinary files to only discovers `vite.config.ts` on its own.
The lint command finds the Vite config itself when no `-c` arrives and hands it
to canonical Oxlint, so a `vite.config.mjs` with `overrides`, `extends`, or
`ignorePatterns` still applies to ordinary files.

Vite+ 0.1.20 is retained only as an isolated non-blocking Markless compatibility
control. It has published dependency advisories addressed in later Vite+
releases and is not supported for new installs. An unpublished commit or
announced version is not a support lane. Add a next lane only after an official
npm package exists and a clean consumer qualifies it.

## OXC adapter upgrade procedure

`.github/workflows/advisory.yml` resolves official OXC `main`, replaces the
release pin in a disposable copy, conservatively updates the Git lock source,
and runs compile/behavior checks. The job is deliberately non-blocking. It is an
early warning, not permission to merge or release that revision.

For a deliberate upgrade:

1. Record the candidate's full canonical Git SHA, app/crate versions, Rust
   version, release notes, and motivation. Never use a branch, tag, fork, local
   checkout, or abbreviated SHA in a release manifest.
2. Change all twelve `rev` fields together in
   `crates/oxc_adapter/Cargo.toml`. Change the public revision constant and the
   runtime/native/VSIX distribution metadata in the same patch.
3. Update only the official OXC lock source with Cargo's precise Git revision
   support. Inspect `Cargo.lock`; unrelated registry movement is not part of an
   OXC upgrade.
4. Run `tests/packaging/boundary.test.mjs`. It must prove one repository, one
   full revision, one lock source, no OXC dependency outside `oxc_adapter`, and
   no patch, source replacement, vendor tree, copied crate, or local checkout.
5. Adapt public API changes inside `crates/oxc_adapter`. Do not spread OXC APIs
   into syntax, lint, format, CLI, runtime, or editor crates to make a compile
   error disappear.
6. Refresh the exact upstream OXC `LICENSE`, `THIRD-PARTY-LICENSE`, and
   provenance record. Update the expected hashes in the license inventory
   generator and regenerate the locked shipping dependency report.
7. Run Rust formatting, clippy, all workspace tests, all npm and package tests,
   clean-install proof, Vite/Vite+ minimum/current, installed VSIX proof, the
   read-only Markless corpus, and the complete same-machine performance matrix.
8. Compare ordinary JS/TS/JSX/TSX throughput, TSRX parse/lower, lint, format,
   CLI startup, RSS, and incremental editor measurements to the frozen budgets.
   An API-compatible compile with a performance regression is not qualified.
9. Build a new eight-target candidate. Never reuse artifacts produced by the
   scheduled advisory copy.

### Re-baselined ratios

Two budgets are ratios against the stock tool rather than absolute floors, so an
upstream release that makes Oxlint or Oxfmt faster or leaner can turn them red
without any change on this side. On 2026-09-18 (crates v0.150.0, Oxlint 1.83.0,
Oxfmt 0.68.0) the owner re-baselined both with the candidate's absolute numbers
flat or better: the native-lint P02 equivalent-TSX floor moved from 0.50 to 0.45
(candidate 213-215 MiB/s against 214-227 before; stock plain-TSX parse 442-449
MiB/s against 418-436), and the native-format P07 RSS ceiling moved from 1.15 to
1.30 (candidate 194 MiB against 208 before; stock Oxfmt 157 MiB against 182).
The frozen-hash snapshot in `tests/acceptance/performance-contract.test.mjs` and
the weaken-guard in `crates/oxc_tsrx_format_benchmark/src/budgets.rs` carry the
same values. A ratio may only move this way when the candidate's own absolute
measurement did not regress, and the reason must be recorded here.

One deliberate exception, on 2026-09-19: the formatter's settling pass
(tsrx-org/oxc#93). A file the first pass changed is parsed once more to count
the object literals `objectWrap: "preserve"` will read as pre-expanded, and only
when that count grew, the one condition under which the next pass can lay the
file out differently, is it formatted again. The format benchmark corpora are
unformatted, so every sample pays that check parse: the P04 direct-route ratio
against the single-pass canonical control moved from 1.05/1.08 to 1.25/1.35
(observed 1.15 median, 1.26 p95) and the generalized-control floors from 15/12
MiB/s to 12/10 MiB/s (observed 16.1/15.0). The Vite boundary lane's mixed format
p95 ratio ceiling moved from 2 to 2.1 for the same reason (observed 1.955
before). Already-formatted input, which is what `--check` on a clean tree and
the editor see, still costs one pass and no check.

If the candidate needs `[patch]`, `replace-with`, a fork, copied upstream
source, an unpublished local crate, or a second OXC revision, reject it and keep
the current pin. Waiting is safer than turning routine upstream releases into a
downstream patch queue.

## Official Oxlint, Oxfmt, and Vite+ upgrades

The public toolchain's internal lint and format adapters own `.tsrx` and
delegate ordinary source to exact official tool packages. For each proposed
official-tool change:

1. add the version as a candidate alias without removing the current lane;
2. install it from the public registry in an empty consumer with lifecycle
   scripts disabled;
3. audit that consumer and record resolved versions;
4. exercise mixed TSRX/TSX lint, format-check, write/fix/check convergence,
   config materialization, type-aware opt-in, and failure on a missing/mismatched
   native package;
5. prove ordinary source still goes to the official engine and `.tsrx` still
   goes to the native project engine exactly once;
6. run the ecosystem performance boundary; and
7. promote the candidate to current only after the existing minimum and current
   lanes remain green.

Minimum support is removed only in a documented breaking release or when a
security issue makes it unsafe. A legacy advisory lane never appears in install
instructions and never makes a required release check optional.

## Embedded CSS remains byte-preserved

Embedded `<style>` payloads are not formatted. The surrounding TSRX/JSX is
formatted, while CSS bytes are copied exactly. This is an intentional safe
boundary, not an overlooked formatter option.

At the pinned OXC revision and the current release checked for this tranche,
using the canonical CSS parser/formatter still requires a downstream allocator
dependency patch. That violates the no-patch, one-canonical-revision release
contract. Therefore OXC for TSRX keeps CSS raw and claims neither CSS formatting
nor CSS validation.

Requalify CSS only when all of the following are true:

- the public official OXC dependency graph resolves at one exact revision with
  no Cargo patch, source replacement, fork, vendor copy, or local checkout;
- CSS parse/format uses a clear single allocator/ownership boundary;
- one adversarial batch test covers malformed CSS, closing-tag-like bytes,
  comments, strings, escapes, interpolation-adjacent text, and large payloads;
- failure is all-or-nothing and cannot partially rewrite a `.tsrx` file;
- output reparses, preserves TSRX semantics, and converges after one pass;
- the full Markless corpus proves every affected payload and external
  fingerprint; and
- parse/format/RSS/copy and editor latency remain inside the frozen budgets.

If any condition is absent, retain raw bytes and keep the limitation explicit.
CSS requalification must not delay unrelated safe OXC upgrades, and an OXC
upgrade must not silently turn CSS formatting on.
