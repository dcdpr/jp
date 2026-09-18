# `jp c edit` rejects two property flags in one invocation

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: client=cli
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: type=bug

`jp conversation edit --pin --local` fails with:

```
error: the argument '--pin [<PIN>]' cannot be used with '--local [<LOCAL>]'
```

The six property flags (`--local`, `--pin`, `--tmp`, `--no-tmp`, `--title`,
`--no-title`) each declare `#[arg(group = "property")]` without the group being
declared anywhere.
A group clap creates implicitly is `multiple(false)`, so at most one of the six
may appear per invocation.

## Why this looks unintended

`Edit::run_property_edit` applies all six mutations in sequence, one `if` per
flag, over a single acquired lock.
Under `multiple(false)` five of those six branches can never run in the same
invocation, which is not how the function is written.

Two of the flags carry pairwise exclusions that the group already implies:

```rust
#[arg(long = "tmp",   group = "property", conflicts_with = "no_expires_at")]
#[arg(long,           group = "property", conflicts_with = "no_title")]
```

`--tmp`/`--no-tmp` and `--title`/`--no-title` are *contradictory* pairs, so
forbidding each pair specifically only makes sense if the group was expected to
admit several flags at once.
As written, both attributes are dead.

## Why it is filed rather than fixed

RFD 047 describes the property flags only as a group that conflicts with the
file flags; it never says whether two property flags compose.
The shipped behaviour has always rejected the combination, and widening it is a
behaviour decision rather than a defect with an obvious right answer.

Either outcome needs a test and a line in RFD 047:

- **Allow them.** Declare the group as
  `#[command(group(ArgGroup::new("property").multiple(true)))]`, keeping the two
  `conflicts_with` pairs, which then start doing the job they were written for.
  `run_property_edit` needs no change.
- **Keep them exclusive.** Then drop the two `conflicts_with` attributes and
  collapse `run_property_edit`'s six independent `if`s, since only one can ever
  fire.

## Related

The `file` group on the same struct had the identical defect and was fixed in
commit 627a59cd, where the combination *is* documented (RFD 047, "Flags can be
combined to open multiple files").
That fix declares only the `file` group, deliberately leaving this question
open.
