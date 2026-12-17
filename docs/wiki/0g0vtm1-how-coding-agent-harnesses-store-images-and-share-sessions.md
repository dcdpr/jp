# How coding-agent harnesses store images and share sessions

- **Status**: Snapshot
- **Authors**: jp
- **Date**: 2026-11-30
- **Parent**: W-00pe50c
- **Label**: domain=conversation
- **Label**: domain=storage
- **Label**: relevant-rfd=066
- **Label**: relevant-rfd=148
- **Summary**: How Pi, OpenCode, Codex, Claude Code, and Antigravity stored
  image bytes and shared sessions in November 2026, with pinned source
  references, compared with JP's blob store design.

This page records how five coding-agent harnesses store the images in a session,
and how they share sessions between people, as found on 2026-11-30.
It was written to test the design of JP's blob store (RFD 066) against what
others do.

The harnesses are Pi, OpenCode, Codex, Claude Code, and Antigravity.

## How to check a claim

Every claim below names its evidence and links to it.
Links into source code are pinned to the commit that was read, so they keep
showing the same lines.

| Repository    | Commit read              | What it is evidence for                 |
| ------------- | ------------------------ | --------------------------------------- |
| [earendil-works/pi] | `7bfc1771`               | Pi                                      |
| [openai/codex] | `39e7013b`               | Codex                                   |
| [anomalyco/opencode] | `9268e298`, branch `dev` | OpenCode                                |
| [entireio/cli] | `5eec300b`               | Entire, and the transcripts it reads    |
| [specstoryai/getspecstory] | `694e881b`               | SpecStory, and the transcripts it reads |
| [jazzyalex/agent-sessions] | `191765aa`               | The Antigravity transcripts it reads    |

Claude Code and Antigravity are closed source, so their own code cannot be
cited.
A claim about them names one of three kinds of evidence:

| Kind               | Meaning                                                           |
| ------------------ | ----------------------------------------------------------------- |
| Vendor docs        | The product's own documentation                                   |
| Third-party source | Open-source code that parses the product's files, pinned as above |
| Report             | An issue filed by a user, not confirmed by the vendor             |

## Findings

- **Four of the five store image bytes as base64 inside the session record.**
  Pi, Codex, and OpenCode do so in their source.
  Claude Code does so according to third-party source and reports.
- **Antigravity could not be determined.** Its record is a SQLite file of
  protobuf payloads with no published schema.
- **None keeps a path to the original file as the record.** Pi and Codex read
  the file and store its bytes, and Claude Code's paths point at copies it made.
- **One has built a content-addressed blob store.** OpenCode's is in its source,
  behind a flag that is off in released builds.
- **None stores sessions in the project repository by default.** Pi has a
  setting that can point its sessions at a directory in the project.
- **A tool that does put sessions in Git has had to deal with images.** Entire
  stores them inline by default, and has one setting to move them out of the
  transcript and one to drop them.
- **Inline storage fails at scale.** Open issues report a 98 GB session file in
  Codex and a database that is 92% base64 images in OpenCode.

## Where image bytes go

| Harness     | Session store                                   | Image bytes                                     | Evidence                                 |
| ----------- | ----------------------------------------------- | ----------------------------------------------- | ---------------------------------------- |
| Pi          | JSONL under `~/.pi/agent/sessions/`             | Base64 in the message                           | Source                                   |
| OpenCode    | SQLite, `session_message` rows                  | Base64 in the row; a `blob` table behind a flag | Source                                   |
| Codex       | JSONL rollouts under `sessions/`                | Base64 data URLs in the rollout                 | Source, reports                          |
| Claude Code | JSONL under `~/.claude/projects/`               | Base64 in the transcript, plus copies on disk   | Third-party source, vendor docs, reports |
| Antigravity | SQLite per conversation, and a JSONL transcript | Not determined                                  | Third-party source                       |

### Pi

- **An image is a base64 string.** `ImageContent` is `{ type: "image", data,
  mimeType }`, and the source comments `data` as "base64 encoded image data"
  ([Pi ImageContent]).
- **User messages and tool results hold images.** The `content` of `UserMessage`
  and of `ToolResultMessage` is an array that can hold `ImageContent` ([Pi
  UserMessage], [Pi ToolResultMessage]).
- **The whole message is written to the session file.**
  `SessionManager._persist` appends `JSON.stringify(entry)` as one line, and a
  message entry holds the message itself ([Pi session-manager.ts]).
- **A file becomes bytes when it is read.** The `read` tool reads an image file
  and returns an image block ([Pi read.ts]).
  A file named on the command line is read into an `ImageContent` the same way
  ([Pi file-processor.ts]).
- **Images are resized before they enter a message.** The defaults are 2000 by
  2000 pixels and 4.5 MB of base64 ([Pi image-resize-core.ts]).
  An image that cannot be brought under them is replaced by the text "[Image
  omitted: could not be resized below the inline image size limit.]"
  ([Pi image-process.ts]).
  `images.autoResize` is on by default ([Pi settings-defaults.ts]).
- **One payload is kept outside the file.** A truncated shell result records
  `fullOutputPath`, the path of a file that holds the full output ([Pi
  messages.ts]).
- **Location.** Sessions live under `~/.pi/agent/sessions/--<path>--/` ([Pi
  session-format.md]).
  The `sessionDir` setting moves them, and a relative path resolves from the
  working directory ([Pi settings.md]).

### OpenCode

- **A message is a row of JSON.** `session_message.data` is a JSON text column
  ([OpenCode sql.ts]).
- **Media is inline unless a flag is on.** A user file holds base64 `data` and a
  tool file holds a `data:` URI.
  `externalize` returns the message unchanged when the `media_blob` flag is off
  ([OpenCode blob.ts]).
- **The flag is off in released builds.** Its description is "Store new session
  media once in a deduplicated blob table instead of inline in every message
  row" ([OpenCode flag.ts]).
  Flags default to on only on the `local` and `dev` channels ([OpenCode
  resolve.ts]).
- **The store is recent.** It was added on 2026-10-25 ([OpenCode blob store
  commit]).

What the blob store does, with the function or table that shows it:

| Aspect             | OpenCode's blob store                                              | Shown by           |
| ------------------ | ------------------------------------------------------------------ | ------------------ |
| Identity           | Lowercase hex SHA-256 of the raw bytes                             | `hashBytes`        |
| Reference          | `media:<hash>` where the bytes were                                | [OpenCode stored.ts]      |
| What moves         | User files and tool `data:` files; text is not moved               | `externalize`      |
| Storage            | Table `blob`: hash, MIME type, byte count, width, height, bytes    | [OpenCode sql.ts]      |
| Liveness           | Table `blob_ref`: session, message, hash                           | [OpenCode sql.ts]      |
| Deletion           | Refs are deleted, then every blob that no ref names                | `release`          |
| Read for the model | Refs are replaced by the bytes                                     | `hydrate`          |
| Missing blob       | Reads as the text `[media unavailable: name (mime)]`               | `unavailable`      |
| Client fetch       | A client that opts in keeps refs; only a referenced blob is served | `keepRefs`, `read` |
| Existing data      | A function for offline backfills moves inline media into blobs     | `split`            |

The functions are in [OpenCode blob.ts].

- **Reports of the inline form.** An open issue against v2.0.20 measured 538 MB
  of a 587 MB database as base64 image text, in 298 data URIs across 3,697
  message rows ([OpenCode #58436]).
- **An earlier attempt.** A pull request with the same aim measured a 15 GB
  database as 85% image bytes, 19% of them exact duplicates.
  It was closed unmerged by automated cleanup on 2026-11-19 ([OpenCode #56991]).
- **Images are normalized.** The defaults are 2000 by 2000 pixels and 5,242,880
  base64 bytes, an attachment is capped at 20 MiB, and an attachment is read
  when the prompt is admitted ([OpenCode attachments], vendor docs).

### Codex

- **A local image is read and turned into a data URL.**
  `snapshot_local_user_input` replaces `UserInput::LocalImage { path }` with an
  inline `image_url`.
  Its doc comment reads "Snapshots local image and audio input into portable,
  validated data URLs" ([Codex local_media.rs]).
  The terminal UI calls it before it submits a message ([Codex
  image_submission.rs]).
- **An image a tool returns becomes a data URL too.** An MCP `image` block is
  converted to an `InputImage` with an inline data URL ([Codex mcp_content.rs]).
- **The persistence policy keeps these records whole.** `persisted_rollout_item`
  returns a `ResponseItem` unchanged.
  It truncates only command output and MCP results inside `ItemCompleted`
  events, to 64 KiB each ([Codex policy.rs]).
  The local store's writer runs items through that policy before recording them
  ([Codex live_writer.rs]).
- **Truncating tool output keeps images.** `truncate_measured_output_iter`
  charges text and audio against the budget and always keeps `InputImage` items
  ([Codex output-truncation]).
- **Reports match the source.** One rollout reached 98,277,570,375 bytes, with
  `input_image` records holding data URLs for user images and tool output.
  A second user reports 72.9 GB of sessions and 11.7 GB of memory when the app
  loads them ([Codex #40111]).
- **Cold rollouts are compressed.** A background worker "compresses cold local
  rollout files", and readers accept `.jsonl` and `.jsonl.zst` ([Codex
  compression.rs]).
- **Two mitigations have merged, both behind flags.** One counts retained images
  in the compaction budget ([Codex #40280]), and one removes inline media from
  app-server notifications ([Codex #41416]).
  Neither moves bytes out of the rollout.
- **Location.** Rollouts live in `sessions` and `archived_sessions` under the
  Codex home ([Codex rollout lib.rs]).

### Claude Code

Claude Code is closed source.

- **Location.** A session is a JSONL transcript under
  `~/.claude/projects/<project>/`, and the entry format is internal ([Claude
  Code sessions], vendor docs).
- **Images are inline base64.** Entire's image code treats Claude Code as one of
  the "agents that inline base64 images" ([Entire imageextract.go], third-party
  source).
  Its documentation gives the shape: an object with `"type": "image"` and base64
  under `source.data` ([Entire security doc], third-party source).
  Three issues describe the same block ([Claude Code #27869], [Claude Code
  #66141], [Claude Code #93429], reports).
- **Copies are also written to disk, for the model's tools** ([Claude Code
  directory], vendor docs):

| Copy                            | Location                                                    |
| ------------------------------- | ----------------------------------------------------------- |
| Pasted and attached images      | An `images/` directory per session under the temp directory |
| Full-size images from MCP tools | `projects/<project>/<session>/tool-results/`                |
| Large tool outputs              | The same `tool-results/` directory                          |
| Large pastes                    | `paste-cache/`                                              |

- **An MCP image is given to the model twice.** The model sees an inline copy
  that "may be scaled down or compressed", and is given the path of the original
  ([Claude Code MCP images], vendor docs).
- **Retention.** Transcripts and these copies are deleted after
  `cleanupPeriodDays`, 30 by default ([Claude Code directory], vendor docs).
- **Cost of images in context.** One report measured 18 browser screenshots as
  64% of a 2.7 MB transcript, and about 279,000 input tokens on every later
  request against about 20,000 for a fresh session ([Claude Code #27869],
  report).
- **One oversized image fails later requests.** A report quotes the error "At
  least one of the image dimensions exceed max allowed size for many-image
  requests: 2000 pixels" ([Claude Code #66141], report).

### Antigravity

Antigravity is closed source.
Its public repository holds a README, a changelog, and examples ([Antigravity
CLI repository]).

- **The record `agy` resumes from is a SQLite file.** `conversations/<id>.db`
  holds one row per step with protobuf payloads, and no schema ships with the
  CLI.
  SpecStory's format notes say "Resume reads this SQLite store, not the
  transcript", tested by moving each file aside in turn ([SpecStory Antigravity
  format], third-party source).
- **A JSONL transcript is written alongside it.**
  `brain/<id>/.system_generated/logs/transcript_full.jsonl` holds one step per
  line ([SpecStory Antigravity format], third-party source).
- **A step's `content` is a string.** Two independent parsers read it as one
  ([SpecStory Antigravity format], [agent-sessions Antigravity parser],
  third-party source).
- **A generated image is a file.** The result of `generate_image` reads
  `Generated image is saved at <path>` ([SpecStory Antigravity format],
  third-party source).
- **How an attached image is stored was not determined.** It would be inside the
  protobuf payloads.
  One write-up lists a `.user_uploaded/` directory for uploaded files
  ([Antigravity brain write-up]); SpecStory's layout of the CLI's directory does
  not list it.
- **Vendor docs confirm little.** Artifacts include images and browser
  recordings ([Antigravity artifacts]), and the CLI caches the last conversation
  of each directory ([Antigravity resume]).

## How sessions are shared

| Harness     | Local export       | Hosted sharing                              | Evidence       |
| ----------- | ------------------ | ------------------------------------------- | -------------- |
| Pi          | JSONL or HTML      | `/share` to Radius or a private GitHub gist | Source         |
| OpenCode    | Markdown or JSON   | None; retired on 2026-10-15                 | Source         |
| Codex       | Markdown           | A share link in the Codex App               | Source, report |
| Claude Code | Plain text         | Links for cloud and Remote Control sessions | Vendor docs    |
| Antigravity | To the desktop app | None found                                  | Vendor docs    |

- **Pi.** `shareSession` exports the current branch as JSONL and uploads it to
  Radius, or exports HTML and runs `gh gist create --public=false` ([Pi
  session-share.ts]).
  The JSONL export writes entries as they are stored, images included ([Pi
  session-export.ts]).
- **OpenCode.** "Session sharing was retired in #55716 and V2 has no sharing"
  ([OpenCode legacy README]).
  That pull request, merged on 2026-10-15, removed the `/share` command
  ([OpenCode #55716]).
  The export dialog offers Markdown and JSON with a sanitize option ([OpenCode
  export.rs]), and `opencode session export` writes JSON ([OpenCode session
  export help]).
- **Codex.** The export dialog offers to "Save the complete conversation as
  Markdown" or copy it ([Codex transcript_export.rs]).
  The App's share link is known from one issue ([Codex #34693], report).
- **Claude Code.** `/export` writes plain text ([Claude Code sessions], vendor
  docs).
  A shared cloud or Remote Control session shows recipients "images you added"
  and screenshots ([Claude Code sharing], vendor docs).
- **Antigravity.** The README lists "Session Export: Export terminal sessions to
  the Antigravity 2.0 GUI" ([Antigravity CLI repository]), and the CLI imports
  conversations from the App on the same machine ([Antigravity resume], vendor
  docs).

### Sessions in Git

No harness examined writes sessions into the repository by default.
Two third-party tools do.

**Entire** stores transcripts in the code repository, by default as one Git ref
per checkpoint, `refs/entire/checkpoints/<shard>/<id>`, outside every branch
([Entire security doc]).
It has three ways to handle an image, described in the same document:

| Setting                        | What is stored                                                    |
| ------------------------------ | ----------------------------------------------------------------- |
| Default                        | The image, "inline in the transcript as base64", unredacted       |
| `redaction.externalize_images` | The image as its own file under the checkpoint's `assets/` folder |
| `redaction.drop_images`        | A 1x1 placeholder image; the original is not stored               |

- **Externalizing leaves a placeholder.** The transcript keeps
  `entire-asset:assets/img-<hex>.<ext>`, and the swap is checked to restore the
  transcript byte for byte ([Entire imageextract.go]).
- **Asset names are random, and Git deduplicates.** A comment in the code reads
  "git dedupes identical blobs across checkpoints by content" ([Entire
  imageextract.go]).
- **A large image stays inline.** Each asset is one Git object, and one over the
  size limit could not be pushed ([Entire imageextract.go]).
- **Dropping exists for privacy.** The document says the setting exists "because
  no redaction layer reads image content" ([Entire security doc]).

**SpecStory** writes Markdown into `.specstory/history/`, which a team can
commit ([SpecStory features], vendor docs).
For Pi sessions its notes say "Text is rendered; images remain in raw records"
([SpecStory Pi format]).
Other agents were not checked.

## Compared with JP

- **RFD 066 arrives where OpenCode did.** Both name a blob by the SHA-256 of its
  raw bytes, leave a reference in the record, and read a missing binary blob as
  a line of text.
- **They differ in what moves and how blobs are deleted.** OpenCode moves media
  only and deletes a blob when its last reference is released, inside a database
  transaction.
  RFD 066 moves what its rules select, by default any payload over 4 KiB, and
  stores files.
  It removes a blob when its last reference is dropped too, and finds that out
  by reading the other conversations where OpenCode keeps a reference table.
- **Deduplication has a measured payoff**: 19% of image bytes in one OpenCode
  database were exact duplicates.
- **A file path is not used as the record.** Pi and Codex both copy the bytes in
  when the file is read, and Codex's source calls the result "portable".
- **Entire is the precedent for image bytes in Git.** It needed a way to move
  images out of the transcript and a way to keep them out of Git.
  RFD 066 has the first by design.
  It leaves an equivalent of the second to future work; a `--local` conversation
  keeps a whole conversation out of the workspace.
- **Entire's reason for the second is privacy as much as size.** A screenshot
  can show a secret, and nothing scans images.
- **JP differs from Entire in where the files are.** JP's Workspace Projection
  (RFD 031) puts them in the working tree; Entire uses refs that no branch
  shows.
- **Images accumulating in context is a known cost**, apart from storage.
  JP's answers are the resource compaction policy (RFD 147) and T-1rn0qp6.
- **Resizing is common.** Pi resizes to 2000 by 2000 pixels, OpenCode does the
  same by default, and Codex resizes to fit unless the image's `detail` is
  `original` ([Codex local_media.rs]).
  RFD 148 does not resize and replaces an oversized image with a placeholder.
- **Anthropic's many-image limit is not a documented constant.** The docs say
  the error "states the current limit in pixels" and advise that neither
  dimension exceed 3,000 px ([Anthropic vision docs]).
  A report from June 2026 quotes 2000 pixels ([Claude Code #66141]).
  RFD 148 uses 3000 pixels.

## What could not be checked

- **Claude Code's and Antigravity's own code.** Both are closed source, so every
  claim about them rests on vendor docs, third-party source, or reports.
- **How Antigravity stores an attached image.** The payloads are protobuf and no
  schema is published.
- **The Codex App's share link.** It is known from one issue.
- **Codex's ordinary append path.** The policy call was read in
  `seal_realtime_records`; `write_and_project`, which ordinary appends go
  through, was not read.
  The policy keeps response items whole either way.
- **Which OpenCode release, if any, turns `media_blob` on.**
- **What SpecStory does with images for agents other than Pi.**

[Anthropic vision docs]: https://platform.claude.com/docs/en/build-with-claude/vision#request-limits
[Antigravity CLI repository]: https://github.com/google-antigravity/antigravity-cli
[Antigravity artifacts]: https://antigravity.google/docs/artifacts
[Antigravity brain write-up]: https://domesticmouse.github.io/antigravity-brain-exploration/brain.html
[Antigravity resume]: https://antigravity.google/docs/cli/commands/resume
[Claude Code #27869]: https://github.com/anthropics/claude-code/issues/27869
[Claude Code #66141]: https://github.com/anthropics/claude-code/issues/66141
[Claude Code #93429]: https://github.com/anthropics/claude-code/issues/93429
[Claude Code MCP images]: https://code.claude.com/docs/en/mcp#images-in-tool-results
[Claude Code directory]: https://code.claude.com/docs/en/claude-directory#application-data
[Claude Code sessions]: https://code.claude.com/docs/en/sessions#where-transcripts-are-stored
[Claude Code sharing]: https://code.claude.com/docs/en/share-sessions
[Codex #34693]: https://github.com/openai/codex/issues/34693
[Codex #40111]: https://github.com/openai/codex/issues/40111
[Codex #40280]: https://github.com/openai/codex/pull/40280
[Codex #41416]: https://github.com/openai/codex/pull/41416
[Codex compression.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/rollout/src/compression.rs
[Codex image_submission.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/tui/src/chatwidget/image_submission.rs
[Codex live_writer.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/thread-store/src/local/live_writer.rs
[Codex local_media.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/user-input/src/local_media.rs
[Codex mcp_content.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/protocol/src/models/mcp_content.rs
[Codex output-truncation]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/utils/output-truncation/src/lib.rs
[Codex policy.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/rollout/src/policy.rs
[Codex rollout lib.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/rollout/src/lib.rs
[Codex transcript_export.rs]: https://github.com/openai/codex/blob/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c/codex-rs/tui/src/chatwidget/transcript_export.rs
[Entire imageextract.go]: https://github.com/entireio/cli/blob/5eec300b2f3c870ac2ac1a5fff3b41408baec189/cmd/entire/cli/transcript/imageextract/imageextract.go
[Entire security doc]: https://github.com/entireio/cli/blob/5eec300b2f3c870ac2ac1a5fff3b41408baec189/docs/security-and-privacy.md
[OpenCode #55716]: https://github.com/anomalyco/opencode/pull/55716
[OpenCode #56991]: https://github.com/anomalyco/opencode/pull/56991
[OpenCode #58436]: https://github.com/anomalyco/opencode/issues/58436
[OpenCode attachments]: https://opencode.ai/docs/attachments/
[OpenCode blob store commit]: https://github.com/anomalyco/opencode/commit/70c69f06f9d7ae3103d923898d926d88f3c97f4d
[OpenCode blob.ts]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/core/src/session/blob.ts
[OpenCode export.rs]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/cli-rs/crates/tui/src/dialogs/export.rs
[OpenCode flag.ts]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/schema/src/config/flag.ts
[OpenCode legacy README]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/services/legacy/README.md
[OpenCode resolve.ts]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/core/src/flag/resolve.ts
[OpenCode session export help]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/cli-rs/crates/cli/tests/fixtures/cli/help/session.export.txt
[OpenCode sql.ts]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/core/src/session/sql.ts#L185-L212
[OpenCode stored.ts]: https://github.com/anomalyco/opencode/blob/9268e29823012e527d1b5ed98e3201cbedaafb4c/packages/core/src/session/stored.ts#L10-L21
[Pi ImageContent]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/ai/src/types.ts#L460-L464
[Pi ToolResultMessage]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/ai/src/types.ts#L668-L673
[Pi UserMessage]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/ai/src/types.ts#L607-L611
[Pi file-processor.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/cli/file-processor.ts
[Pi image-process.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/utils/image-process.ts
[Pi image-resize-core.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/utils/image-resize-core.ts
[Pi messages.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/core/messages.ts
[Pi read.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/core/tools/read.ts
[Pi session-export.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/core/session-export.ts
[Pi session-format.md]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/docs/session-format.md
[Pi session-manager.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/core/session-manager.ts#L1184-L1201
[Pi session-share.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/modes/interactive/session-share.ts
[Pi settings-defaults.ts]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/src/core/settings-defaults.ts
[Pi settings.md]: https://github.com/earendil-works/pi/blob/7bfc177169bcebbdf0145eee020cd803f516d64f/packages/coding-agent/docs/settings.md
[SpecStory Antigravity format]: https://github.com/specstoryai/getspecstory/blob/694e881b484457a05f84a09a702ba7a45be23250/specstory-cli/pkg/providers/antigravitycli/ANTIGRAVITY-FORMAT.md
[SpecStory Pi format]: https://github.com/specstoryai/getspecstory/blob/694e881b484457a05f84a09a702ba7a45be23250/specstory-cli/pkg/providers/piagent/PI-FORMAT.md
[SpecStory features]: https://docs.specstory.com/specstory/features
[agent-sessions Antigravity parser]: https://github.com/jazzyalex/agent-sessions/blob/191765aaa517658c901be8675d8814f2e1b8256b/AgentSessions/Services/AntigravityTranscriptParser.swift
[anomalyco/opencode]: https://github.com/anomalyco/opencode/tree/9268e29823012e527d1b5ed98e3201cbedaafb4c
[earendil-works/pi]: https://github.com/earendil-works/pi/tree/7bfc177169bcebbdf0145eee020cd803f516d64f
[entireio/cli]: https://github.com/entireio/cli/tree/5eec300b2f3c870ac2ac1a5fff3b41408baec189
[jazzyalex/agent-sessions]: https://github.com/jazzyalex/agent-sessions/tree/191765aaa517658c901be8675d8814f2e1b8256b
[openai/codex]: https://github.com/openai/codex/tree/39e7013b3fe7639f6f64e5dd3c0f9ed16729dc4c
[specstoryai/getspecstory]: https://github.com/specstoryai/getspecstory/tree/694e881b484457a05f84a09a702ba7a45be23250
