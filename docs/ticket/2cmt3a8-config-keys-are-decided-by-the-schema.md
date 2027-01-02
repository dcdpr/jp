# Config Keys Are Decided by the Schema

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: tracking-rfd=162
- **Label**: type=tracking

Tracking ticket for [RFD 162].

A Decision has no implementation plan, so the work is four child tickets:

1. T-2cmtc5v: move the schema walk and the list of renamed keys into
   `jp_config`.
   Can be merged on its own.
2. T-2cmtdsh: walk config files against the schema before deserializing.
   Depends on T-2cmtc5v.
3. T-2cmtdsj: resolve `--cfg` and `JP_CFG_*` keys by schema before `assign`.
   Depends on T-2cmtc5v.
4. T-2cmtdsk: test that a dotted assignment equals the same table in a file.
   Depends on T-2cmtdsh and T-2cmtdsj.

None of the four changes what happens to an unknown key, which fails the command
until RFD 164 is built.

Done when all four are closed.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
