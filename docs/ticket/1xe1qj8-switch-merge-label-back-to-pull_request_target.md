# Switch merge-label back to pull_request_target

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

As a stopgap, `.github/workflows/merge-label.yml` runs on `pull_request`.
This has two drawbacks:

- Fork PRs receive a read-only token, so the job cannot post the
  `merge-when-green` status and fails.
- GitHub runs the workflow file from the PR branch, so a PR can modify the
  workflow that checks it.

`.github/workflows/link-mentions.yml` still uses `pull_request_target` and
remains blocked on PRs until the policy below is active.
Its `issues` trigger is unaffected.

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
7. Add the **Restrict events** protection and allow only `pull_request_target`
   and `issues`.
8. Leave **Restrict actors** and **Require lockfile** off.
9. Save the policy.

### Verify the policy

Edit any open PR description and confirm a `link mentions` run starts under
<https://github.com/dcdpr/jp/actions/workflows/link-mentions.yml> instead of
ending in `startup_failure`.

## Code change (after the policy is active)

- [ ] Change `on: pull_request` back to `on: pull_request_target` in
      `.github/workflows/merge-label.yml`, and remove the comment explaining the
      stopgap.
- [ ] After the change merges to `main`, remove and re-add the
      `merge-when-green` label on an open PR, and confirm a `merge-label` run
      starts under
      <https://github.com/dcdpr/jp/actions/workflows/merge-label.yml> and posts
      the `merge-when-green` status (GitHub reads `pull_request_target`
      workflows from the base branch, so this cannot be verified before merge).
- [ ] Confirm a `link mentions` run starts on a PR.

[Default policy for `pull_request_target`]: https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target#default-policy-for-pull_request_target
[Governing execution of GitHub Actions workflows]: https://docs.github.com/en/actions/how-tos/administer/control-workflow-execution
[REST API endpoints for GitHub Actions policies]: https://docs.github.com/en/rest/actions/policies#create-a-repository-actions-policy
