# Update RFD 066 for two-root blob storage

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=storage
- **Label**: package=jp_storage
- **Label**: relevant-rfd=066
- **Label**: type=task

RFD 066 stores blobs the way conversations are stored: the user-local store
holds every blob, and `.jp/blobs/` is a projection of the blobs that projected
conversations reference (`Projection` in `jp_storage`).
This ticket tracked bringing the rest of the RFD in line with that rule, from a
reading of `crates/jp_storage/src/lib.rs` and `load.rs` on 2026-11-30.

The same update made what becomes a blob configurable per tool
(`conversation.tools.<name>.blobs.store`), with one default of 4 KiB for every
type, and made a missing blob read as a placeholder.
RFD 066 holds both designs, and W-0g0vtm1 holds the research on how other
harnesses store image bytes.

## Reads and writes across the two roots

- [x] A read looks in the user-local store, then in `.jp/blobs/`
- [x] A write leaves every referenced blob present in each root its `Projection`
      selects, copying in either direction
- [x] `Storage::sync_projection` and the import of a workspace-only conversation
      (`import_external_copy`) copy the referenced blobs to the user-local store
- [x] A workspace without user-local storage has one store, `.jp/blobs/`
- [x] A blob no store holds is skipped, and its reference is written back
      unchanged

## Removal

- [x] A blob is removed by the action that drops its last reference in a root:
      removing the conversation, turning its projection off (`jp conversation
      edit --local`), or a write that leaves the reference out.
      There is no background sweep
- [x] `jp doctor` lists what those actions leave: blobs nothing references, with
      a named fix, and references whose blob is missing
- [x] A removal and a write exclude each other through a `blobs` lock, so a blob
      that is about to be referenced again is not removed
- [x] The Drawbacks say that removing a blob changes files a VCS tracks
- [x] A checkout that ignores `.jp/blobs/` gets its blobs copied back from the
      user-local store on the next write

## What a team commits

- [x] A missing blob, text or binary, reads as a placeholder, and the
      conversation loads.
      A placeholder is computed for a request or for display and is never stored
- [x] Text and binary blobs share one `blobs/` directory.
      Keeping part of a conversation out of the workspace is Future Work in the
      RFD, and a `--local` conversation keeps a whole one out

## Text of the RFD

- [x] The RFD uses the code's and the glossary's terms for the two roots and for
      projection
- [x] The Motivation cites W-0g0vtm1, and the "Reference counting" alternative
      compares JP's removal with OpenCode's reference table
- [x] The `Summary` metadata field matches the RFD
