# Switch PR workflows back to pull_request_target

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: domain=tooling
- **Label**: type=task

Since December 2, 2026, GitHub enforces a default Actions policy that blocks
`pull_request_target` on public repositories unless the repository defines its
own Actions event policy.
Every `pull_request_target` run of `merge-label` and `link mentions` since then
ended in `startup_failure` with this annotation:

> GitHub restricts `pull_request_target` on public repositories by default.
> To allow the event trigger, configure an Actions policy.

See [Default policy for `pull_request_target`].

As a stopgap, both workflows reach PRs through `workflow_run` instead:

- `.github/workflows/merge-label.yml` runs on `pull_request` and does nothing
  itself.
  Its completion starts `.github/workflows/merge-label-report.yml`, which posts
  the `merge-when-green` status.
- `.github/workflows/link-mentions-trigger.yml` runs on `pull_request` and does
  nothing itself.
  Its completion starts `.github/workflows/link-mentions.yml`, which links the
  PR description.
  Issue events still start `link-mentions.yml` directly.

A `workflow_run` run gets a write token even for fork PRs, and GitHub runs its
workflow file from the default branch.
The relay has these drawbacks:

- GitHub holds `pull_request` runs on a first-time contributor's fork PR until a
  maintainer approves them, so `merge-label-report.yml` does not run until then.
  `link mentions` is unaffected: it only links descriptions written by owners,
  members, and collaborators, whose runs never wait for approval.
- GitHub skips `pull_request` runs while a PR has a merge conflict.
  A label change made during the conflict takes effect on the next push to the
  PR head.
  If the conflict goes away without one, for example because the base branch
  reverted the conflicting change, remove and re-add the label to refresh
  `merge-when-green`.
  For `link mentions`, a `schedule` trigger runs a `sweep` job every ten minutes
  that links the descriptions of all open PRs, so a conflicting PR is linked
  within about ten minutes, or longer when GitHub delays scheduled runs.
- Each PR event starts two runs instead of one, so the status and the links
  arrive later.

Both workflows are safe under `pull_request_target`: neither checks out or runs
code from the PR.
`merge-label` reads labels through the API and posts a commit status.
`link mentions` checks out its scripts from the default branch only.

## Repository owner: allow `pull_request_target` for these two workflows

This step requires admin access to `dcdpr/jp`.
Use either the API or the web UI, not both.

The policy must target **only** these two workflow files.
An event rule is an allowlist: a policy targeting all workflows that allows only
`pull_request_target` and `issues` would block `push`, `pull_request`, and every
other event across CI.

### Option A: API

Run this with a `gh` account that has admin access to `dcdpr/jp`:

```sh
gh api --method POST repos/dcdpr/jp/actions/policies \
  -H "Accept: application/vnd.github+json" \
  -H "X-GitHub-Api-Version: 2026-03-10" \
  --input - <<'EOF'
{
  "name": "Allow pull_request_target for label and mention workflows",
  "enforcement": "active",
  "conditions": {
    "workflow_path": {
      "include": [
        ".github/workflows/merge-label.yml",
        ".github/workflows/link-mentions.yml"
      ],
      "exclude": []
    }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": {
        "allowed_events": [
          "pull_request_target",
          "issues",
          "pull_request",
          "workflow_run",
          "schedule"
        ]
      }
    }
  ]
}
EOF
```

Include `issues` in `allowed_events` because `link-mentions.yml` also triggers
on `issues`, which the allowlist would otherwise block.
Include `pull_request`, `workflow_run`, and `schedule` because the stopgap
versions of the two files trigger on them until the code change below merges;
without them, the policy stops both workflows in the meantime.

A `201 Created` response confirms the policy was created.
To list the repository's Actions policies:

```sh
gh api repos/dcdpr/jp/actions/policies -H "X-GitHub-Api-Version: 2026-03-10"
```

Reference: [REST API endpoints for GitHub Actions policies].

### Option B: web UI

The steps below follow [Governing execution of GitHub Actions workflows].
That page omits the exact button and field labels, so the labels below are
approximate.

1. Open <https://github.com/dcdpr/jp/settings>, or click the **Settings** tab on
   the repository.
2. In the left sidebar, under **Actions**, click **Policies** (separate from
   **General**).
3. Create a new policy.
4. Set **Name** to `Allow pull_request_target for label and mention workflows`.
5. Set **Enforcement status** to **Active** (Evaluate mode requires GitHub
   Enterprise).
6. Set **Target** to restrict the policy to these two workflow paths:
   - `.github/workflows/merge-label.yml`
   - `.github/workflows/link-mentions.yml`
7. Add the **Restrict events** protection and allow only `pull_request_target`,
   `issues`, `pull_request`, `workflow_run`, and `schedule`.
8. Leave **Restrict actors** and **Require lockfile** off.
9. Save the policy.

### Verify the policy

On an open PR without merge conflicts, written by an owner, member, or
collaborator, add an unlinked mention such as `T-1xe1qj8` to the description.
Confirm that within a minute a `link mentions` run triggered by `workflow_run`
logs `…: linked.` under
<https://github.com/dcdpr/jp/actions/workflows/link-mentions.yml>, and the
mention becomes a link.
If a `schedule` run does the rewrite instead, the relay is broken.
GitHub starts no run for an edit to a conflicting PR, and the relay skips the
write for PRs by other authors.
No workflow uses `pull_request_target` until the code change below merges, so
the policy's effect on that event can only be checked afterwards.

## Code change (after the policy is active)

- [ ] Move the status logic from `.github/workflows/merge-label-report.yml` back
      into the `merge-label-gate` job in `.github/workflows/merge-label.yml`,
      change `on: pull_request` to `on: pull_request_target`, and delete
      `merge-label-report.yml`.
- [ ] In `.github/workflows/link-mentions.yml`, replace the `workflow_run`
      trigger with `pull_request_target`, take the PR number and author
      association from the event again, and delete
      `.github/workflows/link-mentions-trigger.yml`.
- [ ] In `.github/workflows/link-mentions.yml`, remove the `schedule` trigger
      and the `sweep` job: `pull_request_target` runs on PRs with merge
      conflicts.
- [ ] After the change merges to `main`, remove and re-add the
      `merge-when-green` label on an open PR, and confirm a `merge-label` run
      starts under
      <https://github.com/dcdpr/jp/actions/workflows/merge-label.yml> and posts
      the `merge-when-green` status (GitHub reads `pull_request_target`
      workflows from the base branch, so this cannot be verified before merge).
- [ ] On an open PR by an owner, member, or collaborator, add an unlinked
      mention to the description, and confirm a `link mentions` run triggered
      by `pull_request_target` links it.

[Default policy for `pull_request_target`]: https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target#default-policy-for-pull_request_target
[Governing execution of GitHub Actions workflows]: https://docs.github.com/en/actions/how-tos/administer/control-workflow-execution
[REST API endpoints for GitHub Actions policies]: https://docs.github.com/en/rest/actions/policies#create-a-repository-actions-policy
