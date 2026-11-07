# Native port plan and qualification

Issue #1 implements the complete native Rust counterpart of the owned
go-versioning contracts. Public content contains reusable library/tool source,
not private consumer applications or inputs. UPL 1.0 is retained.

## Implementation units

1. Pure Core/Bump/Version parsing, date/PR identity and tags; validated Info,
   injected/embedded resolution, compile-time consumer macro and Cargo directives.
2. Explicit Git repository/history inspection, immutable tag planning/publication,
   primary-main policy, commit-count evidence and release verification.
3. Durable Go-compatible buildcounter schemas1/2/3, locks/ledger/receipts,
   idempotent reservations, baseline/location operations and recovery state.
4. Typed CLI, interrupt/deadline propagation, privacy-safe usage/seed errors and
   preservation of known mutation state on operation/output failure.
5. Public API/docs, repeatable validation, package verification, reviewed PR,
   additive mirror synchronization and immutable source-only releases.

The CLI's Cargo directives replace Go linker flags. Its default human output is
pretty JSON; compact JSON and structured failure state are explicit --json
interfaces. These are native language adaptations, not claims of a Go executable
being embedded. Default library features do not expose filesystem/Git tools.

## Behavior evidence

Version/metadata vectors come from clean owned Go source commit
4c3c478eb8271ef67c594655c3207334c85efde9 with Go1.27.3 windows/amd64.
The public fixture/exporter cover 253 cases across eight operations. Rust tests
consume those Go-produced expectations, including zero-date, module-recognizer,
overflow, Sao Paulo DST and metadata-provenance boundaries.

The native Git suite covers canonical/legacy precedence, annotated tags,
first-parent policy, ambiguous tags, SHA256 repositories, shallow/grafted/replace
history, foreign Git environment, remote conflicts, failed-push retry, explicit
main, ignore/tracking policy and verified releases. Subprocess tests exercise
deadlines/cancellation even with descendant-retained output handles.

Counter tests use standalone synthetic authorities only. Actual Go/Rust
interoperability covers schemas1/2/3, migration/relocation in both directions,
concurrent Go processes/Rust threads, receipt byte identity, pending resume and
host ownership. A selected reservation is retained on a real post-issuance
publication failure, while uncertain state blocks further access.

CLI regressions cover source-local/missing-main guards before mutation,
canonical PR usage, malformed private seed redaction, separate-clone authority
reachability, exact reservation retries, Cargo directives and failed push/stdout
recovery details. Consumer qualification compiles two independent apps and proves
compile-time metadata is not read from their runtime environment or package
version.

## Boundaries

Only existing Rust1.99.1 Windows x86_64 MSVC and Go1.27.3 have been exercised.
Default/build-tools are the supported tested feature combinations. Other OSes,
network filesystems, hardware power-loss behavior and production authorities
remain unqualified. Runtime Info validation checks consistency, not authenticity
of a live receipt.

Official released dependencies are used without source replacements or patches.
The Go oracle's local replace is solely first-party multi-module development,
never a third-party dependency workaround. Downstream crates keep their own
resolution lockfiles and recheck applicable advisories.

The initial delivery is public source/tag/release metadata on the configured Git
hosts. Cargo package is verified locally; crates.io publication is not configured.
Automatic host source archives are not an owned artifact-production boundary, so
no unused authority/VERSION or fabricated build number is introduced.
