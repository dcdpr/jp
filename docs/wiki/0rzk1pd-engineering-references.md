# Engineering References

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-17
- **Parent**: W-0e0va0y
- **Label**: domain=tooling
- **Summary**: Projects and writers whose published engineering practice JP
  draws on, and what each is a good source for.

Sources to consult when deciding how JP's code should handle a recurring
problem: error handling, assertions, failure containment, and design records.
Each entry names what the source is good for and the documents JP has cited.
Add a source when a design or review cites it and the reasoning holds up.

## rust-analyzer

A long-running Rust process that must handle any input without crashing.
Good for: failure containment in a long-lived process, recoverable assertions,
keeping a large Rust codebase navigable.

- [Architecture]: the *Error Handling* section (`catch_unwind` per request,
  `never!` and `always!`) and the *Cross-Cutting Concerns* section.
- [Style]: code style with a rationale for each rule.

Cited by [RFD 153].

## Oxide Computer

Systems software in Rust, with design decisions recorded as public RFDs.
Good for: how an RFD process works at scale, async Rust in production, error
types and logging.

- [RFD index].
- [omicron#10118]: when not to panic on a programmer error whose effect is
  bounded.
- [Error types and logging].

Cited by [RFD 153].

## Andrew Gallant (burntsushi)

Author of ripgrep and the `regex` crate.
Good for: Rust API design and the cost of each error-handling choice.

- [Using unwrap() in Rust is Okay]: runtime invariants, and why a blanket
  `unwrap` lint can backfire.

Cited by [RFD 153].

## TigerBeetle

A financial database that treats correctness as the first requirement.
Good for: assertions as a design tool, bounding everything, deciding when a
crash is better than continuing.

- [TIGER_STYLE].
- [Blog], for example *It Takes Two to Contract* and *Asserting Implications*.

Cited by [RFD 153].

## Cloudflare

Public, detailed post-mortems of large outages.
Good for: how a small local failure spreads through a system, and what the
remediation looked like.

- [Outage of 2025-11-18]: an `unwrap()` on a limit that a generated config file
  exceeded.

Cited by [RFD 153].

[Architecture]: https://rust-analyzer.github.io/book/contributing/architecture.html
[Blog]: https://tigerbeetle.com/blog/
[Error types and logging]: https://github.com/oxidecomputer/omicron/blob/main/docs/error-types-and-logging.adoc
[Outage of 2025-11-18]: https://blog.cloudflare.com/18-november-2025-outage/
[RFD 153]: ../rfd/153-production-code-does-not-panic.md
[RFD index]: https://rfd.shared.oxide.computer/
[Style]: https://rust-analyzer.github.io/book/contributing/style.html
[TIGER_STYLE]: https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/TIGER_STYLE.md
[Using unwrap() in Rust is Okay]: https://burntsushi.net/unwrap/
[omicron#10118]: https://github.com/oxidecomputer/omicron/issues/10118
