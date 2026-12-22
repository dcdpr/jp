# Add jp rfd delete and end the Abandoned state for drafts

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=tooling
- **Label**: relevant-rfd=001
- **Label**: relevant-rfd=116
- **Label**: type=enhancement

A draft should end in one of two ways: it is promoted, or it is removed.
Removal has no command, and a third ending, Abandoned, keeps the draft file and
its slot permanently.

## What goes wrong

- **Removing a draft by hand leaves its ID behind.** RFD 001 says a replaced
  draft is deleted.
  `jp rfd` has no subcommand for that and the file tools refuse `docs/rfd/`, so
  the file is removed with `rm` and `.priority.json` is edited by hand.
  Every ticket and draft that cites the ID keeps citing it.
  `jp rfd draft` then skips the slot and warns on every run until the citations
  are reworded (T-1ngtsjf).
  The two theming drafts removed under T-1xfj8xb were cited in three tickets,
  one of them in its title, and all three were reworded by hand.
- **An abandoned draft holds a slot forever.** RFD 001 defers numbering to
  "avoid number gaps from abandoned drafts", and two paragraphs later lets a
  draft be marked Abandoned.
  D05 is the only such draft.
  Currently 69 of the 99 slots hold a draft.

## Settled

- **A draft is promoted or removed.** `jp rfd abandon` refuses a draft.
  What is worth keeping from a draft goes into a ticket or a wiki Snapshot page
  before it is removed, and `jp rfd draft --from-ticket` starts a new draft from
  a ticket later.
- **Tickets keep citing drafts by ID.** Banning draft citations in tickets, as
  they are banned in published RFDs, was rejected because tickets track draft
  work, and promotion already rewrites draft IDs in them.
- **Slots stay reusable.** Retiring the ID of a removed draft was rejected
  because drafts are removed often enough to exhaust the 99 slots.
- **So removal rewrites citations, as promotion does.** Promotion replaces a
  draft ID with its permanent number, in old ticket descriptions and comments
  too.
  Removal replaces it with the draft title.
  A command that refused a cited draft instead would be bypassed with `rm`.

## The work

- [ ] Add `jp rfd delete DNN`: remove the draft file and its entry in
      `.priority.json`.
      A published RFD is refused, since those are never deleted.
- [ ] Rewrite every citation of the ID in tickets and other drafts to the draft
      title, and remove reference definitions that point at its file.
- [ ] Remove the draft from the `Requires` and `Extends` fields of other drafts,
      and report each one.
- [ ] Print every file changed, open tickets first.
      The rewrite keeps sentences accurate, but it cannot detect when a ticket
      about the draft has lost its subject.
- [ ] Clear the `Promoted to` field of a ticket that names the deleted draft,
      and append a comment to that ticket with the draft title and its
      permalink.
      The field is read back as an RFD ID (`jp rfd draft --from-ticket`), so a
      title there would not parse, and a stale ID would resolve to whatever
      draft takes the slot next.
      The ticket keeps its status, because removing the draft does not revive
      the work.
      `jp rfd draft --from-ticket` can then seed a new draft from it.
- [ ] Have `jp rfd abandon` refuse a draft and name `delete`.
- [ ] Expose `delete` to assistants as a tool alongside `rfd_abandon`.
- [ ] Update RFD 001: the Draft section, the tooling table, and the sentence
      that lets an unpursued draft be abandoned.
      The drafts index (`docs/rfd/drafts/index.md`) says a draft may "be
      abandoned" too.
- [ ] Say "not permanent" where the text says "not published" (see below): the
      Draft section of RFD 001, `.jp/config/skill/rfd.toml`, and the comment and
      error message of `findStrayDraftRefs` in `rfd-shared.mjs` in the site.
- [ ] Remove D05 with the command.
      D33 cites it on four lines.

## Drafts are published, and not permanent

The site serves every draft on the web: `/rfd/drafts/` lists them separately
from published RFDs, and each has a page at `/rfd/drafts/DNN-slug`.
What sets a draft apart is that its address is not permanent.
A published RFD is reached by a short link (`/rfd/101`, `/rfd-101`) that
outlives a reworded title.
A draft gets no short link because its ID is recycled (`redirects.mjs` in the
site).

RFD 001 still says the site build excludes `drafts/`, and gives that as the
reason a published RFD may not cite a draft.
The reason that holds is permanence: a draft can be removed, and its ID reused.

So removing a draft removes its page, and its address answers "not found" from
then on.
That is the contract, and `delete` leaves no stub behind, because a stub would
give the draft a permanent address.

## Linking to the removed draft

A rewritten citation can link to the draft as it last existed, so a sentence
such as "that draft rejects X" stays checkable.

- **Now: a commit permalink**, using the same format as wiki Snapshot pages
  citing source files ([RFD 127]): the draft file at the latest default-branch
  commit containing it, under `plugins.command.vite.options.repository`.
  `jp wiki pin` already resolves this commit and enforces that it is on the
  default branch, since squash merges discard intermediate commits on a branch.
- **Later: the site itself.** [RFD 122] names versioned documentation per
  release as a possibility.
  The site already renders drafts, so a versioned build can serve the removed
  page under the release that still contained it, with a notice that later
  versions removed it.
  A version per release does not hold a draft that was added and removed between
  two releases, so the commit stays the address.

What it needs:

- **Permalinks are ignored by the ID scan and by promotion.** A permalink to a
  draft file contains the draft ID in its path (`…/drafts/DNN-slug.md`).
  Currently, the citation scan reads that as a citation, and promoting a later
  draft in the same slot would rewrite it.
  The path also carries the slug, which is why the site gives drafts no short
  link: with the slug, a stale address is visibly stale.
  A path matches a draft only when both ID and slug match.
- **A draft that never reached the default branch** has no permalink, and gets
  its title alone.

The links belong in the first version, because a citation rewritten to a bare
title has no ID left for a later version to find.

## Open questions

- How a citation in a ticket title is rewritten.
  A title is capped at 60 characters, and T-0n0pjkk names a draft in its title.
- Whether `delete` asks for confirmation when an open ticket cites the draft.

[RFD 122]: ../rfd/122-release-pipeline.md
[RFD 127]: ../rfd/127-in-repo-project-wiki.md
