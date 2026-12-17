# Add jp rfd delete and end the Abandoned state for drafts

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=tooling
- **Label**: relevant-rfd=001
- **Label**: relevant-rfd=116
- **Label**: type=enhancement

A draft should end in one of two ways: it is promoted, or it is removed.
Removal has no command, and a third ending, Abandoned, keeps a draft's file and
its slot for good.

## What goes wrong

- **Removing a draft by hand leaves its id behind.** RFD 001 says a replaced
  draft is deleted.
  `jp rfd` has no subcommand for that and the file tools refuse `docs/rfd/`, so
  the file is removed with `rm` and `.priority.json` is edited by hand.
  Every ticket and draft that cites the id keeps citing it.
  `jp rfd draft` then skips the slot and warns on every run until the citations
  are reworded (T-1ngtsjf).
  The two theming drafts removed under T-1xfj8xb were cited in three tickets,
  one of them in its title, and all three were reworded by hand.
- **An abandoned draft holds a slot forever.** RFD 001 defers numbering to
  "avoid number gaps from abandoned drafts", and two paragraphs on lets a draft
  be marked Abandoned.
  D05 is the one such draft. 69 of the 99 slots hold a draft today.

## Settled

- **A draft is promoted or removed.** `jp rfd abandon` refuses a draft.
  What is worth keeping from a draft goes into a ticket or a wiki Snapshot page
  before it is removed, and `jp rfd draft --from-ticket` starts a new draft from
  a ticket later.
- **Tickets keep citing drafts by id.** Banning it, as published RFDs are
  banned, was turned down: tickets are where draft work is tracked, and
  promotion already rewrites the ids in them.
- **Slots stay reusable.** Retiring the id of a removed draft was turned down:
  drafts are removed often enough to use the slots up.
- **So removal rewrites citations, as promotion does.** Promotion replaces a
  draft's id with its permanent number, in old ticket descriptions and comments
  too.
  Removal replaces it with the draft's title.
  A command that refused a cited draft instead would be bypassed with `rm`.

## The work

- [ ] Add `jp rfd delete DNN`: remove the draft's file and its entry in
      `.priority.json`.
      A published RFD is refused, since those are never deleted.
- [ ] Rewrite every citation of the id in tickets and other drafts to the
      draft's title, and remove reference definitions that point at its file.
- [ ] Remove the draft from the `Requires` and `Extends` fields of other drafts,
      and report each one.
- [ ] Print every file changed, open tickets first.
      The rewrite keeps a sentence accurate; it cannot tell that a ticket about
      the draft has lost its subject.
- [ ] Clear the `Promoted to` field of a ticket that names the deleted draft,
      and append a comment to that ticket with the draft's title and its
      permalink.
      The field is read back as an RFD id (`jp rfd draft --from-ticket`), so a
      title there would not parse, and a stale id would resolve to whatever
      draft takes the slot next.
      The ticket keeps its status: removing the draft does not revive the work.
      `jp rfd draft --from-ticket` can then seed a new draft from it.
- [ ] Have `jp rfd abandon` refuse a draft and name `delete`.
- [ ] Serve `delete` to assistants as a tool, beside `rfd_abandon`.
- [ ] Update RFD 001: the Draft section, the tooling table, and the sentence
      that lets an unpursued draft be abandoned.
      The drafts index (`docs/rfd/drafts/index.md`) says a draft may "be
      abandoned" too.
- [ ] Say "not permanent" where the text says "not published" (see below): RFD
      001's Draft section, `.jp/config/skill/rfd.toml`, and the comment and
      error message of `findStrayDraftRefs` in the site's `rfd-shared.mjs`.
- [ ] Remove D05 with the command.
      D33 cites it on four lines.

## Drafts are published, and not permanent

The site serves every draft, so a draft can be read on the web: `/rfd/drafts/`
lists them, apart from the published RFDs, and each has a page at
`/rfd/drafts/DNN-slug`.
What sets a draft apart is that its address is not permanent.
A published RFD is reached by a short link (`/rfd/101`, `/rfd-101`) that
outlives a reworded title.
A draft gets none, because its id is recycled (`redirects.mjs` in the site).

RFD 001 still says the site build excludes `drafts/`, and gives that as the
reason a published RFD may not cite a draft.
The reason that holds is permanence: a draft can be removed, and its id reused.

Removing a draft therefore removes its page, and its address answers "not found"
from then on.
That is the contract, and `delete` leaves no stub behind: a stub would give the
draft a permanent address.

## Linking to the removed draft

A rewritten citation can link to the draft as it last existed, so a sentence
such as "that draft rejects X" stays checkable.

- **Now: a commit permalink**, the form wiki Snapshot pages cite source by ([RFD
  127]): the draft's file at the most recent default-branch commit that holds
  it, under `plugins.command.vite.options.repository`.
  `jp wiki pin` resolves such a commit already, and has the rule that it is on
  the default branch, since a squash merge drops a branch's own commits.
- **Later: the site itself.** [RFD 122] names versioned documentation per
  release as a possibility.
  The site renders drafts already, so a versioned one can serve the removed page
  under the version that still had it, with a notice that later versions do not.
  A version per release does not hold a draft that was added and removed between
  two releases, so the commit stays the address.

What it needs:

- **Permalinks are left alone by the id scan and by promotion.** A permalink to
  a draft file has the draft's id in its path (`…/drafts/DNN-slug.md`).
  Today the scan for cited ids reads that as a citation, and promoting a later
  draft in the same slot would rewrite it.
  The path also carries the slug, which is why the site gives drafts no short
  link: with the slug, a stale address is visibly stale.
  A path names a draft only when id and slug both match.
- **A draft that never reached the default branch** has no permalink, and gets
  its title alone.

The links belong in the first version: a citation rewritten to a bare title has
no id left for a later version to find.

## Open questions

- How a citation in a ticket's title is rewritten.
  A title is capped at 60 characters, and T-0n0pjkk names a draft in its.
- Whether `delete` asks for confirmation when an open ticket cites the draft.

[RFD 122]: ../rfd/122-release-pipeline.md
[RFD 127]: ../rfd/127-in-repo-project-wiki.md
