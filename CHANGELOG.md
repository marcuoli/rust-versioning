# Changelog

## 0.2.0

- Add explicit schema 3 checkout rebinding without allocating a build (#3).
- Require serde_json 1.0.157 for upstream deserialization fixes.

## 0.1.0

- Native full application identities, metadata validation/resolution and consumer
  compile-time capture with Cargo build-script directives.
- Optional explicit Git release and Go-compatible buildcounter tooling.
- Cancellable bounded Git operations, immutable tags, complete ledger validation,
  idempotent retry, baseline/location preservation and recovery diagnostics.
- Public API documentation, Go-generated behavior vectors, mixed-language
  concurrency tests, consumer qualification and repeatable package checks.
