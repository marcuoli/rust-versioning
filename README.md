# rust-versioning

Native Rust application identities, read-only build metadata, explicit Git
release tooling and persistent build-attempt counters. Licensed under UPL 1.0.

The Cargo package coordinate is `rust-versioning` 0.1.0. It is separate from full
application identities such as `1.2.3+20261107.42` and immutable application tags
such as `v1.2.3+20261107.42`. Source releases are published in the
[official repository](https://github.com/marcuoli/rust-versioning); crates.io
publication is not configured.

```toml
[dependencies]
rust-versioning = { git = "https://github.com/marcuoli/rust-versioning", tag = "RELEASE_TAG" }
```

Replace RELEASE_TAG with an actual immutable tag listed by the repository.
Consumers keep their own Cargo.lock to record source/dependency resolution.

## Runtime API

Default features expose pure version operations and explicit build metadata.
They do not open repositories, read a counter, allocate numbers or query a clock.

```rust
use rust_versioning::{Core, Info, UNKNOWN_VERSION};

let core: Core = "1.2.3".parse()?;
let unknown = Info::from_values("", "", "", "", "")?;
assert_eq!(unknown.version, UNKNOWN_VERSION);
assert_eq!(core.to_string(), "1.2.3");
# Ok::<(), anyhow::Error>(())
```

`Core` parses canonical unsigned decimal components and provides overflow-checked
`Bump` operations. `Version` parses releases/snapshots, validates calendar dates
and positive PRs, and creates canonical tags. `parse_tag` accepts canonical or
legacy `build/` tags; snapshots cannot be release tags. `next` uses an explicitly
supplied committer timestamp's calendar day in America/Sao_Paulo, including
historical timezone changes. Build metadata does not define SemVer ordering;
use ancestry/merge identity for release order.

`Info` carries version, full commit, actual build timestamp, overall build number
and counter authority ID. `validate` and `resolve` preserve the Go contract:
complete injection wins, partial conflicting commits fail, ordinary embedded Go
module identities are not application versions, and unknown remains explicit.
A known counter needs its 32-digit authority ID and complete identity. The PR
suffix and overall counter are different values. Runtime validation does not
authenticate a receipt against a live store.

```rust
let info = rust_versioning::current_build!()?;
println!("{}", info.version);
# Ok::<(), anyhow::Error>(())
```

The macro captures the *consumer's* compile-time APP_VERSION, APP_COMMIT,
APP_BUILD_TIME, APP_BUILD_NUMBER and APP_BUILD_COUNTER_ID. Empty values resolve
to unknown. It never reads Cargo's package version or runtime environment.
`Info::cargo_env` returns validated `cargo:rustc-env=...` directives for explicit
build-script integration without allocating anything.

## Explicit build tools

Enable `build-tools` to expose `gitversion`, `buildcounter`, cancellation/deadlines
and the CLI:

```text
cargo install --git https://github.com/marcuoli/rust-versioning --tag RELEASE_TAG --features build-tools --bin rust-versioning
rust-versioning inspect --repo /src/application --json
rust-versioning next --repo /src/application --branch main --commit FULL_SHA --pr 42 --initial-core 1.0.0 --json
rust-versioning tag --repo /src/application --branch main --commit FULL_SHA --pr 42 --initial-core 1.0.0 --push --remote origin --json
```

A source install without injected application build metadata reports
`0.0.0+unknown`, not the Cargo coordinate or a fabricated release. Source
inspection deliberately returns snapshot/unknown identities. Tagging requires a
full commit, positive canonical PR and designated branch. It never fetches,
moves or deletes tags. Explicit remote publication checks one matching
fetch/push destination, remote tags and predecessor state. Failed pushes retain
the local tag and report state for exact retries.

`Repository` offers inspection, next/tag planning, primary-main/ignore policy,
complete reachable commit evidence and release verification. Git children have
finite deadlines, caller cancellation and bounded output. No implicit repository,
remote or history repair is performed. A caller-owned `Control` shares one
deadline/cancellation signal across a logical operation.

## Build-attempt authority

```text
rust-versioning counter-init --repo /src/application-main --main-repo /src/application-main --store /srv/build/application/counter --app application --seed-commits --evidence "verified absence of a legacy build-number method" --json
rust-versioning counter-check --repo /src/application-main --main-repo /src/application-main --store /srv/build/application/counter --app application --json
rust-versioning build --repo /src/application --main-repo /src/application-main --store /srv/build/application/counter --app application --request-id UNIQUE_BUILD_ATTEMPT --format cargo
```

These commands mutate only the explicitly selected authority when applicable.
Never run initialization examples against an existing project without
investigating its current build sequence. The numeric VERSION belongs beside
permanent canonical main, with adjacent ownership metadata; the journal,
immutable receipts and lock stay outside source. Do not clone a live authority,
hand-edit state or create independent checkout counters.

New attempts consume new numbers, including failed builds. Exact request retries
return the original metadata; changed inputs with a reused request fail.
Discard source commit time when allocating: a reservation records actual
original build-start time. Build tools must stop on any allocator/output error.

`Store` supports Go-compatible schema1/2/3 history, explicit initialization,
one-time baseline migration, preserved receipt retries and resumable VERSION
relocation. Legacy API initialization without binding is retained for migration
compatibility; new CLI initialization requires explicit permanent main. Relocation
allocates nothing. Status/check are read-only. An error after selecting a known
reservation exposes `ReservationFailure` inside anyhow for recovery diagnostics.

CLI output is pretty JSON by default; `--json` selects compact JSON and JSON
errors. `build --format cargo` emits Rust build-script directives instead of
Go linker flags. Usage failures exit 2; operation failures exit 1; success exits 0.
Human and JSON errors preserve known tag/reservation state even when stdout fails.

Read [the counter contract](docs/counters.md) before allocation. The filesystem
and all builders must provide one coherent live authority. No lock stealing,
silent repair, rollback detection, signed receipts or universal network/disk
durability guarantee is provided.

## Development and qualification

The pinned development compiler is Rust 1.99.1, Windows x86_64 MSVC. Default and
build-tools feature sets are checked. Run `./scripts/validate.ps1` for native
checks and package verification. Add `-ConsumerProof` for two separately compiled
metadata consumers, and `-GoReference <owned-go-versioning-source>
-GoExecutable <installed-go1.27.3>` for actual mixed Go/Rust authority validation.
Outputs, caches and generated fixtures stay outside the checkout.

The Go comparison set contains 253 exported version/metadata cases. Counter
qualification includes actual concurrent Go/Rust writers, legacy migration,
bound ownership and pending relocation resume using standalone synthetic
authorities. No production store is used. Linux, macOS, network filesystems and
power-loss recovery remain unqualified. See [design/verification](docs/native-port.md).

Source-only library use, ordinary tests, validation package creation and automatic
hosting archives do not allocate an unused project counter. No compiled release
binary or manually produced release archive is published by the initial
source-only release workflow.

### Moving a primary checkout

Stop every allocator and keep both main checkouts available at the same
verified full commit. Verify local changes and backups separately. Leave
VERSION and VERSION.authority.json out of the destination copy. Keep the
original journal in place. With build-tools enabled, run the following
using absolute paths and the independently verified counter status.

    rust-versioning counter-rebind --repo OLD --main-repo NEW --store JOURNAL --app APP --expected-id ID --expected-number LAST --expected-head SHA

The journal records the intended transfer before creating destination files.
Only atomic replacement of counter.json transfers authority. Original files
remain as evidence. On interruption preserve all files and retry the exact
request before resuming allocations. A stale lock, incomplete record, changed
number or conflicting file requires investigation. Never clear state to retry.
Verify the new status, number and checkout binding before retiring the old
checkout. The command does not migrate the journal or repair Git worktrees.
