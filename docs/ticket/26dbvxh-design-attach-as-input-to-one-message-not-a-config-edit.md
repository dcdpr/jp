# Design --attach as input to one message, not a config edit

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: client=cli
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=145
- **Label**: type=pre-rfd

Since T-24t2b2p, `jp query --attach <url>` does two things:

- **It declares the attachment.** `apply_attachments` adds the URL to
  `conversation.attachments`, and `attach_urls` skips a URL that is already
  there.
  This happens once per attachment.
- **It records a snapshot.** `attach_declared` reads the attachment and stores
  its content on the message of this turn.
  This happens on every invocation that passes the flag.

No config value expresses the second part.
`--cfg conversation.attachments+=<url>` declares the attachment, and repeating
it does nothing, while repeating `--attach <url>` records another snapshot.
Every other flag that edits config is equal to its `--cfg` form.

**Starts**: after T-24t2b2p merges.
It needs a decision before code.
RFD 065 is in Discussion, so the decision is written into its "Config and
`--attach`" section, and this ticket closes when that section states it.

## Proposal

Split the two meanings by where they live:

- `--attach` attaches to the message of this turn and does not write config.
  It is input to the message, as the query text and `--schema` are.
- `conversation.attachments` is the standing list.
  Config files, `--cfg`, and `jp attachment add` write it, and each entry is
  read once.

Nothing about how a conversation is stored changes: a snapshot is a resource on
its request either way.
A conversation created before the change keeps a config entry for each
attachment it got from the flag.
That entry is already recorded, so it is not read again.

## Rejected so far

Keep `--attach` as a config edit only, and add a flag that reads an attachment
again.
`jp query -a file "review this"` would then do nothing for a file that was
attached ten turns ago, and the model would read the old copy.

## To settle

- [ ] Whether `--attach` stops writing `conversation.attachments`
- [ ] What `jp attachment ls`, `jp attachment rm`, and `jp conversation show`
      list once an attachment from the flag is no declaration; T-24ydabp lists
      the resources of each message
- [ ] What a fork that drops the turn does: it loses the snapshot as it loses
      the message, while a config entry is read again
- [ ] What a snapshot from the flag lists under `computer.jp/attachments`, and
      whether a config entry added later for the same URL counts as recorded
- [ ] Whether the `add_attachment` tool of RFD 145 still declares what it
      attaches, or returns the resource as its result only
- [ ] RFD 131 lists `--attachment` among the flags that map to config on every
      queued turn; say what a queued reply does with it

T-24ypcm2 designs attachments that are read again on each turn, and whether an
unchanged attachment records another copy.
It builds on what a declaration is, which this ticket decides.
