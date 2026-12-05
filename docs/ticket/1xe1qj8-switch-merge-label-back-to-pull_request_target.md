# Switch merge-label back to pull_request_target

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: domain=tooling
- **Label**: type=task

Since December 2, 2026, GitHub enforces a default Actions policy that blocks
`pull_request_target` on public repositories without an Actions event policy of
their own.
Every `pull_request_target` run of `merge-label` and `link mentions` since then
ended in `startup_failure` with this annotation:

> GitHub restricts `pull_request_target` on public repositories by default.
> To allow the event trigger, configure an Actions policy.

See [Default policy for `pull_request_target`].

As a stopgap, `.github/workflows/merge-label.yml` runs on `pull_request`.
That has two costs:

- Fork PRs receive a read-only token, so the job cannot post the
  `merge-when-green` status and fails.
- GitHub runs the workflow file from the PR branch, so a PR can modify the
  workflow that checks it.

`.github/workflows/link-mentions.yml` still uses `pull_request_target` and stays
blocked on PRs until the policy below exists.
Its `issues` trigger is unaffected.

Both workflows are safe under `pull_request_target`: neither checks out or runs
code from the PR.
`merge-label` reads labels through the API and posts a commit status.
`link mentions` checks out its scripts from the default branch only.

## Repository owner: allow `pull_request_target` for these two workflows

This step requires admin access to `dcdpr/jp`.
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

Include `issues` in `allowed_events` because `link-mentions.yml` also triggers
on `issues`, which the allowlist would otherwise block.

A `201 Created` response confirms the policy was created.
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
   Evaluate mode requires GitHub Enterprise.
6. **Target:** restrict the policy to these two workflow paths:
   - `.github/workflows/merge-label.yml`
   - `.github/workflows/link-mentions.yml`
7. Add the **Restrict events** protection, and allow exactly
   `pull_request_target` and `issues`.
8. Leave **Restrict actors** and **Require lockfile** off.
9. Save the policy.

### Verify

Edit any open PR description and confirm a `link mentions` run starts under
<https://github.com/dcdpr/jp/actions/workflows/link-mentions.yml> instead of
ending in `startup_failure`.

Once the code change below merges to `main`, also test `merge-label`: remove and
re-add the `merge-when-green` label on an open PR and confirm the run under
<https://github.com/dcdpr/jp/actions/workflows/merge-label.yml> starts.

## Code change, once the policy exists

- [ ] Change `on: pull_request` back to `on: pull_request_target` in
      `.github/workflows/merge-label.yml`, and remove the comment explaining the
      stopgap.
- [ ] After the change merges to `main`, confirm a `merge-label` run on a PR
      starts under `pull_request_target` and posts `merge-when-green` (GitHub
      reads `pull_request_target` workflows from the base branch, so the change
      cannot be verified before merge).
- [ ] Confirm a `link mentions` run on a PR starts.

[Default policy for `pull_request_target`]: https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target#default-policy-for-pull_request_target
[Governing execution of GitHub Actions workflows]: https://docs.github.com/en/actions/how-tos/administer/control-workflow-execution
[REST API endpoints for GitHub Actions policies]: https://docs.github.com/en/rest/actions/policies#create-a-repository-actions-policy
