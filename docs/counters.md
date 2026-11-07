# Persistent build-attempt contract

The native public API is in buildcounter, gated behind build-tools.

- Store::initialize(path, application, optional_version_file, optional_seed,
  control) explicitly creates a new authority; open never creates or resets one.
- reserve(control, Request { id, version, commit }) returns immutable
  Reservation { application, request_id, info }.
- status, bound_version_file and check_location are read-only.
- migrate applies one investigated baseline under the authority lock.
- relocate_version binds permanent-main VERSION without allocating/reseeding.
- ReservationFailure carries a known candidate on the same post-selection
  failure boundaries as the Go implementation. Earlier validation errors do not
  claim a reservation. Never continue a compiler after any allocator error.

## One authority

A schema3 authority binds its original host-native journal path, canonical main
VERSION and adjacent VERSION.authority.json. Journal metadata, issued.log,
baseline evidence, immutable numbered receipts and the exclusive directory lock
are external. All cooperating processes/checkouts reach the same live files.
Source-local journals and journals containing source are rejected by the CLI.

The CLI verifies the primary checkout is on the designated main branch and
VERSION/ownership are untracked and ignored. Initialization/relocation require
--main-repo before any mutation. A separate clone can allocate only if it reaches
the designated real main authority, not a copied clone VERSION.

No ownership, host-path or filesystem migration is inferred. Git branch checks
do not prove a mount is permanent or belongs to the intended deployment. The
operator verifies those facts. Paths are authority-host-native; there is no
Windows/WSL alias rewriting or automatic cloud-sync authority.

## Reservation and failure ordering

Under exclusive directory locking, the entire history and issuance ledger are
validated. Issuance is written/synced before the immutable JSON reservation,
which is synced before the bound number is atomically replaced and success is
acknowledged. Bounded records reject duplicate/unknown fields and ambiguous
noncanonical edits. Go-compatible JSON escaping is retained.

A failed build consumes the reservation. A new compile invocation gets a fresh
request ID, even for unchanged source. Exact retries reuse the old request only
to recover its original number/timestamp. Conflicting version/commit input fails.

Deadline/cancellation while waiting returns without stealing a lock. An
interrupted writer can leave locks, partial issuance/receipt or a stale VERSION;
subsequent access fails closed. No timeout/PID cleanup, tail truncation, automatic
repair or resetting is performed. Preserve all journal/recovery material and
prove writers stopped before deliberate operator recovery.

A known reservation can be returned inside an error even when issuance or
publication did not finish. That is recovery information, not permission to
compile. CLI errors/output failures preserve known state for investigation.

## Baseline and location operations

Investigate prior VERSION/build files, scripts/hooks and history first. Preserve
a verified legacy sequence. Only when none exists may the documented one-time
complete canonical HEAD commit count be used, with exact commit, command,
investigation evidence and check time. Never recompute this fallback per build.

Seed files describe a legacy method; Git fallback uses --seed-commits and
--evidence. Explicit API unseeded initialization remains compatible for an
intentionally new sequence. It is not permission to reset existing history.

Baseline migration preserves old reservation bytes/numbers/IDs/timestamps and
raises the high-water by the verified baseline plus all observed attempts.
Old exact retries still return their original historical receipt. Repeating the
same seed is idempotent; different evidence is rejected.

Relocation preserves IDs, baseline, receipt bytes and high-water. Pending intent,
ownership, new VERSION and retired old VERSION evidence are checked when an
exact relocation resumes. Other locations, copied journals or corrupt/missing
evidence fail closed. Preserve retired evidence after completion.

## Supported evidence level

Local Windows tests exercise independent processes, threads, actual Go1.27.3
writers and both migration directions. A readonly VERSION publication failure
proves a known receipt is preserved and later calls fail closed. Standalone
fixtures isolate all mutation from real project counters.

This is a trusted-filesystem allocator, not an authenticated network service or
tamper-proof audit log. Consistent whole-authority rollback cannot be detected
without independent high-water evidence. File sync requests durability; physical
power-loss behavior and network filesystem atomicity require deployment-specific
qualification. No Linux/macOS/network-filesystem guarantee is claimed.
