# rustqual Rules

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-17
- **Parent**: W-0e0va0y
- **Label**: domain=tooling
- **Summary**: Every rule rustqual reports, what it flags, and how JP's
  configuration treats it.

[rustqual] checks the structure of Rust code: function complexity, duplication,
cohesion, coupling, and test quality.
JP pins it in the `justfile` (`rustqual_version`) and runs it in two passes:
`.config/rustqual/config.toml` over the whole workspace, and
`.config/rustqual/dry.toml` for the DRY rules over production code only.
`just qual` prints every finding.
On CI, `just qual-ci` runs the `qual` crate, which compares the findings with
the base revision and fails on new ones.

Each rule is in one of these states:

- **Gated**: any new finding not present in the base revision fails CI.
- **Exempt**: listed under `exempt` in `.config/rustqual/qual.toml`; reported by
  `just qual`, ignored by CI.
- **Disabled**: turned off in `config.toml` or `dry.toml`, so rustqual does not
  report it.
- **Not run**: requires input that JP does not pass, or configuration that JP
  does not define.

A deliberate exception carries a marker above the function: `//
qual:allow(<dimension>, <check>) reason: "…"`.
`rustqual --explain <RULE>` prints a rule's full description, including its
suppression marker.
Where JP has written its own advice for fixing a rule, the *Guidance* column
links to it.
The catalog below follows rustqual's [rule reference][catalog]; the states and
their reasons are recorded as comments in `.config/rustqual/`.

## IOSP

| Rule             | Flags                                          | In JP  |
| ---------------- | ---------------------------------------------- | ------ |
| `iosp/violation` | A function that both orchestrates and computes | Exempt |

## Complexity

| Rule     | Flags                                                                                | In JP | Guidance      |
| -------- | ------------------------------------------------------------------------------------ | ----- | ------------- |
| `CX-001` | Cognitive complexity over 15                                                         | Gated | [CX-001] |
| `CX-002` | Cyclomatic complexity over 10                                                        | Gated | [CX-002] |
| `CX-003` | A magic number outside a `const` or `static`                                         | Gated | [CX-003] |
| `CX-004` | A production function over 60 lines                                                  | Gated | [CX-004] |
| `CX-005` | Nesting deeper than 4                                                                | Gated | [CX-005] |
| `CX-006` | An `unsafe` block                                                                    | Gated | —             |
| `A20`    | `.unwrap()`, `.expect()`, `panic!`, `unreachable!`, `todo!` in a production function | Gated | [A20] |

`A20` treats `.expect()` like `.unwrap()` (`allow_expect = false`), so each one
needs a marker with a reason.
Its guidance lists the fixes in [RFD 153]'s order, and allows the marker only
where RFD 153 allows a panic.

## DRY

| Rule      | Flags                                      | In JP    | Guidance      |
| --------- | ------------------------------------------ | -------- | ------------- |
| `DRY-001` | Duplicate functions (95% token similarity) | Gated    | [DRY-001] |
| `DRY-002` | An uncalled function                       | Gated    | [DRY-002] |
| `DRY-003` | A repeated fragment of six lines or more   | Gated    | [DRY-003] |
| `DRY-004` | A wildcard import                          | Disabled | —             |
| `DRY-005` | A match pattern repeated across functions  | Disabled | [DRY-005] |
| `DRY-006` | An unreferenced type or constant           | Gated    | [DRY-006] |

`DRY-004` is covered by `clippy::wildcard_imports`.
`DRY-005` groups unrelated enums together until the vendored rustqual groups by
matched type (T-1dhk659).

## Boilerplate

| Rule     | Flags                                  | In JP  |
| -------- | -------------------------------------- | ------ |
| `BP-001` | A `From` impl that could be derived    | Exempt |
| `BP-002` | A trivial `Display` impl               | Exempt |
| `BP-003` | A trivial getter or setter             | Exempt |
| `BP-004` | A hand-written builder                 | Exempt |
| `BP-005` | A `Default` impl that could be derived | Exempt |
| `BP-006` | A repetitive match mapping             | Exempt |
| `BP-007` | Error enum boilerplate                 | Exempt |
| `BP-008` | A clone-heavy conversion               | Exempt |
| `BP-009` | Repeated struct-update construction    | Exempt |
| `BP-010` | A repeated format string               | Exempt |

`BP-005` is covered by `clippy::derivable_impls`.
The remaining `BP-*` rules flag deliberate patterns and test code until the
vendored rustqual can distinguish them (T-1dhk659).

## SRP

| Rule      | Flags                                                    | In JP  | Guidance      |
| --------- | -------------------------------------------------------- | ------ | ------------- |
| `SRP-001` | A struct with low cohesion, many fields, or wide fan-out | Gated  | [SRP-001] |
| `SRP-002` | A file over 800 production lines                         | Gated  | [SRP-002] |
| `SRP-003` | A function with more than five parameters                | Exempt | —             |

`SRP-001` runs with `lcom4_threshold = 3`.
`SRP-002`'s independent-cluster check is off until findings name the functions
in each cluster.
`SRP-003` is covered by `clippy::too_many_arguments`.

## Coupling

| Rule     | Flags                                     | In JP |
| -------- | ----------------------------------------- | ----- |
| `CP-001` | A circular module dependency              | Gated |
| `CP-002` | A Stable Dependencies Principle violation | Gated |
| `CP-003` | Module instability over the threshold     | Gated |

## Structural checks

| Rule  | Flags                                             | In JP    | Guidance      |
| ----- | ------------------------------------------------- | -------- | ------------- |
| `BTC` | An `impl Trait` block whose methods are all stubs | Gated    | —             |
| `SLM` | A method that takes `self` and never uses it      | Disabled | —             |
| `NMS` | A `&mut self` method that never mutates           | Disabled | —             |
| `OI`  | An `impl` block in a different file from its type | Gated    | —             |
| `SIT` | A private trait with exactly one implementation   | Gated    | —             |
| `DEH` | A downcast through `Any`                          | Gated    | [DEH] |
| `IET` | Inconsistent error types within a module          | Exempt   | —             |

`SLM` and `NMS` are covered by `clippy::unused_self` and
`clippy::needless_pass_by_ref_mut`.
`IET` flags serde `serialize`/`deserialize` pairs whose error types are fixed by
the serde traits (T-1dhk659).

## Test quality

| Rule     | Flags                                      | In JP   | Guidance      |
| -------- | ------------------------------------------ | ------- | ------------- |
| `TQ-001` | A test with no assertion                   | Gated   | [TQ-001] |
| `TQ-002` | A test that calls no production function   | Gated   | [TQ-002] |
| `TQ-003` | A production function with no test callers | Gated   | [TQ-003] |
| `TQ-004` | A production function with no coverage     | Not run | —             |
| `TQ-005` | Uncovered branches in a covered function   | Not run | —             |

`TQ-004` and `TQ-005` need an LCOV file through `--coverage`, which JP does not
pass; T-1ha99kp moves the untested-function check onto coverage data.

## Architecture

The `architecture/*` rules (layers, forbidden edges, symbol patterns, trait
contracts, call parity) check rules declared under `[architecture]`.
JP declares none, so they are **not run**.

## Suppressions

These two rules check suppression markers rather than source code.

| Rule         | Flags                                             |
| ------------ | ------------------------------------------------- |
| `SUP-001`    | Markers on more than 5% of functions              |
| `ORPHAN-001` | A `qual:allow` marker with no finding to suppress |

`qual:allow(unsafe)` markers do not count toward the 5%.

[A20]: ../../.config/rustqual/guidance/A20.md
[CX-001]: ../../.config/rustqual/guidance/CX-001.md
[CX-002]: ../../.config/rustqual/guidance/CX-002.md
[CX-003]: ../../.config/rustqual/guidance/CX-003.md
[CX-004]: ../../.config/rustqual/guidance/CX-004.md
[CX-005]: ../../.config/rustqual/guidance/CX-005.md
[DEH]: ../../.config/rustqual/guidance/DEH.md
[DRY-001]: ../../.config/rustqual/guidance/DRY-001.md
[DRY-002]: ../../.config/rustqual/guidance/DRY-002.md
[DRY-003]: ../../.config/rustqual/guidance/DRY-003.md
[DRY-005]: ../../.config/rustqual/guidance/DRY-005.md
[DRY-006]: ../../.config/rustqual/guidance/DRY-006.md
[RFD 153]: ../rfd/153-production-code-does-not-panic.md
[SRP-001]: ../../.config/rustqual/guidance/SRP-001.md
[SRP-002]: ../../.config/rustqual/guidance/SRP-002.md
[TQ-001]: ../../.config/rustqual/guidance/TQ-001.md
[TQ-002]: ../../.config/rustqual/guidance/TQ-002.md
[TQ-003]: ../../.config/rustqual/guidance/TQ-003.md
[catalog]: https://github.com/SaschaOnTour/rustqual/blob/main/book/reference-rules.md
[rustqual]: https://github.com/SaschaOnTour/rustqual
