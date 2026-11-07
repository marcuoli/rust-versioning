# Go core compatibility fixture

`export.go` imports the public first-party module
`github.com/marcuoli/go-versioning` without copying or modifying its implementation.
The checked-in JSON contains actual outputs from the recorded clean source commit
and Go toolchain. Successful results are compared semantically; rejected inputs
compare acceptance, because public error wording is language-specific.

To regenerate, verify the owning Go reference checkout is clean and record its
full commit. Select the recorded Go toolchain with `GOTOOLCHAIN=local`, scope all
temporary/compiler/module caches to the project's external development namespace,
and run this source from that checkout's module context:

```text
go -C <verified-go-versioning-checkout> run <rust-versioning-checkout>/tests/core_support/export.go -source-commit <verified-full-commit>
```

Capture stdout in external evidence first, then deliberately promote the verified
JSON to `tests/fixtures/core-go.json`. Retain stderr and the checkout/toolchain
verification in external project evidence. Update the exact provenance assertion
when deliberately adopting a different verified reference. Never replace a
failing vector with Rust-produced expectations.

The exporter covers core parsing/overflow, bump policy, version/tag parsing,
Sao Paulo calendar and historical DST boundaries, complete/partial metadata
injection, embedded module coordinates, source-only unknown fields, counter
provenance and canonical build-number bounds. Tests run without Go and without
the optional `build-tools` feature:

```text
cargo test --test core_goldens --locked
```
