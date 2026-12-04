# Switch merge-label back to pull_request_target

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: domain=tooling
- **Label**: type=task

Since GitHub started enforcing its default Actions policy on December 2, 2026,
it blocks `pull_request_target` on public repositories that have no Actions
event policy of their own.
Every `merge-label` and `link mentions` run since then ends in
`startup_failure`, with this annotation:

> GitHub restricts `pull_request_target` on public repositories by default.
> To allow the event trigger, configure an Actions policy.

See [Default policy for `pull_request_target`].

As a stopgap, `.github/workflows/merge-label.yml` runs on `pull_request`.
That has two costs:

- Fork PRs get a read-only token, so the `merge-when-green` status can't be
  posted and the job fails.
- GitHub runs the workflow file from the PR branch, so a PR can change the gate
  that judges it.

`.github/workflows/link-mentions.yml` still uses `pull_request_target` and stays
blocked on PRs until the policy below exists.
Its `issues` trigger is unaffected.

Both workflows are safe under `pull_request_target`: neither checks out or runs
code from the PR.
`merge-label` reads labels through the API and posts a commit status.
`link-mentions` checks out its scripts from the default branch only.

## Repository owner: allow `pull_request_target` for these two workflows

This needs admin access to `dcdpr/jp`.
Use either the API or the web UI, not both.

The policy must target **only** these two workflow files.
An event rule is an allowlist: a policy over all workflows that allows only
`pull_request_target` would block `push`, `pull_request`, and every other event
for all of CI.

### Option A: API (exact)

Run this with an admin account.
The `gh` CLI uses your logged-in token:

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
        "allowed_events": ["pull_request_target", "issues"]
      }
    }
  ]
}
EOF
```

`issues` is in the list because `link-mentions.yml` also runs on `issues`, and
an allowlist would block it otherwise.

A `201 Created` response means it worked.
To confirm the policy exists:

```sh
gh api repos/dcdpr/jp/actions/policies -H "X-GitHub-Api-Version: 2026-03-10"
```

Reference: [REST API endpoints for GitHub Actions policies].

### Option B: web UI

The navigation below comes from [Governing execution of GitHub Actions
workflows].
That page doesn't name the button that creates a policy or the exact field
labels, so the labels below are descriptive, not verified.

1. Open <https://github.com/dcdpr/jp/settings>, or click the **Settings** tab on
   the repository.
2. In the left sidebar, under **Actions**, click **Policies**.
   This is a separate page from **General**.
3. Create a new policy.
4. **Name:** `Allow pull_request_target for label and mention workflows`.
5. **Enforcement status:** **Active**.
   Evaluate mode needs GitHub Enterprise.
6. **Target:** limit it to these workflow paths, and no others:
   - `.github/workflows/merge-label.yml`
   - `.github/workflows/link-mentions.yml`
7. Add the **Restrict events** protection, and allow exactly
   `pull_request_target` and `issues`.
8. Leave **Restrict actors** and **Require lockfile** off.
9. Save the policy.

### Verify

On any open PR, remove and re-add the `merge-when-green` label.
The new `merge-label` run under
<https://github.com/dcdpr/jp/actions/workflows/merge-label.yml> should start,
not end in `startup_failure`.
That only proves the policy if this ticket's code change has merged, since the
stopgap `pull_request` trigger isn't blocked.
Before then, check `link-mentions` instead: edit a PR description and confirm
the run under <https://github.com/dcdpr/jp/actions/workflows/link-mentions.yml>
starts.

## Code change, once the policy exists

- [ ] Change `on: pull_request` back to `on: pull_request_target` in
      `.github/workflows/merge-label.yml`, and remove the comment that explains
      the stopgap.
- [ ] Confirm a `merge-label` run on the PR for this change starts and posts
      `merge-when-green`.
      Under `pull_request_target`, GitHub runs the workflow from the base
      branch, so this run only proves it after the change reaches `main`.
- [ ] Confirm a `link mentions` run on a PR starts.

[Default policy for `pull_request_target`]: https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target#default-policy-for-pull_request_target
[Governing execution of GitHub Actions workflows]: https://docs.github.com/en/actions/how-tos/administer/control-workflow-execution
[REST API endpoints for GitHub Actions policies]: https://docs.github.com/en/rest/actions/policies#create-a-repository-actions-policy
