# Bookworm treats an incomplete documentation download as a complete cache entry

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-19
- **Label**: domain=tooling
- **Label**: package=bookworm
- **Label**: type=bug

`bookworm::dl::download` uses `destination.is_dir()` as its cache-hit test
before returning the cached path.
The directory is created by `unzip` before the download pipeline finishes:
`unzip`, `sanitize`, and `rewrite_urls` all run afterward and can return errors.

A transient failure while fetching a stylesheet or script in `rewrite_urls`
therefore leaves an existing destination directory.
A retry with the same ETag immediately returns that path and never retries the
missing asset or unfinished URL rewrites.
An extraction failure can leave missing HTML pages with the same permanent
cache-hit behaviour.
Concurrent callers can also observe the directory while its producer is still
extracting it.

## Evidence and reproduction

Read directly from `crates/contrib/bookworm/src/dl.rs`: `download` returns on
directory existence; `unzip` creates parent directories and writes files
directly into the destination; `rewrite_urls` propagates HTTP and filesystem
errors without invalidating that directory.
No completion marker is consulted.

To reproduce with a controlled transport, serve an archive successfully, then
fail one required static-asset request.
Retry the same crate/version with the same ETag after restoring the asset.
The retry should finish the download but instead returns the incomplete
directory without requesting the missing asset.
This failure path has not been exercised against a live docs.rs server during
the audit.

## Required outcome

- A cache hit must mean extraction, sanitization, and URL rewriting all
  completed.
- Failed and interrupted downloads must remain retryable.
- A concurrent reader must not receive a partially populated docset.
- Add a deterministic test that forces failure after destination creation, then
  proves a retry completes the missing work.

Consider building in a private sibling staging directory and publishing only
after success.
Account for two producers racing to publish the same ETag and for incomplete
directories created by existing versions; blindly deleting the destination on
error can remove another caller's work.
The asset-URL fix in `9c40abd7` does not address cache publication.
