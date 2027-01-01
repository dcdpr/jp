set fallback

# see: <https://github.com/cargo-bins/cargo-quickinstall/releases>
bacon_version        := "3.25.0"
binstall_version     := "1.31.0"
cargo_watch_version  := "8.5.3"
cbindgen_version     := "0.29.4"
deny_version         := "0.20.2"
expand_version       := "1.0.126"
insta_version        := "1.48.0"
jilu_version         := "0.13.2"
llvm_cov_version     := "0.9.2"
nextest_version      := "0.9.143"
rustqual_version     := "1.8.2"
shear_version        := "1.13.4"
tailwindcss_version  := "4.3.5"
vet_version          := "0.10.2"

quiet_flag := if env_var_or_default("CI", "") == "true" { "" } else { "--quiet" }

alias r := run
alias i := install
alias c := check
alias t := test

alias bc := build-changelog
alias co := commit
alias ib := issue-bug
alias if := issue-feat

[private]
default:
    #!/usr/bin/env sh
    set -eu

    if ! which jq >/dev/null; then
        just --list
        exit 0
    fi

    GROUP="main"

    BOLD_YELLOW="\033[1;93m"
    RESET="\033[0;0m"

    echo "Available recipes:"
    echo -e "    ${BOLD_YELLOW}[${GROUP}]${RESET}"
    just --dump --dump-format=json |
        jq '.recipes | to_entries[] | select(.value.attributes | any(try (.group == "main") catch false)) | "\(.key)~# \(.value.doc // "")"' |
        tr -d '"' |
        sed 's/^/    /g' |
        column -t -s "~"

    echo
    echo "Additional recipes are available. To see all, run:"
    echo "    just --list"

# Run the main binary through `cargo run`.
[group('build')]
[group('main')]
[no-cd]
[positional-arguments]
run *ARGS:
    #!/usr/bin/env sh
    set -eu

    cargo run {{quiet_flag}} --package jp_cli -- "$@"

# Serve the web UI from this checkout, rebuilding the plugin first.
#
# Takes the plugin's own flags: `--bind <ADDR>`, `--port <PORT>`.
[group('main')]
[positional-arguments]
serve-web *ARGS: _install-serve-web
    #!/usr/bin/env sh
    set -eu

    # A checkout build never matches the released checksum, and every rebuild
    # changes its digest, so an approval would not survive the next build.
    cargo run {{quiet_flag}} --package jp_cli -- \
        --cfg plugins.command.serve-web.run=allow serve web "$@"

# Serve the web UI, picking up source changes without killing a running turn.
#
# Starts on a broken tree: it waits for a change that compiles rather than
# refusing, so this can be left running across an edit that does not build.
#
# Watching sources and restarting directly — `cargo watch -w crates -s 'just
# serve-web'` — cannot work here: a turn started from the browser runs inside the
# host process this plugin is attached to, so restarting on a file change aborts
# whatever the assistant was in the middle of. Which includes the assistant
# editing these very files.
#
# So the restart waits for the server to say it's idle. Two loops: a watcher
# rebuilds on every change to `crates/` and then stops the server once `/status`
# reports no turn in flight, and the supervisor loop starts it again on the new
# build.
#
# Takes the plugin's own flags: `--bind <ADDR>`, `--port <PORT>`.
#
# `JP_SERVE_WEB_WORKSPACE=<dir>` serves that workspace instead of this checkout,
# so the UI being developed here drives conversations in another worktree. The
# build always comes from here.
#
# Ctrl-C stops both.
[group('main')]
[positional-arguments]
serve-web-watch *ARGS:
    #!/usr/bin/env sh
    set -eu

    # `/status` is polled over loopback regardless of what the server binds, so
    # only the port matters here. Read it back out of the arguments rather than
    # taking it as a recipe parameter, so the flags are passed exactly as written.
    port=3001
    prev=""
    for arg in "$@"; do
        case "$prev" in --port) port="$arg" ;; esac
        case "$arg" in --port=*) port="${arg#--port=}" ;; esac
        prev="$arg"
    done

    # The restart finds the server by its command line, so the port has to be on
    # it. Added only when it is absent, so what was passed is left as written.
    case " $* " in
        *" --port"*) ;;
        *) set -- "$@" --port "$port" ;;
    esac

    # Which workspace the server serves, and therefore which one every
    # conversation started from the browser belongs to. Defaults to this
    # checkout, which is also the only tree that gets built.
    #
    # A stop-gap until the web UI can pick a worktree itself: run the UI you are
    # developing here against a project you are working on elsewhere.
    workspace="${JP_SERVE_WEB_WORKSPACE:-}"
    if [ -n "$workspace" ] && [ ! -d "$workspace/.jp" ]; then
        echo "$workspace is not a JP workspace; run 'jp init' there first." >&2
        exit 1
    fi

    jp="$(cargo metadata --format-version 1 | jq -r .target_directory)/debug/jp"

    # A tree that does not compile is not a reason to refuse to start. The loop
    # below waits for the watcher to report a build that does, which is the state
    # you are in whenever you start this in the middle of an edit.
    if just _install-serve-web && cargo build {{quiet_flag}} --package jp_cli; then
        ready=1
    else
        ready=0
    fi

    # Where the watcher says "I stopped the server on purpose". Keyed by port so
    # two of these can run side by side.
    restart_stamp="${TMPDIR:-/tmp}/jp-serve-web-restart.$port"
    rm -f "$restart_stamp"
    export JP_SERVE_WEB_RESTART_STAMP="$restart_stamp"

    # How the watcher wakes this loop when there is finally something to run.
    # A pipe rather than a stamp file, so waiting costs nothing and needs no
    # polling interval: a read blocks until the watcher writes.
    ready_fifo="${TMPDIR:-/tmp}/jp-serve-web-ready.$port"
    rm -f "$ready_fifo"
    mkfifo "$ready_fifo"
    export JP_SERVE_WEB_READY="$ready_fifo"

    # Mirrors `jp_workspace::user_data_dir`; the watcher reads conversation locks
    # from under it to decide whether stopping the server would interrupt a turn.
    if [ -n "${JP_USER_DATA_DIR:-}" ]; then
        export JP_SERVE_WEB_DATA="$JP_USER_DATA_DIR"
    elif [ -n "${XDG_DATA_HOME:-}" ]; then
        export JP_SERVE_WEB_DATA="$XDG_DATA_HOME/jp"
    elif [ "$(uname -s)" = "Darwin" ]; then
        export JP_SERVE_WEB_DATA="$HOME/Library/Application Support/jp"
    else
        export JP_SERVE_WEB_DATA="$HOME/.local/share/jp"
    fi

    # `--postpone` matters: without it the watcher runs once on startup and stops
    # the server it is about to supervise.
    #
    # Deliberately not `--quiet`: its "[Running ...]" line is the only evidence
    # from the terminal that a source change was noticed at all.
    echo "Watching crates/ for changes; restarts wait for /status on :$port." >&2
    cargo watch --postpone --watch crates --delay 2 \
        --shell "just _restart-serve-web $port" &
    watcher=$!

    # Not INT. Ctrl-C reaches every process in the foreground group, including
    # this one, and trapping it here used to kill the watcher while the loop below
    # carried on — so restarts worked exactly once, until the first Ctrl-C.
    #
    # Ignoring it instead leaves Ctrl-C to `jp`, which owns the interrupt menu.
    # Whether to come back up is decided by the stamp, not by the signal.
    trap 'kill $watcher 2>/dev/null || true; rm -f "$ready_fifo"' EXIT TERM
    trap '' INT

    # Run the built binary rather than `cargo run`, so the process the watcher
    # stops is the server itself and not a cargo wrapper around it.
    #
    # In the foreground, deliberately. Backgrounding it to capture `$!` makes it a
    # background process, and a background process reading the terminal gets EOF —
    # so the interrupt menu appeared, read nothing, and exited. The watcher finds
    # the pid with `pgrep` instead.
    waiting=""
    while true; do
        # Nothing to run: the tree was broken when this started, or when it last
        # rebuilt. Block until the watcher reports a build — a read on an empty
        # pipe sleeps until someone writes, so this costs nothing while it waits.
        #
        # The wakeup is a hint, not a promise: confirm with a build of our own,
        # which is a cached no-op when the watcher has just done the work.
        if [ "$ready" -eq 0 ]; then
            if [ -z "$waiting" ]; then
                echo "The tree does not compile; waiting for a change that fixes it." >&2
                waiting=yes
            fi

            read -r _ < "$ready_fifo" || true

            if just _install-serve-web && cargo build {{quiet_flag}} --package jp_cli; then
                ready=1
                waiting=""
            fi
            continue
        fi

        # `--workspace` and `--cfg` go before the subcommand on purpose: `serve
        # web` is a plugin command, so clap hands everything after it to the
        # plugin verbatim, global flags included.
        #
        # `run=allow` because the plugin is rebuilt from this checkout on every
        # change: its digest never matches the release, and an approval is tied to
        # the digest, so it would be refused after the first rebuild.
        allow="plugins.command.serve-web.run=allow"
        if [ -n "$workspace" ]; then
            "$jp" --workspace "$workspace" --cfg "$allow" -vv serve web "$@" | cat || true
        else
            "$jp" --cfg "$allow" -vv serve web "$@" | cat || true
        fi

        if [ ! -f "$restart_stamp" ]; then
            echo "jp-serve-web exited on its own; stopping." >&2
            exit 0
        fi

        rm -f "$restart_stamp"
        echo "jp-serve-web stopped for a rebuild; starting the current build." >&2
        sleep 1
    done

# Rebuild the web UI and stop the running server once it falls idle.
#
# The supervisor loop in `serve-web-watch` starts it again, so stopping is all
# this has to do. Waits indefinitely while a turn is in flight: a rebuild is never
# worth cutting off an assistant mid-answer.
#
# "In flight" means a conversation lock naming this server's pid. A lock held by
# any other process is somebody else's turn, and stopping this server cannot
# interrupt it, so it is no reason to wait. The plugin's own `/status` is consulted
# too, which covers the moment between a browser submitting and the host taking
# the lock.
[private]
_restart-serve-web PORT:
    #!/usr/bin/env sh
    set -eu

    echo "Source changed; rebuilding." >&2

    # A broken tree must leave the running server alone. Without this the next
    # save after a compile error stops a working server and the supervisor brings
    # up nothing, because there is nothing new to bring up.
    #
    # Tests run before the install, so a plugin that builds but misbehaves is
    # never copied over a working one. They are the only gate on anything the
    # compiler cannot see for itself.
    if ! cargo test {{quiet_flag}} --package jp-serve-web \
        || ! just _install-serve-web \
        || ! cargo build {{quiet_flag}} --package jp_cli; then
        echo "Build or tests failed; leaving the running server alone." >&2
        exit 0
    fi

    # Wake a supervisor that has nothing to run.
    #
    # Opened read-write, which is what keeps this from blocking: a plain write to
    # a pipe waits for a reader, and there usually isn't one — the supervisor only
    # listens while it has no build to run. With no reader the message is dropped,
    # which is the right outcome, because nobody was waiting for it.
    if [ -p "${JP_SERVE_WEB_READY:-}" ]; then
        echo ready 1<>"$JP_SERVE_WEB_READY" || true
    fi

    data="${JP_SERVE_WEB_DATA:-}"

    # The running server, found by its own command line rather than a pidfile:
    # writing one would mean backgrounding it, and a backgrounded server cannot
    # read the terminal, which is where the interrupt menu takes its keys.
    #
    # Scoped to the port so a second supervisor is not caught by it.
    #
    # The subcommand does not follow the binary name directly: the supervisor runs
    # `jp -vv serve web`, and a pattern that assumes otherwise matches nothing and
    # turns the kill below into a silent no-op.
    server_pid() {
        pgrep -f "/jp .*serve web.*--port[= ]{{PORT}}" 2>/dev/null | head -1 || true
    }

    # Does a conversation lock name the server we are about to stop?
    #
    # A pid recorded by a process that has since died counts as free: SIGKILL
    # leaves the lock's metadata behind, and waiting on a dead holder would hold
    # the restart forever.
    holds_a_lock() {
        [ -n "$1" ] || return 1
        kill -0 "$1" 2>/dev/null || return 1
        [ -n "$data" ] || return 1

        for lock in "$data"/workspace/*/locks/*.lock; do
            [ -f "$lock" ] || continue
            if [ "$(jq -r '.pid // empty' "$lock" 2>/dev/null || true)" = "$1" ]; then
                return 0
            fi
        done

        return 1
    }

    # Which conversations the server is holding, as a space-separated list.
    #
    # The lock file is named for its conversation, so the names come from the
    # paths rather than from reading each file twice.
    held_conversations() {
        [ -n "$1" ] || return 0
        [ -n "$data" ] || return 0

        for lock in "$data"/workspace/*/locks/*.lock; do
            [ -f "$lock" ] || continue
            if [ "$(jq -r '.pid // empty' "$lock" 2>/dev/null || true)" = "$1" ]; then
                name="${lock##*/}"
                printf '%s ' "${name%.lock}"
            fi
        done
    }

    # An unreachable server counts as idle: there is nothing to interrupt, and
    # the supervisor loop will pick up the new build on its own.
    #
    # The wait is unbounded on purpose — a rebuild is never worth cutting off an
    # assistant mid-answer — so it has to stay legible, or "waiting correctly" and
    # "wedged" look identical. It says what it is waiting on, and keeps saying so.
    waited=0
    announced=""
    while true; do
        server=$(server_pid)
        reported=$(curl -sf "http://127.0.0.1:{{PORT}}/status" | jq -r '.busy' 2>/dev/null || true)

        if holds_a_lock "$server" || [ "$reported" = "true" ]; then
            # An empty list with the loop still holding means the plugin reported
            # busy while no lock is held — a turn between acquiring the
            # conversation and starting, or a status the plugin has not cleared.
            held=$(held_conversations "$server")
            [ -n "$held" ] || held="no lock held; the plugin reports busy"

            # Once on arrival, then every 30s: often enough to show it is still
            # alive, rarely enough not to bury the build output.
            if [ -z "$announced" ]; then
                echo "Holding the restart for: ${held}" >&2
                echo "Interrupt the turn, or wait — the rebuild is already done." >&2
                announced=yes
            elif [ $((waited % 30)) -eq 0 ]; then
                echo "Still holding after ${waited}s for: ${held}" >&2
            fi

            sleep 2
            waited=$((waited + 2))
            continue
        fi

        break
    done

    echo "Idle; stopping the server so the supervisor starts the new build." >&2
    : > "${JP_SERVE_WEB_RESTART_STAMP:-${TMPDIR:-/tmp}/jp-serve-web-restart.{{PORT}}}"

    # Port-scoped, so a second supervisor on another port is left alone.
    server=$(server_pid)
    if [ -n "$server" ]; then
        kill "$server" 2>/dev/null || true
    fi

# Install the `jp` binary from your local checkout.
[group('build')]
[group('main')]
install $JP_INSTALL="1":
    @just quiet_flag="" _install-jp

# Install every binary this workspace ships, built with the release profile.
#
# Installs `jp`, `jp-tools`, `bookworm`, `comfort`, `grizzly`, `dash`, `qual`,
# and every command plugin under `crates/plugins/command/`. Each binary is
# rebuilt, whether or not an older copy is already installed.
#
# Plugins listed in the registry (`[package.metadata.jp-registry]`) are
# installed into JP's plugin directory; the remaining plugins go to
# `~/.cargo/bin` (see `_install-registry-plugin`).
#
# Omitted: test fixtures (the `*_probe` binaries), `build-registry` (which only
# the registry recipes run), and the macOS app.
[group('build')]
[group('main')]
install-all:
    #!/usr/bin/env sh
    set -eu

    cargo install --locked --path crates/jp_cli
    cargo install --locked --path .config/jp/tools
    cargo install --locked --path crates/contrib/bookworm
    cargo install --locked --path crates/contrib/comfort
    cargo install --locked --path crates/contrib/grizzly
    cargo install --locked --path crates/internal/dash
    cargo install --locked --path crates/internal/qual

    for manifest in crates/plugins/command/*/Cargo.toml; do
        plugin=$(basename "$(dirname "$manifest")")
        if grep -q '^\[package\.metadata\.jp-registry\]' "$manifest"; then
            just quiet_flag="" _install-registry-plugin "$plugin" release
        else
            just quiet_flag="" install-plugin "$plugin" release
        fi
    done

[group('jp')]
issue-bug +ARGS="Please create a bug report for the following:\n\n": _install-jp
    jp query --new --local --tmp=1h --cfg=personas/po --hide-reasoning --edit=true {{ARGS}}

# Create a feature request issue.
[group('jp')]
issue-feat +ARGS="Please create a feature request for the following:\n\n": _install-jp
    jp query --new --local --tmp=1h --cfg=personas/po --hide-reasoning --edit=true {{ARGS}}

# Open a commit message in the editor, using Jean-Pierre.
[group('jp')]
[positional-arguments]
commit *ARGS: _install-jp
    #!/usr/bin/env sh
    set -eu

    msg="Give me a commit message"

    args=$(just _shape-args "$msg" "$@")
    branch=$(git rev-parse --abbrev-ref HEAD)

    jp query --new --local --tmp=1h --title="just commit ($branch)" --cfg=personas/committer $args || exit 1
    git commit --amend

# Merge REF into the current branch and hand any conflicts to jp.
#
# A clean merge just reports and exits. When the merge stops on conflicts,
# prompts where to resolve them (a [p]icked conversation, a [n]ew one, or
# [q]uit) and sends the merge output plus `git status -sb` as the query. The
# conflicted files stay in the working tree; jp edits them in place, and does
# not commit or abort the merge. Exits nonzero, listing what is left, when
# conflicts remain after the query.
#
# Re-running while a merge is already in progress skips the merge itself and
# hands the outstanding conflicts over again, so a resolution that went
# sideways can be retried in another conversation. That merge's source is read
# from MERGE_HEAD, not from REF, so the retry needs no arguments.
#
# Refuses to start when unmerged paths exist without a merge in progress: a
# rebase, cherry-pick, or revert stopped on conflicts is not this recipe's to
# resolve.
#
# A picked conversation keeps its own config; it usually already holds the
# branch's context. A new one gets `personas/dev`, since the workspace default
# has no file-editing tools.
#
# ARGS are forwarded to `jp query` as flags:
#
#   just git-merge main
#   just git-merge origin/main --edit
[group('jp')]
[positional-arguments]
git-merge REF="main" *ARGS: _install-jp _install-tools
    #!/usr/bin/env sh
    set -eu

    ref="$1"
    shift # remove REF from positional params

    if git rev-parse -q --verify MERGE_HEAD >/dev/null 2>&1; then
        # This invocation's REF says nothing about the merge already underway;
        # MERGE_HEAD is the commit actually being merged.
        ref=$(git name-rev --name-only --always MERGE_HEAD)
        merge_block="(a merge with ${ref} was already in progress; no new merge was started)"
        merge_exit=0
        printf '%s\n' "$merge_block" >&2
    elif [ -n "$(git diff --name-only --diff-filter=U)" ]; then
        echo "Unmerged paths exist but no merge is in progress." >&2
        echo "Finish or abort the rebase/cherry-pick/revert that stopped first." >&2
        exit 1
    else
        set +e
        merge_out=$(git merge "$ref" 2>&1)
        merge_exit=$?
        set -e
        printf '%s\n' "$merge_out"
        merge_block=$(printf '$ git merge %s\n%s' "$ref" "$merge_out")
    fi

    # Unmerged paths, not the exit status, decide whether there's work for jp:
    # a merge can also fail for reasons it can't help with (dirty tree, unknown
    # ref), and an in-progress merge may already be fully resolved.
    conflicts=$(git diff --name-only --diff-filter=U)
    if [ -z "$conflicts" ]; then
        exit "$merge_exit"
    fi

    count=$(printf '%s\n' "$conflicts" | wc -l | tr -d ' ')

    if [ -r /dev/tty ] && [ -w /dev/tty ]; then
        printf "\n%s file(s) left conflicted.\n" "$count" > /dev/tty
        printf "  Resolve in a [p]icked conversation / [n]ew conversation / [q]uit: " > /dev/tty
        IFS= read -r ans < /dev/tty
    else
        ans=n
    fi

    branch=$(git rev-parse --abbrev-ref HEAD)
    case "$ans" in
        ""|p|P) jp conversation use '?' ;;
        n|N)    set -- --new --title "merge:${ref}-into-${branch}" --cfg=personas/dev "$@" ;;
        q|Q)    exit 0 ;;
        *)      echo "Unknown choice '$ans'; aborting." >&2; exit 1 ;;
    esac

    preamble="Please resolve the merge conflicts with ${ref}. Read each conflicted file, \
    work out what both sides were after, and write the resolution that keeps both intents. \
    Where the two sides genuinely disagree, stop and tell me instead of picking one. Leave \
    the merge uncommitted and do not run 'git merge --abort'."

    printf '%s\n\n```sh\n%s\n\n$ git status -sb\n%s\n```\n' \
        "$preamble" "$merge_block" "$(git status -sb)" \
        | jp query "$@"

    # `--diff-filter=U` reports index-level unmerged entries, which is exactly
    # what `git commit` refuses on: a file edited but never staged still counts.
    remaining=$(git diff --name-only --diff-filter=U)
    if [ -n "$remaining" ]; then
        printf "\nStill conflicted:\n" >&2
        printf '%s\n' "$remaining" | sed 's/^/  /' >&2
        exit 1
    fi

    printf "\nReview the resolution, then 'git commit' to conclude the merge.\n" >&2

# Open a live terminal dashboard of the repository's worktrees and pull requests.
#
# Lists active worktrees (those with an open Ghostty tab, a running `jp`
# process, or an open pull request) followed by open pull requests without a
# local worktree.
# `Enter` focuses or opens a worktree tab (repeating cycles through multiple
# tabs) or creates a worktree for a pull request. `→`/`Space` expands a row's
# tabs and session conversations, and `→` on a conversation lists `jp` commands
# to run in its tab. `n` creates a worktree on a new branch from `main`, `/`
# filters, `s` sorts, and `a` toggles idle worktrees.
#
# Also drives a merge queue: `m` toggles the queue label on the selected pull
# request, and `p` pauses or resumes the queue. Labeled pull requests (or
# stacks, from the bottom up to the highest labeled pull request) are updated
# with the default branch and merged one entry at a time once all checks pass.
# The queue label and merge method are read from the `dash.queueLabel` and
# `dash.queueMergeMethod` git config keys, defaulting to `merge-when-green` and
# the first method allowed by the repository (`squash`, `merge`, or `rebase`).
[group('github')]
dash:
    @cargo run {{quiet_flag}} --package dash

# Generate changelog for the project.
[group('build')]
build-changelog: (_install "jilu@" + jilu_version)
    @jilu

# Build the static library and C header that the macOS app links against, and
# stage both where the Xcode project expects them.
#
# Universal by default. The app declares no `ARCHS`, so Xcode builds it for
# `ARCHS_STANDARD` — arm64 and x86_64 — and a Release build links both slices.
#
# Xcode runs this from a build phase, so `just` stays the single entry point for
# building the Rust side rather than Xcode growing a competing one.
#
# PROFILE is a cargo profile directory name (`debug`, `release`, ...).
#
# SLICES is `universal` or `host`, and falls back to `JP_FFI_SLICES` and then to
# `universal`. The environment is how CI reaches this: Xcode's build phase runs
# `build-ffi` again, and an argument given to `just build-ffi` does not reach
# that second invocation while an exported variable does.
[group('build')]
build-ffi PROFILE="debug" SLICES="": (_install "cbindgen@" + cbindgen_version)
    #!/usr/bin/env sh
    set -eu

    if ! which jq >/dev/null 2>&1; then
        echo "jq not found. Install it with: brew install jq" >&2
        exit 1
    fi

    # The `dev` profile builds into a `debug` directory, so the profile's name
    # and its output directory disagree for that one case.
    if [ "{{PROFILE}}" = "debug" ]; then
        build_profile="dev"
    else
        build_profile="{{PROFILE}}"
    fi

    # `universal` is the default, and is what a local Xcode build and every
    # Release build get. A host-only library satisfies the machine that produced
    # it and nothing else, so the gap would otherwise stay invisible until
    # somebody cuts a release or runs the UI suite under Rosetta — at which
    # point it is a link error a long way from its cause.
    #
    # `host` is for a build that links one slice and would compile the other for
    # nothing: Xcode's `ONLY_ACTIVE_ARCH` defaults to YES in Debug, so a Debug
    # build on one machine never touches the second. That is every CI run of the
    # test bundles, which is where the saving is worth having and where nothing
    # would have caught a missing slice anyway.
    mode="{{SLICES}}"
    if [ -z "$mode" ]; then
        mode="${JP_FFI_SLICES:-universal}"
    fi

    case "$mode" in
        universal) targets="aarch64-apple-darwin x86_64-apple-darwin" ;;
        host)      targets=$(rustc -vV | sed -n 's/^host: //p') ;;
        *)
            echo "SLICES takes 'universal' or 'host', not '$mode'." >&2
            exit 1
            ;;
    esac

    slices=""
    for target in $targets; do
        rustup target add "$target" >/dev/null

        # Ask cargo which file it wrote rather than reconstructing the path. The
        # target directory is redirectable: sibling git worktrees here share one
        # outside the checkout entirely.
        #
        # `json-render-diagnostics` and not `json`: the latter would send
        # compiler errors down the pipe into `jq` instead of to the terminal.
        #
        # Deliberately not `{{quiet_flag}}`: a staticlib links the whole
        # dependency graph, so a cold build runs long enough that silence reads
        # as a hang. Cargo's status lines go to stderr and the JSON to stdout,
        # so letting them through costs the pipe nothing.
        slice=$(cargo build --package jp_ffi --profile "$build_profile" \
                --target "$target" --message-format=json-render-diagnostics |
            jq -r 'select(.reason == "compiler-artifact" and .target.name == "jp_ffi")
                   | .filenames[] | select(endswith(".a"))' |
            tail -n 1)

        if [ -z "$slice" ] || [ ! -f "$slice" ]; then
            echo "cargo did not produce a jp_ffi static library for $target" >&2
            exit 1
        fi

        slices="$slices $slice"
    done

    # Stage into a fixed, checkout-local directory. Xcode's search paths are
    # static build settings, so they need one location that does not move with
    # the developer's cargo configuration.
    out="apps/macos/.build/{{PROFILE}}"
    mkdir -p "$out/include"

    # A debug staticlib bundles every dependency, so joining the slices is worth
    # skipping when what is staged is already newer than every one of them.
    #
    # The architectures are compared as well as the timestamps, because a `host`
    # run and a `universal` run write the same path from different inputs. On
    # timestamps alone, a universal build following a host build finds both
    # slices older than the thin library already staged, skips the join, and
    # leaves a single-architecture library where one linking both was asked for
    # — which is the failure `universal` exists to prevent, arriving by way of
    # the optimisation meant to be free.
    want=$(printf '%s\n' $targets |
        sed -e 's/^aarch64-.*/arm64/' -e 's/^x86_64-.*/x86_64/' | sort | tr '\n' ' ')
    have=$(lipo -archs "$out/libjp_ffi.a" 2>/dev/null | tr ' ' '\n' | sort | tr '\n' ' ')

    if [ "$want" != "$have" ] || [ -n "$(find $slices -newer "$out/libjp_ffi.a")" ]; then
        lipo -create -output "$out/libjp_ffi.a" $slices
    fi

    cbindgen --config crates/jp_ffi/cbindgen.toml --crate jp_ffi --output "$out/include/jp_ffi.h"

    echo "library: $out/libjp_ffi.a ($(lipo -archs "$out/libjp_ffi.a"))" >&2
    echo "header:  $out/include/jp_ffi.h" >&2

# Build the `jpdrive` accessibility driver that the `debug_app_*` tools shell out
# to.
#
# A standalone SwiftPM package rather than a target in the app's Xcode project,
# so the binary lands at a predictable path with no derived-data lookup.
[group('build')]
[macos]
build-drive CONFIG="release":
    #!/usr/bin/env sh
    set -eu

    swift build --package-path apps/macos/Tools/jpdrive -c {{CONFIG}}

    bin=$(swift build --package-path apps/macos/Tools/jpdrive -c {{CONFIG}} --show-bin-path)
    echo "binary: $bin/jpdrive" >&2

# Run the `jpdrive` test suite.
#
# Covers the driver's traversal against a fake accessibility tree, so it needs no
# running app and no accessibility grant.
#
# The runner narrates every test twice, once as it starts and once as it passes,
# which for this suite is some three hundred lines around the handful worth
# reading — and it interleaves them, so a failure lands in the middle of the
# successes rather than at the end. Only the issues and the closing count are
# kept.
#
# Pass `--verbose` for the whole thing, which is what to do when a test is
# hanging rather than failing and the question is which one it stopped at.
[group('test')]
[macos]
test-drive *ARGS:
    #!/usr/bin/env sh
    set -u

    case " {{ARGS}} " in
        *" --verbose "*|*" -v "*)
            exec swift test --package-path apps/macos/Tools/jpdrive {{ARGS}}
            ;;
    esac

    log=$(mktemp)
    trap 'rm -f "$log"' EXIT

    swift test --package-path apps/macos/Tools/jpdrive {{ARGS}} >"$log" 2>&1
    status=$?

    # No closing count means it never got as far as running the tests: a compile
    # error, a missing package, a runner that died. Whatever it said is all there
    # is, so none of it is thrown away.
    #
    # Matched on the words rather than on the glyph the runner prefixes them
    # with. Those are private-use symbols, and one mistranscribed byte would
    # silently swallow every failure.
    if grep -q 'Test run with' "$log"; then
        grep -e 'recorded an issue' -e 'failed after' -e 'Test run with' "$log" || true
    else
        cat "$log"
    fi

    exit $status

# Report whether this process may read another app's accessibility tree.
#
# Run under the terminal, under `just`, and under `serve-tools` to find out
# whether a TCC grant given to the terminal reaches a tool it started. See
# `apps/macos/Tools/jpdrive/README.md`.
#
# PID is the target application's process id, e.g. `$(pgrep -f JP.app)`.
[group('debug')]
[macos]
drive-doctor PID="": build-drive
    #!/usr/bin/env sh
    set -eu

    bin=$(swift build --package-path apps/macos/Tools/jpdrive -c release --show-bin-path)

    if [ -n "{{PID}}" ]; then
        "$bin/jpdrive" doctor --pid "{{PID}}"
    else
        "$bin/jpdrive" doctor
    fi

# Generate the macOS app's Xcode project from `apps/macos/project.yml`.
#
# The project file is generated rather than committed, so `project.yml` stays the
# reviewable source of truth for targets, build settings, and the Rust build
# phase.
[group('build')]
[macos]
gen-app:
    #!/usr/bin/env sh
    set -eu

    if ! which xcodegen >/dev/null 2>&1; then
        echo "xcodegen not found. Install it with: brew install xcodegen" >&2
        exit 1
    fi

    xcodegen generate --spec apps/macos/project.yml --project apps/macos

# Build the macOS app.
#
# The library and its header are built first, not left to the project's own build
# phase: Xcode scans the bridging header while planning the build, before any
# script phase runs.
[group('build')]
[macos]
build-app CONFIG="Debug": gen-app
    #!/usr/bin/env sh
    set -eu

    if [ "{{CONFIG}}" = "Release" ]; then
        just build-ffi release
    else
        just build-ffi debug
    fi

    xcodebuild build -project apps/macos/JP.xcodeproj -scheme JP \
        -configuration {{CONFIG}} -destination platform=macOS -quiet

# Build and launch the macOS app, with its output attached to this terminal.
#
# WORKSPACE is the workspace to open, defaulting to this checkout. The app has a
# File ▸ Open Workspace menu item too; this just saves a step.
#
# Runs in the foreground so `tracing` output and crashes are visible, and Ctrl-C
# quits. Use `open` on the printed bundle path instead to launch it detached.
[group('build')]
[macos]
run-app WORKSPACE=justfile_directory(): build-app
    #!/usr/bin/env sh
    set -eu

    if ! which jq >/dev/null 2>&1; then
        echo "jq not found. Install it with: brew install jq" >&2
        exit 1
    fi

    # Ask Xcode where it put the bundle. The derived data directory is keyed by a
    # hash of the project path, so there is no path to hardcode.
    app=$(xcodebuild -project apps/macos/JP.xcodeproj -scheme JP -configuration Debug \
            -showBuildSettings -json |
        jq -r 'first(.[] | select(.target == "JP") | .buildSettings) |
               "\(.BUILT_PRODUCTS_DIR)/\(.FULL_PRODUCT_NAME)"')

    if [ ! -d "$app" ]; then
        echo "Could not locate the built app (looked for '$app')" >&2
        exit 1
    fi

    echo "bundle:    $app" >&2
    echo "workspace: {{WORKSPACE}}" >&2

    JP_WORKSPACE="{{WORKSPACE}}" "$app/Contents/MacOS/JP"

# Build and launch the macOS app through LaunchServices, detached.
#
# `run-app` execs the binary inside the bundle directly, which is convenient for
# watching output but is not how macOS launches an app. Some AppKit behaviour
# depends on the app being launched and registered normally, so this is the one to
# reach for when the app misbehaves in ways the code does not explain.
#
# Output goes to the system log rather than this terminal, and the workspace comes
# from the recents list rather than an environment variable.
[group('build')]
[macos]
open-app: build-app
    #!/usr/bin/env sh
    set -eu

    if ! which jq >/dev/null 2>&1; then
        echo "jq not found. Install it with: brew install jq" >&2
        exit 1
    fi

    app=$(xcodebuild -project apps/macos/JP.xcodeproj -scheme JP -configuration Debug \
            -showBuildSettings -json |
        jq -r 'first(.[] | select(.target == "JP") | .buildSettings) |
               "\(.BUILT_PRODUCTS_DIR)/\(.FULL_PRODUCT_NAME)"')

    if [ ! -d "$app" ]; then
        echo "Could not locate the built app (looked for '$app')" >&2
        exit 1
    fi

    echo "bundle: $app" >&2
    open "$app"

# Run the macOS app's unit tests.
#
# The UI tests are excluded: they launch the app and drive it through the screen,
# so they cannot run alongside anything else using the machine. `test-app-ui`
# runs those.
[group('test')]
[macos]
test-app FILTER="": gen-app (build-ffi "debug")
    @just _xctest JPTests "" {{quote(FILTER)}}

# Run the macOS app's UI tests, or the ones FILTER names.
#
# Takes over the screen for the length of the run.
#
#     just test-app-ui
#     just test-app-ui UISuite/PointerCursorTests
#     just test-app-ui 'UISuite/PointerCursorTests/showsResizeCursorOverTheDivider()'
#
# A single test needs its parentheses, and quoting to keep the shell off them.
#
# With no filter this is the CI job: every test runs even after one fails, which
# is what a run nobody is watching should do. Naming a test drops that, so an
# iterating run stops at the first failure.
[group('test')]
[macos]
test-app-ui FILTER="": gen-app (build-ffi "debug")
    #!/usr/bin/env sh
    set -eu

    # CI only for the unattended whole-suite run, where finishing and reporting
    # everything beats stopping early. A named run is someone iterating, and they
    # want the first failure.
    if [ -n "{{FILTER}}" ]; then
        just _xctest JPUITests "" {{quote(FILTER)}}
    else
        just _xctest JPUITests 1 ""
    fi

# Run one of the app's test bundles, reporting what failed.
#
# `-quiet` keeps a passing run to a couple of lines, and also suppresses the
# failure summary — a failing run prints `** TEST FAILED **` and nothing else,
# which is not something anyone can act on. The result bundle is what makes the
# failure readable, so it is always written and read back when the run fails.
#
# It is written inside the checkout rather than left in derived data, so a
# failing run leaves its evidence where a reader or a CI artifact step can reach
# it without deriving a container path.
#
# FILTER narrows the run to `Suite`, `Suite/test()`, or a nested
# `Outer/Inner/test()`. The names are the *type* names, not the display names a
# `@Suite("...")` or `@Test("...")` gives them; a nested suite needs its whole
# path, and a single test needs its parentheses.
#
# A filter matching nothing is reported rather than passing quietly — which is
# what it does on its own, since a run that tested nothing still exits zero.
[private]
[macos]
_xctest BUNDLE CI FILTER="":
    #!/usr/bin/env sh
    set -eu

    target="{{BUNDLE}}"
    if [ -n "{{FILTER}}" ]; then
        target="{{BUNDLE}}/{{FILTER}}"
    fi

    result="apps/macos/.build/{{BUNDLE}}.xcresult"
    rm -rf "$result"

    # Exported only when asked for, never as an empty string: the tests ask
    # whether `CI` is set, not what it says, so `CI=""` would read as CI.
    if [ -n "{{CI}}" ]; then
        export CI="{{CI}}"
    fi

    if xcodebuild test \
        -project apps/macos/JP.xcodeproj -scheme JP \
        -destination platform=macOS -only-testing:"$target" \
        -resultBundlePath "$result" -quiet
    then
        # `xcodebuild` exits zero when a filter matches nothing, so a run that
        # tested nothing looks exactly like one that passed. Read the count out of
        # the summary rather than grepping its prose, which is how the first
        # version of this check missed exactly the case it was written for.
        ran=$(xcrun xcresulttool get test-results summary --path "$result" 2>/dev/null |
            jq -r '.totalTestCount // 0')

        if [ "$ran" -eq 0 ]; then
            echo "No test matched '$target'." >&2
            echo >&2
            echo "Names are type names, not the display names in @Suite(\"...\") or" >&2
            echo "@Test(\"...\"). A nested suite needs its full path, and a single" >&2
            echo "test needs its parentheses:" >&2
            echo >&2
            echo "    UISuite/PointerCursorTests" >&2
            echo "    UISuite/PointerCursorTests/showsResizeCursorOverTheDivider()" >&2
            exit 1
        fi

        exit 0
    fi

    echo >&2
    echo "--- $target failures ---------------------------------------------" >&2
    xcrun xcresulttool get test-results summary --path "$result" >&2 || true
    echo >&2
    echo "Full results: $result" >&2

    exit 1

# Format the macOS app's Swift sources.
[group('fmt')]
[macos]
fmt-app:
    swift format --in-place --recursive --parallel \
        apps/macos/Sources apps/macos/Tests apps/macos/UITests \
        apps/macos/Tools/jpdrive/Sources apps/macos/Tools/jpdrive/Tests

# Check Swift formatting and lints without rewriting anything.
[group('check')]
[macos]
lint-app:
    swift format lint --strict --recursive --parallel \
        apps/macos/Sources apps/macos/Tests apps/macos/UITests \
        apps/macos/Tools/jpdrive/Sources apps/macos/Tools/jpdrive/Tests

[group('profile')]
[positional-arguments]
profile-heap *ARGS:
    #!/usr/bin/env sh
    set -eu

    cargo run --profile profiling --features dhat -- "$@"

# Ask JP to create a new RFD based on the current conversation context.
[group('jp')]
[positional-arguments]
rfd-this *ARGS: _install-jp
    #!/usr/bin/env sh
    set -eu

    msg="I gave you the RFD skill, use it to codify all that we just discussed and concluded in a feature request RFD."

    args=$(just _shape-args "$msg" "$@")

    jp query --cfg=skill/rfd $args

# Open a commit message in the editor, using Jean-Pierre.
[group('jp')]
[positional-arguments]
commit-this *ARGS: _install-jp
    #!/usr/bin/env sh
    set -eu

    msg="I gave you the commit skill, use it to stage and commit all relevant changes part of our conversation."

    args=$(just _shape-args "$msg" "$@")

    jp query --cfg=skill/git-reading --cfg=skill/git-commit $args

# Stage the changes of the current conversation for one commit, without
# committing them, using Jean-Pierre.
[group('jp')]
[positional-arguments]
stage-this *ARGS: _install-jp
    #!/usr/bin/env sh
    set -eu

    msg="I gave you the commit skill without the commit tool. Use it to stage the relevant \
    changes from our conversation as one commit, then summarize what you staged and why."

    args=$(just _shape-args "$msg" "$@")

    jp query --cfg=skill/git-reading --cfg=skill/git-commit \
        --cfg=conversation.tools.git_commit.enable=false $args

# Evaluate and refactor prose in an RFD, pull request, branch, or file.
#
# When a matching `prose:*` conversation already exists, prompts whether to
# continue (for a second pass using the cached context), archive-and-start-fresh,
# or quit.
#
# Examples:
#   just prose                     # audit prose touched in the working tree or current branch
#   just prose branch              # same as above
#   just prose rfd 150             # evaluate and refactor prose and structure in RFD 150
#   just prose pr 1234             # audit prose in PR #1234, including title and description
#   just prose docs/wiki/foo.md    # evaluate and refactor prose in a specific file or directory
#
# Extra flags or notes are forwarded to `jp query` and override defaults
# (e.g. `just prose pr 1234 -r xhigh`, `just prose branch -- check foo.rs extra carefully`).
[group('jp')]
[positional-arguments]
prose *ARGS: _install-jp _install-tools
    #!/usr/bin/env sh
    set -eu

    target="${1:-branch}"
    attach_target=""
    checkout_note=""
    effort="medium"

    case "$target" in
        rfd)
            if [ $# -lt 2 ]; then
                echo "Usage: just prose rfd <ID> [jp query args...]" >&2
                exit 1
            fi
            just _install-rfd
            info=$(jp -F json rfd show "$2") || exit 1
            shift 2
            id=$(echo "$info" | jq -r '.num')
            attach_target=$(echo "$info" | jq -r '.file')
            title="prose:rfd:$id"
            effort="medium"
            new_msg="Evaluate and refactor RFD $id. Tighten both sentence-level prose and document \
            structure: cut cross-section repetition, convert standalone bolded topic-sentence \
            paragraphs or multi-sentence bullet walls to subheadings, and trim implementation-spec \
            trivia while preserving every technical decision and contract."
            continue_msg="Make another pass over RFD $id. Check the current file on disk for \
            anything missed in the previous pass, and leave already-clean prose untouched."
            ;;
        pr)
            if [ $# -lt 2 ]; then
                echo "Usage: just prose pr <NNN> [jp query args...]" >&2
                exit 1
            fi
            num="${2#\#}"
            case "$num" in
                ''|*[!0-9]*)
                    echo "Invalid PR number '$2'. Pass a positive integer." >&2
                    exit 1 ;;
            esac
            shift 2
            title="prose:pr:$num"
            attach_target="gh:pull/$num/diff"
            effort="high"
            new_msg="Evaluate and fix all prose added or updated in pull request #$num (product \
            prose, identifiers, comments, docs, and the PR title and description) without \
            changing program logic."
            continue_msg="Make another pass over the prose touched in pull request #$num. The \
            attached diff is from the first turn, and its header names the head commit it was \
            taken at. List commits added since then with git_log when the working tree is at the \
            PR head, or with github_pr_commits otherwise. Read the current contents of every \
            changed file instead of relying on the attached diff or git_diff, verify the PR title \
            and description, and leave already-clean prose untouched."
            ;;
        branch|-*)
            if [ "$target" = "branch" ] && [ $# -ge 1 ]; then
                shift
            fi
            branch=$(git rev-parse --abbrev-ref HEAD)
            title="prose:branch:$branch"
            changed_count=$( { git diff --name-only main...HEAD 2>/dev/null; git status --porcelain 2>/dev/null | awk '{print $NF}'; } | sort -u | wc -l | tr -d ' ' )
            if [ "${changed_count:-0}" -gt 3 ]; then
                effort="high"
            else
                effort="medium"
            fi
            new_msg="Evaluate and fix all prose added or updated in the working tree or current \
            branch relative to main (product prose, identifiers, comments, and docs) without \
            changing program logic."
            continue_msg="Make another pass over the prose touched in the working tree or current \
            branch relative to main. Check every changed file to make sure nothing was missed, \
            and leave already-clean prose untouched."
            ;;
        *)
            path="$1"
            shift
            title="prose:path:$path"
            if [ -f "$path" ]; then
                attach_target="$path"
                effort="medium"
            elif [ -d "$path" ]; then
                effort="high"
            fi
            new_msg="Evaluate and refactor the prose in $path. Tighten both sentence-level prose \
            and document structure while preserving technical accuracy and all decisions."
            continue_msg="Make another pass over the prose in $path. Check the current files on \
            disk for anything missed in the previous pass, and leave already-clean prose untouched."
            ;;
    esac

    existing=""
    out=$(just _resolve-conversation "$title")
    case "$out" in
        "CONTINUE "*) existing="${out#CONTINUE }" ;;
        "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }" ;;
        NEW)          ;;
        QUIT)         exit 0 ;;
        *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
    esac

    if [ "$target" = "pr" ]; then
        state=$(just _pr-checkout-state "$num")
        case "$state" in
            "LOCAL "*) checkout_note="\n\nThe working tree is checked out at this PR's head \
            (${state#LOCAL }) and clean. Prefer the local fs_* and git_* tools over github_* \
            for reading full files." ;;
            "DIRTY "*) checkout_note="\n\nThe working tree is checked out at this PR's head \
            (${state#DIRTY }) with uncommitted local modifications. Call git_status to see \
            which files differ locally." ;;
            *) checkout_note="\n\nLocal HEAD does not match the remote PR head (it may be ahead \
            with unpushed commits or checked out on another branch). Check git_status and git_log \
            before editing local files, and use github_pr_commits if the remote PR moved ahead." ;;
        esac
    fi

    if [ -n "$existing" ]; then
        printf "Continuing prose pass '%s' (%s)\n\n" "$title" "$existing" >&2
        args=$(just _shape-args "$continue_msg" "$@")
        args="${args}${checkout_note}"
        jp query --id "$existing" --cfg=personas/prose \
            --cfg "assistant.model.parameters.reasoning.effort=$effort" \
            $args
    else
        args=$(just _shape-args "$new_msg" "$@")
        args="${args}${checkout_note}"
        if [ -n "$attach_target" ]; then
            jp query --new --title "$title" --cfg=personas/prose \
                --cfg "assistant.model.parameters.reasoning.effort=$effort" \
                --attach "$attach_target" \
                $args
        else
            jp query --new --title "$title" --cfg=personas/prose \
                --cfg "assistant.model.parameters.reasoning.effort=$effort" \
                $args
        fi
    fi

# Review a GitHub pull request, adding inline comments to a pending review.
#
# Each comment is added one at a time, without prompting, to the pending
# review of the authenticated user (via `JP_GITHUB_TOKEN` or `GITHUB_TOKEN`).
# The pending review is never submitted. It stays visible only to that user,
# and `just pr-triage` reads the comments back from it.
#
# A new `pr-review:NNN` conversation starts with `personas/pr-reviewer`. A
# continued conversation keeps its own model and display settings and applies
# only `skill/pr-review`.
[group('jp')]
[positional-arguments]
pr-review NNN *ARGS: _install-jp _install-tools
    #!/usr/bin/env sh
    set -eu

    case "{{NNN}}" in
        ''|*[!0-9]*)
            echo "Invalid PR number '{{NNN}}'. Pass a positive integer." >&2
            exit 1 ;;
    esac

    shift # remove NNN from positional params
    msg="Review GitHub pull request #{{NNN}} in dcdpr/jp. Follow your review \
    workflow: enumerate the PR, read every changed file's diff, cross-reference \
    where useful, then call github_pr_review_add_comment with pull_number=\
    {{NNN}} once for EACH finding. After all comments are queued, write a \
    final markdown overview summarizing your review (counts per category, \
    overall take, mergeability)."

    args=$(just _shape-args "$msg" "$@")

    # Tell the reviewer whether the working tree holds this PR's code, so it
    # prefers the local fs_*/git_* tools over the slower github_* ones.
    state=$(just _pr-checkout-state {{NNN}})
    case "$state" in
        "LOCAL "*) args="$args\n\nThe working tree is checked out at this PR's head \
        (${state#LOCAL }) and clean. Prefer the local fs_* and git_* tools over github_* for \
        reading files and history; they are faster and complete." ;;
        "DIRTY "*) args="$args\n\nThe working tree is checked out at this PR's head \
        (${state#DIRTY }) but has uncommitted local modifications. You may use the local fs_* \
        and git_* tools; first call git_status to see which files differ (including untracked), \
        then confirm none of those changes affect what you're reviewing before trusting a local \
        read." ;;
    esac

    title="pr-review:{{NNN}}"

    existing=""
    out=$(just _resolve-conversation "$title")
    case "$out" in
        "CONTINUE "*) existing="${out#CONTINUE }" ;;
        "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }" ;;
        NEW)          ;;
        QUIT)         exit 0 ;;
        *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
    esac

    if [ -n "$existing" ]; then
        printf "Resuming review on PR #{{NNN}} (%s)\n\n" "$existing" >&2
        jp query --id "$existing" --cfg=skill/pr-review \
            --attach "gh:pull/{{NNN}}/diff" \
            --attach "gh:pull/{{NNN}}/reviews?include_outdated=true" \
            $args
    else
        printf "Reviewing PR #{{NNN}}\n\n" >&2
        jp query --new --title "$title" --cfg=personas/pr-reviewer \
            --attach "gh:pull/{{NNN}}/diff" \
            --attach "gh:pull/{{NNN}}/reviews?include_outdated=true" \
            $args
    fi
    printf "\nReview comments are on your pending review: https://github.com/dcdpr/jp/pull/{{NNN}}/files\n" >&2

# Triage a GitHub pull request's reviews. Reads the PR's diff and every
# review/comment from the attached `gh:pull/N/reviews` resource, then
# produces a per-item verdict (accept / amend / dismiss / defer) with
# reasoning grounded in the code.
#
# The triager does not edit code in this turn. To act on the verdicts,
# follow up in the same conversation with a dev persona, e.g.
# `jp q --id <id> --cfg=personas/dev "implement the proposed changes"`.
#
# When a `pr-triage:NNN` conversation already exists, prompts whether to
# continue, archive-and-start-fresh, or quit. Resuming preserves the
# triager's codebase context across review cycles; starting fresh is
# useful when the conversation has gone off the rails.
#
# A new conversation starts with `personas/pr-triager`. A picked or continued
# conversation keeps its own model and display settings and applies only
# `skill/pr-triage` (the triage instructions, knowledge, and skills).
[group('jp')]
[positional-arguments]
pr-triage NNN *ARGS: _install-jp _install-tools
    #!/usr/bin/env sh
    set -eu

    case "{{NNN}}" in
        ''|*[!0-9]*)
            echo "Invalid PR number '{{NNN}}'. Pass a positive integer." >&2
            exit 1 ;;
    esac

    shift # remove NNN from positional params
    msg="Triage the reviews on GitHub pull request #{{NNN}} in dcdpr/jp. \
    For each review comment, write one numbered item containing: the \
    comment's \`id=<n>\` from the attached reviews, a short quote of \
    the reviewer's point, a verdict (\`Accept\`, \`Amend\`, \`Dismiss\`, \
    \`Decline\`, or \`Defer\`) with reasoning grounded in the actual code, and (when \
    accepting or amending) the concrete change you would make. Do NOT \
    edit any files and do NOT post replies yet — output the triage as \
    plain markdown only."

    args=$(just _shape-args "$msg" "$@")

    # Tell the triager whether the working tree holds this PR's code, so it
    # prefers the local fs_*/git_* tools over the slower github_* ones.
    state=$(just _pr-checkout-state {{NNN}})
    case "$state" in
        "LOCAL "*) args="$args\n\nThe working tree is checked out at this PR's head \
        (${state#LOCAL }) and clean. Prefer the local fs_* and git_* tools over github_* for \
        reading files and history; they are faster and complete." ;;
        "DIRTY "*) args="$args\n\nThe working tree is checked out at this PR's head \
        (${state#DIRTY }) but has uncommitted local modifications. You may use the local fs_* \
        and git_* tools; first call git_status to see which files differ (including untracked), \
        then confirm none of those changes affect what you're triaging before trusting a local \
        read." ;;
    esac

    # On the PR's branch, the implementation conversation is probably in this
    # session. Offer to triage there — picking from session-bound conversations
    # — instead of a fresh, context-free one. `jp query` with no target then
    # runs in whatever conversation the picker activates.
    case "$state" in
        "LOCAL "*|"DIRTY "*)
            if [ -r /dev/tty ] && [ -w /dev/tty ]; then
                printf "You're on PR #{{NNN}}'s branch.\n" > /dev/tty
                printf "  Triage in a [p]icked conversation / [n]ew triage conversation / [q]uit: " > /dev/tty
                IFS= read -r ans < /dev/tty
            else
                ans=n
            fi
            case "$ans" in
                p|P|"")
                    jp conversation use '?session'
                    jp query --cfg=skill/pr-triage \
                        --attach "gh:pull/{{NNN}}/diff" \
                        --attach "gh:pull/{{NNN}}/reviews?include_outdated=true" \
                        $args
                    exit 0 ;;
                q|Q) exit 0 ;;
                n|N) ;;
                *)   echo "Unknown choice '$ans'; aborting." >&2; exit 1 ;;
            esac ;;
    esac

    title="pr-triage:{{NNN}}"

    existing=""
    out=$(just _resolve-conversation "$title")
    case "$out" in
        "CONTINUE "*) existing="${out#CONTINUE }" ;;
        "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }" ;;
        NEW)          ;;
        QUIT)         exit 0 ;;
        *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
    esac

    if [ -n "$existing" ]; then
        printf "Resuming triage on PR #{{NNN}} (%s)\n\n" "$existing" >&2
        jp query --id "$existing" --cfg=skill/pr-triage \
            --attach "gh:pull/{{NNN}}/diff" \
            --attach "gh:pull/{{NNN}}/reviews?include_outdated=true" \
            $args
    else
        printf "Triaging PR #{{NNN}}\n\n" >&2
        jp query --new --title "$title" --cfg=personas/pr-triager \
            --attach "gh:pull/{{NNN}}/diff" \
            --attach "gh:pull/{{NNN}}/reviews?include_outdated=true" \
            $args
    fi

# Archive `pr-review:NNN` / `pr-triage:NNN` conversations whose pull request is
# no longer open.
#
# Fetches dcdpr/jp's open PRs once, then archives every conversation whose title
# names a PR outside that set (merged, closed, or never existed). Set
# `JP_GITHUB_TOKEN` or `GITHUB_TOKEN` to avoid GitHub's 60-requests-per-hour
# anonymous rate limit. Archiving is reversible with `jp c unarchive`.
[group('jp')]
pr-gc: _install-jp
    #!/usr/bin/env sh
    set -eu

    api="https://api.github.com/repos/dcdpr/jp/pulls?state=open&per_page=100"
    token="${JP_GITHUB_TOKEN:-${GITHUB_TOKEN:-}}"
    if [ -n "$token" ]; then
        body=$(curl -fsSL -H "Authorization: Bearer $token" "$api" || true)
    else
        body=$(curl -fsSL "$api" || true)
    fi

    # A failed request must not read as "no PRs are open", which would archive
    # every conversation. Insist on a JSON array before going further.
    if ! printf '%s' "$body" | jq -e 'type == "array"' >/dev/null 2>&1; then
        echo "Could not list open pull requests for dcdpr/jp." >&2
        echo "Check your network, or set JP_GITHUB_TOKEN / GITHUB_TOKEN if you're rate-limited." >&2
        exit 1
    fi
    open=$(printf '%s' "$body" | jq -r '[.[].number | tostring] | join(" ")')

    convs=$(jp -F json conversation ls) || {
        echo "Could not list conversations." >&2
        exit 1
    }

    # `<id>:<title>:<number>` per line. Conversation ids carry no colon, so the
    # id is everything before the first one. The trailing number is the title's
    # PR number without leading zeros, since `pr-review:0948` and
    # `pr-review:948` both name pull request 948.
    convs=$(printf '%s' "$convs" | jq -r '
        .[]
        | (.title // "") as $t
        | select($t | test("^pr-(review|triage):[0-9]+$"))
        | ($t | capture(":(?<n>[0-9]+)$") | .n | tonumber | tostring) as $n
        | "\(.id):\($t):\($n)"')

    if [ -z "$convs" ]; then
        echo "No pr-review or pr-triage conversations found."
        exit 0
    fi

    stale=""
    for entry in $convs; do
        case " $open " in
            *" ${entry##*:} "*) continue ;;
        esac
        stale="${stale} ${entry}"
    done

    if [ -z "$stale" ]; then
        echo "Nothing to archive: every conversation tracks an open pull request."
        exit 0
    fi

    ids=""
    echo "These conversations track pull requests that are no longer open:"
    for entry in $stale; do
        title=${entry#*:}
        printf "  %s (%s)\n" "${title%:*}" "${entry%%:*}"
        ids="${ids} ${entry%%:*}"
    done

    if [ -r /dev/tty ] && [ -w /dev/tty ]; then
        printf "Archive them? [Y/n] " > /dev/tty
        IFS= read -r ans < /dev/tty
        case "$ans" in
            n|N|no|No|NO) echo "Nothing archived."; exit 0 ;;
        esac
    fi

    jp conversation archive --yes $ids

# Review the current diff with revdiff and send the annotations to jp for
# triage. The assistant (personas/review-triager: dev/architect knowledge,
# no edit tools) grounds each note against the code and responds note by
# note with a verdict (accept / amend / dismiss / defer) and a concrete
# recommendation — it does not edit files. To act on the verdicts, follow
# up with a dev persona, e.g. `jp q --cfg=personas/dev "apply the accepted
# items"`. ARGS before a `--` are forwarded to revdiff (see `revdiff
# --help`); ARGS after a `--` are forwarded to the `jp query` that receives
# the annotations:
#
#   just review                     # uncommitted changes (default)
#   just review HEAD~3              # last 3 commits
#   just review main                # current branch vs main
#   just review --staged            # staged changes
#   just review --staged -- --edit  # staged changes; edit the jp prompt
#
# Exits silently if revdiff produces no annotations (e.g. you quit with `q`
# without leaving notes, or `Q` to discard). The matching `git diff` is
# attached so the assistant can resolve line-anchored notes against the same
# context revdiff showed you.
#
# When the current session has an active conversation, prompts (before the
# review starts) whether to send the annotations there, to a new
# conversation, or to quit. Without a TTY, or without an active
# conversation, sends to whatever conversation `jp query` resolves to.
[group('jp')]
[positional-arguments]
review *ARGS: _install-jp
    #!/usr/bin/env sh
    set -eu

    if ! command -v revdiff >/dev/null 2>&1; then
        echo "revdiff not found on PATH." >&2
        echo "Install via 'brew install umputun/apps/revdiff' or see" >&2
        echo "https://github.com/umputun/revdiff/releases for binaries." >&2
        exit 1
    fi

    # Decide where the annotations go before launching the review, mirroring
    # the pr-triage/rfd-triage pre-run prompt. Asking up front avoids fighting
    # over the terminal with revdiff's TUI, and avoids discarding a finished
    # review because the target was wrong.
    target=""
    active_id=$(jp -F json conversation ls +s 2>/dev/null \
        | jq -r '.[-1].id // empty' 2>/dev/null || true)
    if [ -n "$active_id" ] && [ -r /dev/tty ] && [ -w /dev/tty ]; then
        printf "This session's active conversation is %s.\n" "$active_id" > /dev/tty
        printf "  Review in the [a]ctive conversation / [n]ew conversation / [q]uit: " > /dev/tty
        IFS= read -r ans < /dev/tty
        case "$ans" in
            ""|a|A) target="--id $active_id" ;;
            n|N)    target="--new" ;;
            q|Q)    exit 0 ;;
            *)      echo "Unknown choice '$ans'; aborting." >&2; exit 1 ;;
        esac
    fi

    # Split ARGS at the first `--`: everything before it is for revdiff,
    # everything after it is for the `jp query` below. Rotating the
    # positional params leaves revdiff's args quoted in "$@" (so e.g.
    # `--include '*.rs'` survives), while jp args collect into a string
    # expanded unquoted, like the other recipes.
    jp_args=""
    found_sep=false
    n=$#
    while [ "$n" -gt 0 ]; do
        n=$((n - 1))
        arg="$1"
        shift
        if [ "$found_sep" = true ]; then
            jp_args="${jp_args:+$jp_args }$arg"
        elif [ "$arg" = "--" ]; then
            found_sep=true
        else
            set -- "$@" "$arg"
        fi
    done

    set +e
    annotations=$(mktemp)
    revdiff --output="$annotations" --vim-motion --word-diff --cross-file-hunks "$@"
    rev_exit=$?
    annotations=$(cat "$annotations")
    set -e
    if [ "$rev_exit" -ne 0 ]; then
        exit "$rev_exit"
    fi

    if [ -z "$annotations" ]; then
        echo "No review annotations recorded; nothing to send." >&2
        exit 0
    fi

    # Build a cmd:// URL mirroring revdiff's diff scope so the assistant
    # sees the same diff revdiff showed (line numbers in the annotations
    # are anchored to that exact diff). Positional args (refs, base..feat)
    # forward as-is; --staged/--cached are git-diff-compatible. Other
    # flags are revdiff-specific (--theme, --include, -A, ...) and would
    # make `git diff` fail, so they're dropped.
    diff_attach="cmd://git?arg=diff"
    for arg in "$@"; do
        case "$arg" in
            --staged|--cached)
                encoded=$(printf '%s' "$arg" | jq -sRr @uri)
                diff_attach="${diff_attach}&arg=${encoded}"
                ;;
            -*) ;;
            *)
                encoded=$(printf '%s' "$arg" | jq -sRr @uri)
                diff_attach="${diff_attach}&arg=${encoded}"
                ;;
        esac
    done

    preamble="Below are my review notes from \`revdiff\`, in the fenced block. Each record \
    header is \`## path:line[-line] (+|-| )\` (anchored to a position in the reviewed \
    content) or \`## path (file-level)\` (whole file); the reviewed content is attached so \
    you can resolve the anchors. Triage the notes per your instructions: one numbered item \
    per note, verdict plus reasoning plus recommendation. Do NOT edit any files."

    printf '%s\n\n```markdown\n%s\n```\n' "$preamble" "$annotations" \
        | jp query $target --cfg=personas/review-triager --attach "$diff_attach" $jp_args

# Review file(s) with revdiff, even when they have no diff, and send the
# annotations to jp for triage. Uses revdiff's context-only file review
# mode (`--only`): files without VCS changes are read from disk and shown
# in full, with annotation support. Delegates to `just review`, so it
# shares its conversation prompt, triage persona, and annotation handling.
# Each file is attached to the `jp query` so the assistant sees the full
# content despite the empty diff. ARGS after a `--` are forwarded to
# `jp query`:
#
#   just review-file docs/rfd/001-jp-rfd-process.md
#   just review-file path/a.rs path/b.rs -- --edit
[group('jp')]
[positional-arguments]
review-file *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail

    files=()
    jp_args=()
    after_sep=false

    for arg in "$@"; do
        if [ "$after_sep" = true ]; then
            jp_args+=("$arg")
        elif [ "$arg" = "--" ]; then
            after_sep=true
        else
            files+=("$arg")
        fi
    done

    if [ "${#files[@]}" -eq 0 ]; then
        echo "Usage: just review-file FILE [FILE ...] [-- JP_ARGS ...]" >&2
        exit 1
    fi

    rev_args=()
    attach_args=()

    for file in "${files[@]}"; do
        if [ ! -f "$file" ]; then
            echo "No such file: $file" >&2
            exit 1
        fi

        # `--only` shows files without VCS changes in context-only mode
        # (full content, annotatable). Files that DO have uncommitted
        # changes show their diff instead, which is also what you'd want.
        rev_args+=(--only="$file")
        attach_args+=(--attach "$file")
    done

    just review "${rev_args[@]}" -- "${attach_args[@]}" "${jp_args[@]:-}"

# Review an RFD. Accepts a permanent number (41, 041) or a draft ID (D01).
#
# When an `rfd-review:<id>` conversation already exists, prompts whether to
# continue, archive-and-start-fresh, or quit. In continuation mode, also
# attaches the latest turn from the matching `rfd-triage:<id>` conversation
# (if one exists) so the reviewer can engage with the triager's response
# and the author's notes from the previous cycle.
#
# Looks up Bear notes tagged `rfd/<id>/review` and attaches them. If none
# match, prompts whether to continue without notes, edit the prompt inline,
# or quit.
#
# A new conversation starts with `personas/rfd-reviewer`. A continued
# conversation keeps its own model and display settings and applies only
# `skill/rfd-review`.
[group('rfd')]
[positional-arguments]
rfd-review NNN *ARGS: _install-jp _install-rfd
    #!/usr/bin/env sh
    set -eu

    shift # remove NNN from positional params
    msg="Please review the attached RFD. Review the RFD in isolation, \
    including its explicit dependencies, or any implicit dependencies, but \
    keep in mind that Draft RFDs are still in the design phase, and Discussion \
    RFDs are aspirational, but not necessarily final, so any inconsistencies \
    against those should be noted, but not blockers."

    info=$(jp -F json rfd show {{quote(NNN)}}) || exit 1
    rfd_id=$(echo "$info" | jq -r '.num')
    file=$(echo "$info" | jq -r '.file')

    title="rfd-review:${rfd_id}"

    existing=""
    out=$(just _resolve-conversation "$title")
    case "$out" in
        "CONTINUE "*) existing="${out#CONTINUE }" ;;
        "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }" ;;
        NEW)          ;;
        QUIT)         exit 0 ;;
        *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
    esac

    # In continuation mode, fold in the latest triage turn so the reviewer
    # can engage with the triager's response and the author's notes from
    # the prior cycle.
    triage_attach=""
    if [ -n "$existing" ]; then
        triage_id=$(jp -F json conversation ls 2>/dev/null \
            | jq -r --arg t "rfd-triage:${rfd_id}" \
                'first(.[] | select(.title == $t) | .id) // empty' \
            2>/dev/null || true)
        if [ -n "$triage_id" ]; then
            triage_attach="--attach jp://${triage_id}?select=u,a:-1"
            printf "Attaching last triage turn from %s\n" "$triage_id" >&2
        fi
    fi

    note_attach=""
    extra_edit=""
    note_out=$(just _bear-note "rfd/${rfd_id}/review")
    case "$note_out" in
        "FOUND "*) note_attach="--attach ${note_out#FOUND }"
                   printf "Attaching Bear notes tagged 'rfd/%s/review'\n" "$rfd_id" >&2 ;;
        EDIT)      extra_edit="--edit" ;;
        CONTINUE)  ;;
        QUIT)      exit 0 ;;
        *)         echo "Unexpected from _bear-note: $note_out" >&2; exit 1 ;;
    esac

    args=$(just _shape-args "$msg" "$@")

    if [ -n "$existing" ]; then
        printf "Resuming review on $file (%s)\n\n" "$existing" >&2
        jp query --id "$existing" --cfg=skill/rfd-review \
            --attach "$file" \
            $triage_attach \
            $note_attach \
            $extra_edit \
            $args
    else
        printf "Reviewing $file\n\n" >&2
        jp query --new --title "$title" --cfg=personas/rfd-reviewer \
            --attach "$file" \
            $note_attach \
            $extra_edit \
            $args
    fi

# Triage feedback on an RFD from its review conversation.
#
# Looks up the matching `rfd-review:<id>` conversation by title and attaches
# its latest user/assistant turn (the reviewer's verdicts plus any author
# notes from that round).
#
# When the current session has an active conversation (typically the agentic
# session that drafted the RFD), offers to triage there so the assistant keeps
# that accumulated context. Declining falls back to a titled `rfd-triage:<id>`
# conversation, prompting to continue, archive-and-start-fresh, or quit when one
# already exists.
#
# A new conversation starts with `personas/rfd-triager`. An active or continued
# conversation keeps its own model, display settings, and tool policy, and
# applies only `skill/rfd-triage` (the triage instructions, knowledge, and
# skills).
#
# Looks up Bear notes tagged `rfd/<id>/triage` and attaches them. If none
# match, prompts whether to continue without notes, edit the prompt inline,
# or quit.
#
# Accepts a permanent number (41, 041) or a draft ID (D01).
[group('rfd')]
[positional-arguments]
rfd-triage NNN *ARGS: _install-jp _install-rfd
    #!/usr/bin/env sh
    set -eu

    shift # remove NNN from positional params
    msg="I received feedback on the RFD. Read the attached reviewer response \
    carefully, then triage it item by item. Ground each point against the code \
    and related RFDs. Do not assume the feedback is correct. For each item \
    give a verdict (accept / amend / dismiss / defer) with reasoning, and for \
    accepted or amended items describe the concrete change you would make to \
    the RFD. Do NOT edit the RFD yet; give your opinion first."

    info=$(jp -F json rfd show {{quote(NNN)}}) || exit 1
    rfd_id=$(echo "$info" | jq -r '.num')
    file=$(echo "$info" | jq -r '.file')

    # The triage step needs the sibling review conversation to exist.
    review_id=$(jp -F json conversation ls 2>/dev/null \
        | jq -r --arg t "rfd-review:${rfd_id}" \
            'first(.[] | select(.title == $t) | .id) // empty' \
        2>/dev/null || true)
    if [ -z "$review_id" ]; then
        echo "No 'rfd-review:${rfd_id}' conversation found. Run 'just rfd-review ${rfd_id}' first." >&2
        exit 1
    fi

    # Prefer the session's active conversation, when there is one. An RFD is
    # usually drafted in an agentic session that already holds the relevant
    # context (the RFD text, related code, prior discussion); triaging the
    # review there keeps that context instead of starting fresh. Falls back to
    # the titled `rfd-triage:<id>` conversation when there's no active
    # conversation or the offer is declined.
    target=""
    active_id=$(jp -F json conversation ls +s 2>/dev/null \
        | jq -r '.[-1].id // empty' 2>/dev/null || true)
    if [ -n "$active_id" ]; then
        if [ -r /dev/tty ] && [ -w /dev/tty ]; then
            printf "This session's active conversation is %s.\n" "$active_id" > /dev/tty
            printf "  Triage in the [a]ctive conversation / [n]ew triage conversation / [q]uit: " > /dev/tty
            IFS= read -r ans < /dev/tty
        else
            ans=n
        fi
        case "$ans" in
            a|A) target="--id $active_id" ;;
            q|Q) exit 0 ;;
            *)   ;;
        esac
    fi

    if [ -z "$target" ]; then
        title="rfd-triage:${rfd_id}"
        out=$(just _resolve-conversation "$title")
        case "$out" in
            "CONTINUE "*) target="--id ${out#CONTINUE }" ;;
            "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }"
                          target="--new --title $title" ;;
            NEW)          target="--new --title $title" ;;
            QUIT)         exit 0 ;;
            *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
        esac
    fi

    note_attach=""
    extra_edit=""
    note_out=$(just _bear-note "rfd/${rfd_id}/triage")
    case "$note_out" in
        "FOUND "*) note_attach="--attach ${note_out#FOUND }"
                   printf "Attaching Bear notes tagged 'rfd/%s/triage'\n" "$rfd_id" >&2 ;;
        EDIT)      extra_edit="--edit" ;;
        CONTINUE)  ;;
        QUIT)      exit 0 ;;
        *)         echo "Unexpected from _bear-note: $note_out" >&2; exit 1 ;;
    esac

    args=$(just _shape-args "$msg" "$@")

    case "$target" in
        --new*) cfg="personas/rfd-triager" ;;
        *)      cfg="skill/rfd-triage" ;;
    esac

    printf "Triaging feedback on $file\n\n" >&2
    jp query $target --cfg="$cfg" \
        --attach "file:$file" \
        --attach "jp://${review_id}?select=u,a:-1" \
        $note_attach \
        $extra_edit \
        $args

# Implement an Accepted RFD. Accepts a permanent number (41, 041).
#
# The implementor reads the RFD as the contract: minor inconsistencies with
# current code are reconciled unilaterally and noted in the report; major
# conflicts pause for user input. Begins at phase 1 of the Implementation Plan
# unless the user explicitly requests a different phase via positional args.
#
# Refuses anything other than Accepted or Implemented — Implemented is allowed
# so that follow-up runs can fix implementation drift on already-shipped RFDs.
#
# When an `rfd-implement:<id>` conversation already exists, prompts whether
# to continue, archive-and-start-fresh, or quit. Looks up Bear notes tagged
# `rfd/<id>/implement` and attaches them.
[group('rfd')]
[positional-arguments]
rfd-implement NNN *ARGS: _install-jp _install-rfd
    #!/usr/bin/env sh
    set -eu

    shift # remove NNN from positional params
    msg="Implement the attached RFD. Read it fully first, then locate the \
    Implementation Plan and begin with phase 1 (or the phase the user has \
    requested in additional args). The RFD is Accepted; treat it as the \
    contract. For minor inconsistencies with the current code, make a minimal \
    reconciliation and list it in the final report. For major conflicts (a \
    section's assumptions no longer hold, a data shape or API the RFD relies \
    on is gone, a newer RFD has changed the boundary), stop and surface the \
    problem instead of resolving it yourself. End the turn with the final \
    report exactly as your instructions describe."

    info=$(jp -F json rfd show {{quote(NNN)}}) || exit 1
    rfd_id=$(echo "$info" | jq -r '.num')
    file=$(echo "$info" | jq -r '.file')

    # Status gate: only Accepted or Implemented RFDs are valid targets.
    status=$(echo "$info" | jq -r '.status // empty')
    case "$status" in
        Accepted|Implemented) ;;
        *)
            echo "Cannot implement: $(basename "$file") is '${status}'." >&2
            echo "Only Accepted or Implemented RFDs may be implemented." >&2
            exit 1 ;;
    esac

    title="rfd-implement:${rfd_id}"

    existing=""
    out=$(just _resolve-conversation "$title")
    case "$out" in
        "CONTINUE "*) existing="${out#CONTINUE }" ;;
        "ARCHIVE "*)  jp conversation archive --no-confirm "${out#ARCHIVE }" ;;
        NEW)          ;;
        QUIT)         exit 0 ;;
        *)            echo "Unexpected from _resolve-conversation: $out" >&2; exit 1 ;;
    esac

    note_attach=""
    extra_edit=""
    note_out=$(just _bear-note "rfd/${rfd_id}/implement")
    case "$note_out" in
        "FOUND "*) note_attach="--attach ${note_out#FOUND }"
                   printf "Attaching Bear notes tagged 'rfd/%s/implement'\n" "$rfd_id" >&2 ;;
        EDIT)      extra_edit="--edit" ;;
        CONTINUE)  ;;
        QUIT)      exit 0 ;;
        *)         echo "Unexpected from _bear-note: $note_out" >&2; exit 1 ;;
    esac

    args=$(just _shape-args "$msg" "$@")

    if [ -n "$existing" ]; then
        printf "Resuming implementation of $file (%s)\n\n" "$existing" >&2
        jp query --id "$existing" --cfg=personas/rfd-implementor \
            --attach "$file" \
            $note_attach \
            $extra_edit \
            $args
    else
        printf "Implementing $file\n\n" >&2
        jp query --new --title "$title" --cfg=personas/rfd-implementor \
            --attach "$file" \
            $note_attach \
            $extra_edit \
            $args
    fi

# Advance an RFD's status: Draft -> Discussion -> Accepted -> Implemented.
#
# `jp rfd promote` does the promotion: a draft gets the next permanent number
# and every reference to its draft id is rewritten, each later step is gated on
# the RFDs it requires or extends, and an RFD reaching Accepted is offered its
# tracking ticket. One step of JP's own workflow remains here: publishing a
# draft archives the review and triage conversations titled after its draft id.
#
# Accepts: a permanent number (41, 041) or a draft ID (D01).
[group('rfd')]
rfd-promote NNN: _install-jp _install-rfd
    #!/usr/bin/env sh
    set -eu

    # The status before the promotion says which step it takes.
    before=$(jp -F json rfd show {{quote(NNN)}})
    rfd_id=$(echo "$before" | jq -r '.num')
    status=$(echo "$before" | jq -r '.status // empty')

    jp rfd promote "$rfd_id"

    # The review and triage conversations are titled after the draft id, which
    # no longer names anything. Archive them; a later cycle starts fresh under
    # the permanent number.
    if [ "$status" = Draft ]; then
        for kind in review triage; do
            conv_title="rfd-${kind}:${rfd_id}"
            conv_id=$(jp -F json conversation ls 2>/dev/null \
                | jq -r --arg t "$conv_title" 'first(.[] | select(.title == $t) | .id) // empty' \
                2>/dev/null || true)
            [ -n "$conv_id" ] || continue
            echo "  archiving conversation ${conv_title} (${conv_id})"
            jp conversation archive "$conv_id" || true
        done
    fi

# Internal: drop RFD ids from the priority board.
#
# IDS are canonical ids (`045`, `D12`), space-separated. Each is removed from
# every list that can hold it: the `planned` milestone groups, `backlog`, and
# the legacy flat `order`. Ids the board doesn't mention are ignored, so this is
# safe to call unconditionally. A missing board file is a no-op.
[private]
_rfd-priority-remove +IDS:
    #!/usr/bin/env sh
    set -eu

    priority_file="docs/rfd/.priority.json"
    [ -f "$priority_file" ] || exit 0
    ids=$(printf '%s\n' {{IDS}})
    jq --arg ids "$ids" '
        ($ids | split("\n") | map(select(. != ""))) as $drop
        | def prune: map(select(. as $id | ($drop | index($id)) == null));
        (if .planned then .planned |= map(.ids |= prune) else . end)
        | (if .order then .order |= prune else . end)
        | .backlog = ((.backlog // []) | prune)
    ' "$priority_file" > "${priority_file}.tmp" && mv "${priority_file}.tmp" "$priority_file"

# Drop terminal RFDs from the priority board.
#
# The board ranks work that is still open, so an Implemented, Superseded, or
# Abandoned RFD has no place on it and the docs build rejects one that lingers.
# `jp rfd promote`, `abandon`, and `supersede` prune the id as they change the
# status; this recipe is the repair path for a status edited by hand.
[group('rfd')]
rfd-board-prune:
    #!/usr/bin/env sh
    set -eu

    priority_file="docs/rfd/.priority.json"
    if [ ! -f "$priority_file" ]; then
        echo "No priority board at ${priority_file}; nothing to prune."
        exit 0
    fi

    # Both id spaces: the board ranks published RFDs and drafts alike, and a
    # draft can be abandoned.
    stale=""
    for file in docs/rfd/[0-9][0-9][0-9]-*.md docs/rfd/drafts/D[0-9][0-9]-*.md; do
        [ -f "$file" ] || continue
        basename_f=$(basename "$file")
        case "$basename_f" in 000-*) continue ;; esac

        status=$(sed -n 's/^- \*\*Status\*\*: \([A-Za-z]*\).*/\1/p' "$file" | head -1)
        case "$status" in
            Implemented|Superseded|Abandoned) ;;
            *) continue ;;
        esac

        num=${basename_f%%-*}
        if jq -e --arg n "$num" \
                '[.planned[]?.ids[]?, .order[]?, .backlog[]?] | index($n) != null' \
                "$priority_file" > /dev/null; then
            stale="${stale} ${num}"
        fi
    done

    if [ -z "$stale" ]; then
        echo "Priority board is clean."
        exit 0
    fi

    just _rfd-priority-remove $stale
    echo "Pruned from the priority board:${stale}"

# File a ticket. TYPE becomes its `type` label: 'bug', 'feature', 'task', and the
# rest `jp ticket labels` lists.
#
# Tickets are markdown files under `docs/ticket/`. Write a ticket when the work is
# clear enough to start, and an RFD when it needs a design first.
#
# The author comes from your JP or git identity. Omit the title to compose the
# ticket inline — first line the title, blank line, then the description, with
# `Ctrl+X` to escape into your editor. Piped text seeds the buffer:
#
#   just ticket-add bug "Tool call header misaligned"
#   just ticket-add bug
#   pbpaste | just ticket-add task "Bump the deny list"
[group('ticket')]
ticket-add TYPE *TITLE: _install-ticket
    #!/usr/bin/env sh
    set -eu

    # The plugin's stdin carries the host protocol, so a piped description is
    # read here and handed over as an argument.
    body=""
    if [ ! -t 0 ]; then
        body=$(cat)
    fi

    set -- add --label {{quote("type=" + TYPE)}}
    if [ -n "{{TITLE}}" ]; then
        set -- "$@" {{quote(TITLE)}}
    fi
    if [ -n "$body" ]; then
        set -- "$@" --body "$body"
    fi

    jp ticket "$@"

# Append a comment to a ticket.
#
# NNN is T-02wt0kx or 02wt0kx; append `#N` to reply to the Nth comment. The body
# comes from the arguments, from stdin when piped, or from the inline composer
# when neither is given.
#
#   just ticket-comment T-02wt0kx "Reproduced at 72 columns."
#   just ticket-comment T-02wt0kx#1 "The wrap calculation is off."
#   git log -1 | just ticket-comment T-02wt0kx
#   just ticket-comment T-02wt0kx
#
# The author comes from your JP or git identity.
[group('ticket')]
[positional-arguments]
ticket-comment NNN *BODY: _install-ticket
    #!/usr/bin/env sh
    set -eu

    shift # remove NNN from positional params

    # `T-02wt0kx#1` addresses a comment; split the reply target off the id.
    id="{{NNN}}"
    re=""
    case "$id" in
        *'#'*) re="${id##*#}"; id="${id%%#*}" ;;
    esac

    # The plugin's stdin carries the host protocol, so a piped body is read
    # here and handed over as an argument. With neither, the plugin asks the
    # host to open the inline composer.
    body=""
    if [ "$#" -gt 0 ]; then
        body="$*"
    elif [ ! -t 0 ]; then
        body=$(cat)
    fi

    set -- comment "$id"
    if [ -n "$re" ]; then
        set -- "$@" --re "$re"
    fi
    if [ -n "$body" ]; then
        set -- "$@" --body "$body"
    fi

    jp ticket "$@"

# Import a GitHub issue from dcdpr/jp as a ticket, or refresh one already
# imported.
#
# One way only: the title, description, and comments come from GitHub, and the
# metadata block stays local, so triage survives the next import. Replies belong
# on GitHub and arrive when you import again.
#
#   just ticket-import 123
#   just ticket-import 123 --label type=feature
[group('ticket')]
[positional-arguments]
ticket-import NNN *ARGS: _install-ticket
    #!/usr/bin/env sh
    set -eu

    shift # remove NNN from positional params
    jp ticket import {{quote(NNN)}} --repo dcdpr/jp "$@"

# Pull uncommitted changes from the chat bridge (`jp serve chat`) on HOST into a
# local review worktree and reset the remote checkout.
#
# DIR is the bridge's repository checkout on HOST. The recipe captures the
# remote `HEAD` and a binary diff of all uncommitted changes (including
# untracked files) under `jp-serve-chat.lock`, creates a local worktree at that
# base commit, and stages the diff there. Commit the changes as your own, rebase
# onto `origin/main`, and open a pull request.
#
# After the patch applies locally, a second locked SSH call resets the remote
# checkout only if `HEAD` and the diff's SHA-256 hash are unchanged; if a turn
# or pull ran in the meantime, the remote checkout is left untouched so you can
# run `just chat-take` again. Both calls run
# `crates/plugins/command/serve-chat/take.sh` on HOST, which stops at the first
# failing command.
#
#   just chat-take bridge-host src/jp
[group('ticket')]
chat-take HOST DIR WORKTREE="../jp-chat-take":
    #!/usr/bin/env bash
    set -euo pipefail

    patch="$(mktemp)"
    trap 'rm -f "$patch"' EXIT

    # Pass the script via stdin so HOST's login shell only needs to invoke `sh`.
    take={{quote(justfile_directory() + "/crates/plugins/command/serve-chat/take.sh")}}
    ssh {{quote(HOST)}} sh -s -- snapshot {{quote(DIR)}} < "$take" > "$patch"

    base="$(head -n 1 "$patch")"
    if [ "$(wc -l < "$patch")" -le 1 ]; then
        echo "Nothing to take: the bridge's checkout is clean."
        exit 0
    fi
    sum="$(tail -n +2 "$patch" | shasum -a 256 | cut -d ' ' -f 1)"

    git fetch --quiet origin
    if ! git cat-file -e "$base^{commit}" 2>/dev/null; then
        echo "The bridge's checkout is at $base, which isn't here after fetching origin." >&2
        exit 1
    fi

    branch="chat-take-$(date +%Y%m%d-%H%M%S)"
    git worktree add --quiet -b "$branch" {{quote(WORKTREE)}} "$base"
    tail -n +2 "$patch" | git -C {{quote(WORKTREE)}} apply --index

    ssh {{quote(HOST)}} sh -s -- reset {{quote(DIR)}} "$base" "$sum" < "$take"

    echo "Taken into {{WORKTREE}} on $branch, staged. The bridge's checkout is clean again."

# Locally develop the documentation, with hot-reloading.
#
# Runs through `jp vite serve`, which keeps the site's settings in step with the
# configuration and is the only dev server the RFD, ticket, and wiki pages
# accept edits from. It checks `jp ticket`, `jp rfd`, and `jp wiki` were built
# from the same site files as `jp vite`, so all four are installed first.
[group('docs')]
develop-docs *FLAGS="--host --allowedHosts --open": _install-jp _install-site-plugins
    jp vite serve -- {{FLAGS}}

# Open the RFD priority board for drag-and-drop reordering.
#
# Starts the docs dev server and opens the board at `/rfd/priority`. Dragging
# rows and toggling "in development" writes `docs/rfd/.priority.json`; commit that
# file to publish the new order. The board is read-only in the production build;
# the write endpoint only exists on the dev server.
[group('rfd')]
rfd-manage: _install-jp _install-site-plugins
    jp vite serve -- --host --allowedHosts --open /rfd/priority

# Test the documentation site's own tooling.
#
# The site's loaders are `.mjs` modules that `jp vite sync` writes from
# `crates/plugins/command/vite/site/`, which Cargo knows nothing about.
# `node --test` needs no dependency beyond the Node the site build already
# requires.
#
# The pattern is quoted so node globs it rather than the shell: a positional
# argument to `--test` is a glob, `sh` has no `**`, and an unmatched pattern
# would otherwise arrive as a literal path node tries to execute.
[group('docs')]
test-docs *FLAGS:
    node --test {{FLAGS}} 'crates/plugins/command/vite/js-tests/**/*.test.mjs'

# Build the statically built documentation.
[group('docs')]
build-docs: (_docs "build")

# Preview the statically built documentation.
[group('docs')]
preview-docs: (_docs "preview")

# Spike (T-25sh4wz): build `md-html-node` for Node and print the Wasm size.
#
# Compiles `md-html-node` to `wasm32-unknown-unknown` and runs
# `wasm-bindgen --target nodejs` into `docs/.vitepress/spike/pkg/`.
[group('docs')]
spike-md-html-build PROFILE="wasm-release": (_rustup_target "wasm32-unknown-unknown")
    #!/usr/bin/env sh
    set -eu

    just _install-wasm-bindgen
    target=$(cargo metadata --no-deps --format-version=1 | jq -r .target_directory)
    cargo build {{quiet_flag}} --locked --package md-html-node --lib \
        --target wasm32-unknown-unknown --profile "{{PROFILE}}"

    out=docs/.vitepress/spike/pkg
    rm -rf "$out"
    wasm-bindgen --target nodejs --no-typescript --out-dir "$out" \
        "${target}/wasm32-unknown-unknown/{{PROFILE}}/md_html_node.wasm"
    # Generated bindings are CommonJS, while `docs/package.json` sets `"type": "module"`.
    echo '{"type":"commonjs"}' > "$out/package.json"

    module="$out/md_html_node_bg.wasm"
    echo "md_html_node_bg.wasm ({{PROFILE}}): $(wc -c < "$module" | tr -d ' ') bytes," \
        "$(gzip -9 -c "$module" | wc -c | tr -d ' ') gzipped"

# Spike (T-25sh4wz): diff markdown-it and `md-html` HTML across all site pages.
#
# Writes reduced HTML snapshots and a summary to `tmp/spike-md-html/diff/`.
# Requires `spike-md-html-build` first. Runs via `yarn node` so Yarn Plug'n'Play
# resolves site dependencies.
[group('docs')]
[working-directory: 'docs']
spike-md-html-diff: _docs-install
    yarn node .vitepress/spike/diff.mjs

# Spike (T-25sh4wz): serve markdown-it (port 5173) and `md-html` (port 5174)
# side by side for visual comparison.
#
# Requires `spike-md-html-build` first (re-run it and restart this recipe after
# Rust changes). Ctrl-C stops both servers.
[group('docs')]
[working-directory: 'docs']
spike-md-html-compare: _docs-install
    #!/usr/bin/env sh
    set -eu

    yarn vitepress dev --port 5173 --strictPort &
    site=$!
    trap 'kill "$site" 2>/dev/null || true' EXIT TERM

    JP_MD_HTML=all yarn vitepress dev --port 5174 --strictPort

# Spike (T-25sh4wz): benchmark full `vitepress build` with markdown-it vs. `md-html`.
#
# Clears `.vitepress/cache` and `.vitepress/dist` before each run. Requires
# `spike-md-html-build` first.
[group('docs')]
[working-directory: 'docs']
spike-md-html-time: _docs-install
    #!/usr/bin/env sh
    set -eu

    for mode in "" all; do
        rm -rf .vitepress/cache .vitepress/dist
        start=$(date +%s)
        JP_MD_HTML="$mode" yarn vitepress build > /dev/null
        echo "vitepress build, JP_MD_HTML='${mode}': $(( $(date +%s) - start )) s," \
            "$(du -sk .vitepress/dist | cut -f 1) KiB in dist"
    done

# Live-check the code, using Clippy and Bacon.
[group('check')]
check *FLAGS:
    @just _bacon clippy {{FLAGS}}

# Live-check the code, including tests, using Clippy and Bacon.
[group('check')]
[group('main')]
check-all *FLAGS:
    @just _bacon clippy_all {{FLAGS}}

# Live-check the code, using Clippy and Bacon, auto-fixing as much as possible.
[group('check')]
check-and-fix *FLAGS:
    @just check --fix --allow-dirty {{FLAGS}}

# Run the structural quality checks (rustqual) over the workspace.
#
# Two passes, because rustqual's DRY dimension cannot enable dead-code
# detection without also firing on the repeated setup blocks that `*_tests.rs`
# files are deliberately built from. `.config/rustqual/config.toml` covers
# every other dimension across the full workspace; `dry.toml` covers DRY over
# production code only. Both configs carry the full rationale.
#
# Never fails: this is the exploratory entry point. `just qual-ci` is the gate.
[group('check')]
qual *FLAGS: _install-rustqual
    rustqual -c .config/rustqual/config.toml --no-fail {{FLAGS}}
    rustqual -c .config/rustqual/dry.toml --no-fail {{FLAGS}}

# Run tests, using nextest.
[group('check')]
[group('main')]
[positional-arguments]
test *FLAGS="--workspace": (_install "cargo-nextest@" + nextest_version + " cargo-expand@" + expand_version)
    #!/usr/bin/env sh
    set -eu

    # A bare `insta` assertion finds its snapshots relative to the
    # `CARGO_MANIFEST_DIR` baked in when the test binary was compiled, which
    # names whichever checkout built it. Share one target directory across git
    # worktrees and that is often a different worktree than the one running the
    # test, so every snapshot reads as new and the run fails on a difference
    # that does not exist. Naming the root here is what `cargo insta test` does
    # for itself, and why it passes where a plain `nextest` run does not.
    export INSTA_WORKSPACE_ROOT="{{justfile_directory()}}"

    # No target selection, deliberately. Cargo's default already builds the lib
    # and each bin as unit tests, every integration test, and the examples to
    # check they still compile, so a new test target is picked up the day it
    # appears. It is also the only selection that honours `test = false`: every
    # explicit kind flag widens rather than narrows, and reaches the bins
    # through a door of its own. `--bins` takes them regardless of the flag
    # (rust-lang/cargo#8338), and `--benches` takes them because a bin defaults
    # to `bench = true`. `--all-targets` is both. Each one costs a test binary
    # per executable in the workspace, built, listed, and empty.
    cargo nextest run --cargo-profile=nextest --status-level=slow --failure-output=final "$@"

# Continuously run tests, using Bacon.
[group('check')]
testw *FLAGS:
    just _bacon test {{FLAGS}}

# Check for unused dependencies, and for `test` / `doctest` flags that disagree
# with what a library actually holds.
#
# `--check-test-targets` catches both directions: a library that opts out while
# its source has tests, and one left at the default while it has none. Those
# flags decide whether a library becomes a test binary at all, so leaving them
# unchecked means either tests that never run or empty binaries in every run.
[group('check')]
shear *FLAGS="--fix": (_install "cargo-shear@" + shear_version)
    cargo shear --check-test-targets {{FLAGS}}

# Type-check the web UI's scripts.
#
# The scripts are served exactly as written, so nothing is compiled: `checkJs`
# reads them as JavaScript against the DOM type definitions and emits no output.
#
# This is the only check they get. `cargo build` sees them as opaque strings, so
# a syntax error, a redeclaration between two scripts sharing a page's global
# scope, a misspelled property or a call with the wrong arity all reach the
# browser otherwise.
#
# The version tracks `docs/package.json`, which is the other place this project
# pins TypeScript.
[group('check')]
typecheck-js:
    npx --yes --package=typescript@5 -- tsc --project crates/plugins/command/serve-web/tsconfig.json

# Source files excluded from the host coverage report in addition to
# `cargo llvm-cov`'s defaults (tests, `*_tests.rs`, and dependencies).
#
# These `jp-review-ui` modules depend on browser APIs and only run under
# `wasm-bindgen-test` in a headless browser, although they compile on the host.
# Tracked in T-1rms9dy; remove this regex once browser test coverage is merged
# into the report. Pure UI modules remain included and are covered by host
# unit tests.
#
# LLVM's regex engine does not support lookahead, so each browser-only module
# is listed explicitly.
coverage_ignore := 'crates/plugins/command/review/ui/src/((app|capture|card|compose|dom|highlight|lib|list|seat|widget)\.rs$|review(\.rs$|/))'

# Generate code coverage into `target/lcov.info`, the way `coverage-ci` does.
#
# Tests run under nextest, one process per test, as they do everywhere else.
# Under plain `cargo test` a crate's tests share one process, a terminal on
# stdin, and the environment, and several `jp_cli` tests fail that way.
#
# The target directory comes from `cargo metadata`, so the clean also works when
# `CARGO_TARGET_DIR` points outside the checkout. See `coverage-ci` for why the
# clean is needed.
[group('check')]
coverage: _coverage-setup
    #!/usr/bin/env sh
    set -eu

    target="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)/llvm-cov-target"
    if [ -d "$target" ]; then
        cargo clean --workspace --profile=coverage --target-dir="$target"
    fi

    cargo llvm-cov --branch --no-cfg-coverage --no-cfg-coverage-nightly --cargo-profile=coverage --no-report nextest
    cargo llvm-cov --branch --no-cfg-coverage --no-cfg-coverage-nightly --profile=coverage --no-report --doc
    cargo llvm-cov report --branch --doctests --lcov --output-path=target/lcov.info --profile=coverage --ignore-filename-regex '{{coverage_ignore}}'

_bacon CMD *FLAGS: (_install "bacon@" + bacon_version)
    @bacon {{CMD}} -- {{FLAGS}}

[group('tools')]
install-tools:
    cargo install --locked --path .config/jp/tools --debug

[group('tools')]
serve-tools CONTEXT TOOL:
    @jp-tools {{quote(CONTEXT)}} {{quote(TOOL)}}

# Run the bookworm MCP server (docs.rs documentation tools).
#
# Uses the installed `bookworm` binary, installing it first if it is missing.
# Run `JP_INSTALL=1 just _install-bookworm` to pick up local source changes.
[group('tools')]
serve-bookworm: _install-bookworm
    @bookworm mcp

# Build all command plugin binaries for a target (defaults to host).
[group('plugins')]
plugin-build $TARGET="":
    #!/usr/bin/env sh
    set -eu
    target="${TARGET:-$(rustc -vV | sed -n 's/host: //p')}"
    for manifest in crates/plugins/command/*/Cargo.toml; do
        [ -f "$manifest" ] || continue
        echo "Building $(basename "$(dirname "$manifest")") for $target..."
        cargo build --release --manifest-path "$manifest" --target "$target"
    done

# Generate plugins.json from workspace metadata.
# Without CHECKSUMS, produces a registry with no binary download info.
[group('plugins')]
plugin-registry-build CHECKSUMS="":
    #!/usr/bin/env sh
    set -eu
    args="--groups docs/registry/groups.toml"
    if [ -n "{{CHECKSUMS}}" ]; then
        args="$args --checksums {{CHECKSUMS}}"
    fi
    cargo run --quiet -p build-registry -- $args

# Fetch the latest released plugin registry from GitHub.
#
# Writes into the VitePress public directory so the file is served verbatim at
# the site root (https://jp.computer/plugins.json), which is the URL the CLI
# reads the registry from.
[group('plugins')]
plugin-registry-fetch:
    #!/usr/bin/env sh
    set -eu
    mkdir -p docs/public
    curl -fL --retry 10 --retry-all-errors --retry-max-time 60 https://raw.githubusercontent.com/dcdpr/jp/plugin-registry/plugins.json \
        -o docs/public/plugins.json

# Build plugins for the host and install to the local plugin directory.
[group('plugins')]
plugin-build-local: _install-jp (plugin-build "")
    #!/usr/bin/env sh
    set -eu
    target=$(rustc -vV | sed -n 's/host: //p')
    dir="$(jp path user-local --plugins=command)"
    mkdir -p "$dir"
    # `[package.metadata.jp-registry]` marks a plugin as installable. Plugins
    # without it are built but not installed here; `cargo install --path` them.
    ids=$(cargo metadata --no-deps --format-version=1 \
        | jq -r '.packages[] | select(.metadata["jp-registry"]) | .metadata["jp-registry"].id')
    for id in $ids; do
        src="target/${target}/release/jp-${id}"
        [ -f "$src" ] || continue
        cp "$src" "${dir}/jp-${id}"
        chmod +x "${dir}/jp-${id}"
        echo "Installed jp-${id} → ${dir}/jp-${id}"
    done

# Build one command plugin from this checkout and install it onto `$PATH`.
#
# PLUGIN is a directory name under `crates/plugins/command/`; run without a
# valid one to list them. The binary lands in `~/.cargo/bin` as `jp-<plugin>`,
# where `jp` finds it ahead of a released build.
#
# The `_install-*` recipes skip their rebuild whenever the binary is already on
# `$PATH`, so a plugin built before a source change keeps running until this
# replaces it.
#
# A plugin with a browser UI (a `ui` crate) has the UI built first, with
# `build-ui`, and embedded through `JP_<PLUGIN>_UI`; a plain `cargo install`
# serves a placeholder page in its place.
#
# PROFILE is the cargo profile to build with (defaults to `dev`).
[group('plugins')]
install-plugin PLUGIN PROFILE="dev":
    #!/usr/bin/env sh
    set -eu

    dir="crates/plugins/command/{{PLUGIN}}"
    if [ ! -f "${dir}/Cargo.toml" ]; then
        echo "No command plugin named '{{PLUGIN}}'. Available:" >&2
        ls crates/plugins/command | sed 's/^/  /' >&2
        exit 1
    fi

    if [ -f "${dir}/ui/Cargo.toml" ]; then
        just build-ui "{{PLUGIN}}"
        target=$(cargo metadata --no-deps --format-version=1 | jq -r .target_directory)
        variable="JP_$(echo "{{PLUGIN}}" | tr 'a-z-' 'A-Z_')_UI"
        env "${variable}=${target}/ui/{{PLUGIN}}" \
            cargo install {{quiet_flag}} --locked --path "$dir" --profile "{{PROFILE}}"
        exit 0
    fi

    cargo install {{quiet_flag}} --locked --path "$dir" --profile "{{PROFILE}}"

# Serve the review UI to work on it: the page reloads itself a moment after a
# change to the UI's sources is saved.
#
# Installs `jp-review` as `install-plugin` does, then serves the UI from a
# `wasm-dev` build (`jp review serve --ui-dir`) that `cargo watch` rebuilds on
# every change to the `ui` and `api` crates. A change that doesn't compile
# leaves the page as it was, with the error here.
#
# A change to the server itself, under `src/`, needs this started again:
# stopping the server stops the passes it runs.
#
# Takes `jp review serve`'s own flags, such as `--open` or `--port`. Ctrl-C
# stops both.
[group('plugins')]
[positional-arguments]
review-ui-watch *ARGS: (_install "cargo-watch@" + cargo_watch_version)
    #!/usr/bin/env sh
    set -eu

    just install-plugin review
    just build-ui review wasm-dev
    target=$(cargo metadata --no-deps --format-version=1 | jq -r .target_directory)

    # `--postpone`: the UI was just built. `--why`: name the files that
    # started each build.
    cargo watch --postpone --why --delay 1 \
        --watch crates/plugins/command/review/ui \
        --watch crates/plugins/command/review/api \
        --shell "just build-ui review wasm-dev" &
    watcher=$!
    trap 'kill "$watcher" 2>/dev/null || true' EXIT TERM
    # Ctrl-C is for `jp`, which stops the server; this script then exits, and
    # the trap above stops the watcher.
    trap '' INT

    # Every rebuild of the plugin changes its checksum, which an approval is
    # pinned to.
    cargo run {{quiet_flag}} --package jp_cli -- \
        --cfg plugins.command.review.run=allow \
        review serve --ui-dir "${target}/ui/review.wasm-dev" "$@"

# Build the browser UI of a command plugin into `<target>/ui/<plugin>/`, in
# cargo's target directory.
#
# Compiles the plugin's `ui` crate to WebAssembly under the size-optimized
# `wasm-release` profile, runs `wasm-bindgen --target web` over it, and compiles
# the UI's stylesheet beside it with Tailwind CSS, which writes the utility
# classes the crate's sources name. Installs the `wasm-bindgen` CLI at the
# version `Cargo.lock` pins for the `wasm-bindgen` crate, since the CLI refuses
# a module compiled against another, and the Tailwind CSS CLI at
# `tailwindcss_version`. See `docs/rfd/139-browser-uis-in-rust-with-leptos.md`.
#
# Another PROFILE, such as `wasm-dev`, builds into `<target>/ui/<plugin>.<profile>/`
# instead, leaving the bundle `install-plugin` embeds alone.
#
# The file `build`, written last, names the build by its contents: a page served
# from the directory (`jp review serve --ui-dir`) reloads once it names another.
# A change that doesn't compile, in the crate or the stylesheet, leaves the last
# build in place.
[group('plugins')]
build-ui PLUGIN PROFILE="wasm-release": (_rustup_target "wasm32-unknown-unknown")
    #!/usr/bin/env sh
    set -eu

    dir="crates/plugins/command/{{PLUGIN}}/ui"
    if [ ! -f "${dir}/Cargo.toml" ]; then
        echo "The command plugin '{{PLUGIN}}' has no browser UI (no ${dir})." >&2
        exit 1
    fi
    package=$(sed -n 's/^name = "\(.*\)"$/\1/p' "${dir}/Cargo.toml" | head -n 1)
    library=$(echo "$package" | tr '-' '_')

    target=$(cargo metadata --no-deps --format-version=1 | jq -r .target_directory)

    just _install-wasm-bindgen
    just _install-tailwindcss
    cargo build {{quiet_flag}} --locked --package "$package" --lib \
        --target wasm32-unknown-unknown --profile "{{PROFILE}}"

    case "{{PROFILE}}" in
        wasm-release) out="${target}/ui/{{PLUGIN}}" ;;
        *) out="${target}/ui/{{PLUGIN}}.{{PROFILE}}" ;;
    esac
    # Build the bundle in a staging directory and swap it into place so a page
    # loading concurrently sees a complete build, and a failed Tailwind build
    # leaves the previous bundle intact.
    next="${out}.next"
    rm -rf "$next"
    mkdir -p "$next"
    "${target}/tools/tailwindcss-{{tailwindcss_version}}" --minify \
        --input "${dir}/style.css" --output "${next}/style.css"
    wasm-bindgen --target web --no-typescript --out-dir "$next" \
        "${target}/wasm32-unknown-unknown/{{PROFILE}}/${library}.wasm"
    cat "$next"/*.js "$next"/*.wasm "$next/style.css" | cksum | cut -d ' ' -f 1 > "$next/build"
    rm -rf "${out}.old"
    if [ -d "$out" ]; then
        mv "$out" "${out}.old"
    fi
    mv "$next" "$out"
    rm -rf "${out}.old"
    echo "Built the browser UI of jp-{{PLUGIN}} into ${out}."

# Install the `wasm-bindgen` CLI, `wasm-bindgen-test-runner` included, at the
# version `Cargo.lock` pins for the `wasm-bindgen` crate, unless that version
# is installed already.
_install-wasm-bindgen:
    #!/usr/bin/env sh
    set -eu
    version=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/"/, "", $3); print $3; exit }' Cargo.lock)
    installed=$(wasm-bindgen --version 2>/dev/null | cut -d ' ' -f 2 || true)
    if [ "$installed" != "$version" ]; then
        cargo install {{quiet_flag}} --locked wasm-bindgen-cli --version "$version"
    fi

# Download the Tailwind CSS standalone CLI at `tailwindcss_version` into
# `<target>/tools/`, unless it is there already.
#
# The CLI is one executable, which needs no Node.js. The download is checked
# against the SHA-256 its release publishes for the file: bump the sums below
# together with `tailwindcss_version`, from the release's `sha256sums.txt`.
_install-tailwindcss:
    #!/usr/bin/env sh
    set -eu
    target=$(cargo metadata --no-deps --format-version=1 | jq -r .target_directory)
    bin="${target}/tools/tailwindcss-{{tailwindcss_version}}"
    if [ -x "$bin" ]; then
        exit 0
    fi

    case "$(uname -s) $(uname -m)" in
        "Darwin arm64")
            asset="tailwindcss-macos-arm64"
            sum="f3f4f5d1727e2b693b8f1c9a1492b5dd87008c86ea286bee1589cb458e6235fc"
            ;;
        "Darwin x86_64")
            asset="tailwindcss-macos-x64"
            sum="a63702686a3ed048b3135d84a73be49ea9d47f880c9b20e54b3ef60934ad8cdf"
            ;;
        "Linux x86_64")
            asset="tailwindcss-linux-x64"
            sum="e47695cee3f0d90623a91f3939b08bdee610eb5ad99340adff9d4145b284d6cc"
            ;;
        "Linux aarch64")
            asset="tailwindcss-linux-arm64"
            sum="ffcd0d21dbd7c605dc12743ff0c0b47debc963c86b399674084c1c8f2c96ecad"
            ;;
        *)
            echo "No Tailwind CSS standalone CLI is pinned for $(uname -s) $(uname -m)." >&2
            exit 1
            ;;
    esac

    mkdir -p "${target}/tools"
    curl --proto '=https' --tlsv1.2 -fsSL --retry 10 --retry-all-errors --retry-max-time 60 -o "${bin}.download" \
        "https://github.com/tailwindlabs/tailwindcss/releases/download/v{{tailwindcss_version}}/${asset}"
    if ! echo "${sum}  ${bin}.download" | shasum -a 256 --check --status -; then
        rm -f "${bin}.download"
        echo "${asset} v{{tailwindcss_version}} is not the file its pinned SHA-256 names." >&2
        exit 1
    fi
    chmod +x "${bin}.download"
    mv "${bin}.download" "$bin"

@_rustup_target +TARGETS:
    rustup target add {{TARGETS}}

# Run all formatting-related tasks
fmt: (_rustup_component "rustfmt") _install-comfort
    cargo fmt --all
    comfort --workspace --language rust
    comfort --workspace --language markdown

# Run all ci tasks.
[group('ci')]
ci: lint-ci fmt-ci test-ci docs-ci coverage-ci deny-ci insta-ci shear-ci vet-ci qual-ci

# Lint the code on CI.
[group('ci')]
lint-ci: (_rustup_component "clippy") _install_ci_matchers
    #!/usr/bin/env sh
    set -eu

    # `env!("CARGO_MANIFEST_DIR")` is resolved when the binary is compiled. With
    # a target directory shared between git worktrees, the binary that runs is
    # not always the one this worktree compiled, so the baked path can point at
    # a sibling worktree: fixtures and snapshots then resolve against the wrong
    # checkout. Read the variable at runtime instead, via
    # `jp_test::fixtures_dir()` or `std::env::var`, which stays correct wherever
    # the binary was built.
    #
    # Matches `option_env!` and the two-argument form too. A newline between the
    # macro's paren and the string would slip past this line-oriented check, but
    # `fmt-ci` collapses that spelling onto one line.
    if grep -rnE --include='*.rs' '(env|option_env)!\s*\(\s*"CARGO_MANIFEST_DIR"' crates .config/jp/tools; then
        echo "error: resolve the paths above at runtime, not at compile time" >&2
        exit 1
    fi

    # A `[[bin]]` carrying `test = false` is never built as a test harness, so a
    # `#[cfg(test)]` block inside one compiles nowhere and reports nothing: the
    # tests are absent from every run, and nothing says so.
    #
    # Libraries are `cargo shear --check-test-targets`, which `just shear` runs.
    # It skips binaries on purpose: a bin shares its source directory with the
    # package's library, so it cannot tell whose tests it is reading. Each bin
    # that opts out here declares no module of its own, which is what makes the
    # single-file read below sound.
    stray=$(cargo metadata --locked --no-deps --format-version=1 \
        | jq -r '.packages[].targets[]
                 | select(.test == false and .kind == ["bin"])
                 | .src_path' \
        | while IFS= read -r file; do grep -lE '#\[cfg\(test\)\]' "$file" || true; done)
    if [ -n "$stray" ]; then
        echo "$stray" | sed 's/^/error: tests that never run in /' >&2
        echo "error: the binaries above set 'test = false', so nothing builds their" >&2
        echo "error: tests. Move them into the crate's library, or drop the flag and" >&2
        echo "error: accept the extra test binary." >&2
        exit 1
    fi

    # `affected-crates` assumes that only crates under `crates/plugins/command/`,
    # `crates/internal/md-html-node`, and `.config/jp/tools` read files outside
    # their own crate directory, and selects them whenever `docs/` or `.jp/`
    # changes.
    # Any other crate that resolves paths above `CARGO_MANIFEST_DIR` would be
    # skipped on Windows PRs that only modify those external files. This check
    # matches `.rs` files that combine `CARGO_MANIFEST_DIR` with a `"../../`
    # string literal.
    escaping=$(grep -rlE --include='*.rs' '"(\.\./){2,}' crates .config/jp/tools \
        | grep -vE '^(crates/plugins/command/|crates/internal/md-html-node/|\.config/jp/tools/)' \
        | while IFS= read -r file; do grep -l 'CARGO_MANIFEST_DIR' "$file" || true; done)
    if [ -n "$escaping" ]; then
        echo "$escaping" | sed 's/^/error: reads outside its crate: /' >&2
        echo "error: \`just affected-crates\` only tracks external file reads for command" >&2
        echo "error: plugins, \`md-html-node\`, and \`.config/jp/tools\`. Move the test into" >&2
        echo "error: one of those, or update \`affected-crates\` and this check." >&2
        exit 1
    fi

    # Test code lives in test files, reached through one closing
    # `#[cfg(test)] mod tests;` per production file (W-0e0vd74). Neither rustc
    # nor clippy checks this, and rustqual's file-length rule miscounts a file
    # that breaks it.
    cargo run --quiet --locked --package test-layout

    cargo clippy --locked --workspace --all-targets --all-features --no-deps --profile=lint -- --deny warnings

    # `--all-features` and the workspace build both enable `jp_mcp/server`,
    # because `jp_cli` depends on it. Check `--lib` only so the
    # `dev-dependencies` self-dependency does not re-enable `server` while
    # verifying that the `client`-only build still compiles.
    cargo clippy --locked --package jp_mcp --lib --no-default-features --features client --no-deps --profile=lint -- --deny warnings

    # Verify `jp_plugin` compiles without its `client` feature (`jp` builds it
    # that way, while serving plugins enable `client`). Check `--lib` only so
    # the `dev-dependencies` self-dependency does not re-enable `client`.
    cargo clippy --locked --package jp_plugin --lib --no-deps --profile=lint -- --deny warnings

# Check structural code quality on CI.
#
# Runs `qual` (`crates/internal/qual`) to fail on any `rustqual` finding
# introduced since the merge base of `HEAD` and `BASE`, as well as any finding
# for an enforced rule in `.config/rustqual/qual.toml`. Pre-existing findings in
# non-enforced rules pass.
#
# When `BASE` is git's null object ID (sent by GitHub when a push creates a
# branch), `qual` skips the base comparison and checks only enforced rules.
#
# Emits `::error` workflow annotations to stdout and, when
# `$GITHUB_STEP_SUMMARY` is set, appends a Markdown summary with per-rule
# remediation guidance.
[group('ci')]
qual-ci BASE="origin/main": _install-rustqual _install_ci_matchers
    #!/usr/bin/env sh
    set -eu

    qual="cargo run {{quiet_flag}} --locked --package qual --"

    status=0
    $qual diff --base "{{BASE}}" --format github || status=$?

    # Exit code 1 means a failing verdict (still summarized below); exit codes
    # > 1 mean `qual` errored before producing a verdict.
    if [ "$status" -gt 1 ]; then
        echo "::error::qual could not compare the workspace against {{BASE}} (exit code $status)"
    elif [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
        # Reuses the base report cached by the first `qual diff` call above.
        $qual diff --base "{{BASE}}" --format markdown >> "$GITHUB_STEP_SUMMARY" || true
    fi

    exit "$status"

# Check code formatting on CI.
[group('ci')]
fmt-ci: (_rustup_component "rustfmt") _install_ci_matchers
    cargo fmt --all --check

# Check Rust doc-comment formatting on CI.
[group('ci')]
fmt-comments-ci: _install-comfort _install_ci_matchers
    comfort --check --workspace --language rust

# Check standalone Markdown formatting on CI.
[group('ci')]
fmt-markdown-ci: _install-comfort _install_ci_matchers
    comfort --check --workspace --language markdown

# Type-check the web UI's scripts on CI.
#
# Identical to the local recipe: `tsc` emits nothing either way, so there is no
# checking variant to switch to.
[group('ci')]
typecheck-js-ci: typecheck-js

# Test the code on CI.
#
# `SCOPE` selects the crates to test: `workspace` covers every member, and
# `packages` tests only the crates named with `-p` in `ARGS`. An unrecognised
# scope tests the full workspace. `ARGS` are passed on to `cargo nextest run`.
[group('ci')]
test-ci SCOPE="workspace" *ARGS: (_install "cargo-nextest@" + nextest_version) _install_ci_matchers
    # No target selection, matching `just test`; see the reasoning there.
    cargo nextest run --locked --cargo-profile=nextest --status-level=slow --failure-output=immediate-final {{ if SCOPE == "packages" { "--no-tests=warn" } else { "--workspace" } }} --no-fail-fast {{ARGS}}

# Test the crates affected by changes since `BASE` on CI.
#
# Resolves affected crates via `affected-crates` and runs `test-ci packages` on
# them. When `affected-crates` returns `all`, tests the full workspace. If no
# crates are affected, exits without running nextest. `ARGS` are passed on to
# `cargo nextest run`.
[group('ci')]
[script("bash")]
test-affected-ci BASE *ARGS:
    set -euo pipefail

    crates=$(just affected-crates "{{BASE}}")
    if [ "$crates" = all ]; then
        echo "Global build inputs changed; testing the full workspace."
        exec just test-ci workspace {{ARGS}}
    fi

    selection=()
    names=()
    for crate in $crates; do
        selection+=(-p "$crate")
        names+=("$crate")
    done

    if [ ${#selection[@]} -eq 0 ]; then
        echo "No crates affected; skipping tests."
        exit 0
    fi

    echo "Testing affected crates: ${names[*]}"
    exec just test-ci packages {{ARGS}} "${selection[@]}"

# List workspace crates affected by changes since `BASE`, one per line.
#
# Outputs the crates with modified files and all of their transitive workspace
# dependents.
#
# Prints `all` when the diff touches a workspace-wide build or test input: any
# `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.gitattributes`,
# `.config/insta.yaml`, `justfile`, or `.github/workflows/rust.yml`.
#
# Crates under `crates/plugins/command/`, `crates/internal/md-html-node`, and
# `.config/jp/tools` read repository files outside their own directory (enforced
# by `lint-ci`). Changes under `docs/`, `.jp/`, or
# `crates/plugins/command/vite/site/` select all of them (plus their
# dependents).
#
# Known non-crate paths that do not affect Rust tests (`.config/rustqual/`,
# `.config/supply-chain/`, other `.github/` files, `apps/`, `deny.toml`,
# `.clippy.toml`) are ignored. Any other path outside a crate prints `all`.
# Compares `BASE...HEAD`, so uncommitted changes are ignored.
[group('ci')]
[script("bash")]
affected-crates BASE="origin/main":
    set -euo pipefail

    meta=$(mktemp)
    trap 'rm -f "$meta"' EXIT
    cargo metadata --locked --format-version 1 > "$meta"

    # `cargo metadata` paths use backslashes on Windows; `git diff` always uses
    # forward slashes.
    git diff --name-only "{{BASE}}...HEAD" | jq -Rrn --slurpfile meta "$meta" '
        $meta[0] as $m
        | ($m.workspace_root | gsub("\\\\"; "/")) as $root
        | $m.workspace_members as $members
        | [$m.packages[]
            | select(.id as $id | $members | index($id))
            | {id, name,
               dir: (.manifest_path | gsub("\\\\"; "/") | ltrimstr($root + "/") | rtrimstr("/Cargo.toml"))}
          ] as $pkgs
        | ([$m.resolve.nodes[]
            | select(.id as $id | $members | index($id))
            | .id as $dependent
            | .deps[]
            | select(.pkg as $p | $members | index($p))
            | {dep: .pkg, dependent: $dependent}]
           | group_by(.dep)
           | map({key: .[0].dep, value: map(.dependent)})
           | from_entries) as $rdeps
        | def owner($f): [$pkgs[] | select(.dir as $d | $f == $d or ($f | startswith($d + "/")))]
                         | max_by(.dir | length) // null;
          def grow: . as $s
                    | ([$s[], ($s[] | $rdeps[.] // [] | .[])] | unique) as $n
                    | if ($n | length) == ($s | length) then $s else ($n | grow) end;
          [$pkgs[] | select(.dir | test("^crates/plugins/command/|^crates/internal/md-html-node$|^\\.config/jp/tools$")) | .id] as $readers
        | "(^|/)Cargo\\.(toml|lock)$|^(rust-toolchain\\.toml|\\.gitattributes|\\.config/insta\\.yaml|justfile|\\.github/workflows/rust\\.yml)$" as $global
        | "^(docs|\\.jp)/|^crates/plugins/command/vite/site/" as $read
        | "^(\\.config/(rustqual|supply-chain)/|\\.github/|apps/|deny\\.toml$|\\.clippy\\.toml$)" as $inert
        | [inputs | select(length > 0)] as $files
        | if any($files[]; test($global))
             or any($files[]; owner(.) == null and (test($read) or test($inert) | not))
          then "all"
          else ([$files[] | owner(.).id // empty]
                + (if any($files[]; test($read)) then $readers else [] end)
                | unique | grow
                | map(. as $id | $pkgs[] | select(.id == $id) | .name)
                | sort[])
          end
    '

# Check on CI that the site's own files are the ones `jp vite sync` writes from
# this checkout and its configuration.
#
# Runs `jp-vite`'s tests. `jp_site_is_synced` fails on a site file changed in
# `crates/plugins/command/vite/site/`, or a label vocabulary changed in
# `.jp/config.toml`, without `jp vite sync` run; the others check the site files
# the binary carries, which the Rust workflow doesn't test when only those
# files change. It builds `jp-vite` rather than `jp`, so the check doesn't pay
# for the whole workspace.
[group('ci')]
site-ci:
    cargo test --locked -p jp-vite

# Generate documentation on CI.
#
# `-D warnings` fails on every rustdoc warning, including those in crates that
# set `#![warn(rustdoc::all)]` in source: a source-level lint attribute
# overrides a per-lint `-D` flag on the command line, whereas `-D warnings`
# still promotes the warning to an error. The `cargo_check` tool runs
# `cargo doc` with the same flags; keep the two in sync.
#
# `-Zrustdoc-mergeable-info` instructs each crate's rustdoc to write its search
# index fragment to a separate directory, which cargo merges once at the end.
# Without this flag, every crate rewrites the shared index under a lock,
# serializing doc builds and slowing down as the index grows
# (rust-lang/rust#146895). Requires nightly cargo.
[group('ci')]
docs-ci: _install_ci_matchers
    #!/usr/bin/env sh
    set -eu

    export RUSTDOCFLAGS="-D warnings -D rustdoc::broken-intra-doc-links -D rustdoc::invalid-codeblock-attributes -D rustdoc::invalid-html-tags -D rustdoc::invalid-rust-codeblocks -D rustdoc::bare-urls -D rustdoc::unescaped-backticks -D rustdoc::redundant-explicit-links"
    cargo doc --locked --workspace --profile=docs --all-features --keep-going --document-private-items --no-deps -Zrustdoc-mergeable-info

# Generate code coverage on CI.
#
# `--no-report` turns off the cleanup `cargo llvm-cov` otherwise does before a
# run, so workspace test binaries restored from the cache stay in `target/`. A
# crate whose build hash changed (a new dependency, say) gets a new binary next
# to the stale one, and the report counts the stale binary's regions, mapped
# onto the new source, as uncovered. The `cargo clean` below removes the
# workspace crates' artifacts and keeps the cached dependencies.
#
# It is `cargo clean`, not `cargo llvm-cov clean --workspace`: the latter cleans
# only the `dev` profile's directory, and these builds use `coverage`.
#
# `--branch` adds branch coverage (`BRDA` records), which is nightly-only.
[group('ci')]
coverage-ci: _coverage-setup _install_ci_matchers
    cargo clean --locked --workspace --profile=coverage --target-dir=target/llvm-cov-target
    cargo llvm-cov --locked --branch --no-cfg-coverage --no-cfg-coverage-nightly --cargo-profile=coverage --no-report nextest
    cargo llvm-cov --locked --branch --no-cfg-coverage --no-cfg-coverage-nightly --profile=coverage --no-report --doc
    cargo llvm-cov report --branch --doctests --lcov --output-path lcov.info --profile=coverage --ignore-filename-regex '{{coverage_ignore}}'

_coverage-setup: (_rustup_component "llvm-tools") _install-llvm-cov (_install "cargo-nextest@" + nextest_version + " cargo-expand@" + expand_version)

# cargo-llvm-cov disables the QuickInstall strategy in its binstall metadata,
# so `--only-signed` can never be satisfied. Install separately without it.
@_install-llvm-cov: _install-binstall
    just _retry cargo binstall {{quiet_flag}} --locked --disable-telemetry --no-confirm cargo-llvm-cov@{{llvm_cov_version}} >&2

# Check for security vulnerabilities on CI.
[group('ci')]
deny-ci: (_install "cargo-deny@" + deny_version) _install_ci_matchers
    cargo deny check -A index-failure --hide-inclusion-graph

# Validate insta snapshots on CI.
[group('ci')]
insta-ci: _insta-ci-setup
    cargo insta test --check --unreferenced=auto

_insta-ci-setup: (_install "cargo-nextest@" + nextest_version + " cargo-insta@" + insta_version + " cargo-expand@" + expand_version)

# Check for unused dependencies on CI.
#
# `--deny-warnings` is what makes the run fail on them. Every cargo-shear
# diagnostic bar three is a warning, and a warning alone exits 0, which would
# leave the `test` / `doctest` mismatches advisory: a test added to a library
# that opted out would never run, and CI would stay green over it. The flag also
# promotes unlinked files, empty files, unused optional dependencies, and the
# redundant-ignore reports to failures.
#
# `SCOPE` selects how deeply sources are read: `source` checks the code as
# written, `expand` expands macros first, so a dependency used only inside a
# macro's output counts as used. Expanding compiles every crate. An
# unrecognised scope expands.
[group('ci')]
shear-ci SCOPE="expand": (_install "cargo-expand@" + expand_version)
    @just shear {{ if SCOPE == "source" { "" } else { "--expand" } }} --deny-warnings

# Verify supply-chain audits on CI.
[group('ci')]
vet-ci: (_install "cargo-vet@" + vet_version)
    cargo vet --locked

# Lint the browser crates for `wasm32-unknown-unknown` on CI.
#
# A browser crate sets `[package.metadata.jp] wasm = true`. `lint-ci` lints the
# same crates for the host.
[group('ci')]
lint-web-ci: (_rustup_target "wasm32-unknown-unknown") _install_ci_matchers
    #!/usr/bin/env sh
    set -eu
    packages=$(just _browser-crates | sed 's/^/--package=/' | tr '\n' ' ')
    if [ -z "$packages" ]; then
        echo "No browser crates to lint."
        exit 0
    fi
    cargo clippy --locked --target wasm32-unknown-unknown --all-targets $packages -- --deny warnings

# Run the browser crates' browser tests in a headless browser on CI.
#
# `wasm-bindgen-test-runner` drives the browser whose WebDriver a variable
# names: `CHROMEDRIVER`, `GECKODRIVER`, `SAFARIDRIVER`, or `MSEDGEDRIVER`
# (or its `_REMOTE` form). Without one, this uses Chrome, which CI runs, when
# `chromedriver` is on the `PATH`; otherwise the runner takes the first of
# `geckodriver`, `safaridriver`, and `chromedriver` it finds on the `PATH`.
# `.config/webdriver/run` runs `phone*.rs` tests in Chrome mobile emulation
# and skips them when Chrome is unavailable.
[group('ci')]
test-web-ci: (_rustup_target "wasm32-unknown-unknown") _install-wasm-bindgen
    #!/usr/bin/env sh
    set -eu
    packages=$(just _browser-crates | sed 's/^/--package=/' | tr '\n' ' ')
    if [ -z "$packages" ]; then
        echo "No browser crates to test."
        exit 0
    fi
    named=$(env | grep -E '^(GECKO|SAFARI|CHROME|MSEDGE)DRIVER(_REMOTE)?=' || true)
    if [ -z "$named" ] && command -v chromedriver >/dev/null 2>&1; then
        CHROMEDRIVER=$(command -v chromedriver)
        export CHROMEDRIVER
    fi
    # Pass the runner as an array so spaces in the checkout path are preserved;
    # Cargo splits string runners on whitespace.
    cargo --config "target.wasm32-unknown-unknown.runner=['sh', '{{justfile_directory()}}/.config/webdriver/run']" \
        test --locked --target wasm32-unknown-unknown --test '*' $packages

# Build every browser UI bundle on CI.
[group('ci')]
build-web-ci:
    #!/usr/bin/env sh
    set -eu
    for manifest in crates/plugins/command/*/ui/Cargo.toml; do
        [ -f "$manifest" ] || continue
        just build-ui "$(basename "$(dirname "$(dirname "$manifest")")")"
    done

# The workspace's browser crates, one per line: those whose `Cargo.toml` sets
# `[package.metadata.jp] wasm = true`.
_browser-crates:
    @cargo metadata --locked --no-deps --format-version=1 \
        | jq -r '.packages[] | select(.metadata.jp.wasm == true) | .name'

@_install_ci_matchers:
    echo "::add-matcher::.github/matchers.json"

[working-directory: 'docs']
@_docs CMD="dev --host --allowedHosts" *FLAGS: _docs-install
    yarn vitepress {{CMD}} {{FLAGS}}

# cargo-binstall retries each request three times, 200ms apart, so a network
# outage longer than a second fails the crates.io index lookup and aborts the
# install.
#
# cargo-binstall logs to stdout, so redirect output to stderr to avoid polluting
# recipes that capture stdout (such as `just build-changelog > change-log.md`).
# `_install-binstall` redirects its output for the same reason.
@_install +CRATES: _install-binstall
    just _retry cargo binstall {{quiet_flag}} --locked --disable-telemetry --no-confirm --only-signed {{CRATES}} >&2

# Run COMMAND, retrying on failure up to 3 attempts with linear backoff.
#
# Uses positional arguments (`"$@"`) so arguments containing spaces or shell
# metacharacters are passed unchanged.
[positional-arguments]
[script("bash")]
_retry +COMMAND:
    set -euo pipefail

    attempt=1
    until "$@"; do
        if [ "$attempt" -ge 3 ]; then
            echo "Giving up after $attempt attempts: $*" >&2
            exit 1
        fi
        echo "Attempt $attempt failed; retrying in $((attempt * 2))s: $*" >&2
        sleep $((attempt * 2))
        attempt=$((attempt + 1))
    done

_install-jp *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp >/dev/null 2>&1; then
        echo "Skipping jp rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/jp_cli {{args}}

# Build and install the `jp-tools` binary that `serve-tools` runs for local MCP
# tools. Recipes that invoke local tools (e.g. `git_status`) depend on this so a
# stale binary doesn't return `Unknown tool` for a tool added in the checkout.
_install-tools *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-tools >/dev/null 2>&1; then
        echo "Skipping jp-tools rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path .config/jp/tools --debug {{args}}

# Build and install the `jp-ticket` command plugin that backs `jp ticket`.
#
# The plugin is not in the published registry, so `jp` picks it up from `$PATH`
# (`plugins.command.ticket.run` in `.jp/config.toml` approves it).
_install-ticket *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-ticket >/dev/null 2>&1; then
        echo "Skipping jp-ticket rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/plugins/command/ticket --debug {{args}}

# Build and install the `jp-rfd` command plugin that backs `jp rfd`.
#
# The plugin is not in the published registry, so `jp` picks it up from `$PATH`
# (`plugins.command.rfd.run` in `.jp/config.toml` approves it).
_install-rfd *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-rfd >/dev/null 2>&1; then
        echo "Skipping jp-rfd rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/plugins/command/rfd --debug {{args}}

# Build and install the `jp-vite` command plugin that backs `jp vite`.
#
# The plugin is not in the published registry, so `jp` picks it up from `$PATH`
# (`plugins.command.vite.run` in `.jp/config.toml` approves it).
_install-vite *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-vite >/dev/null 2>&1; then
        echo "Skipping jp-vite rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/plugins/command/vite --debug {{args}}

# Build and install the `jp-wiki` command plugin that backs `jp wiki`.
#
# The plugin is not in the published registry, so `jp` picks it up from `$PATH`
# (`plugins.command.wiki.run` in `.jp/config.toml` approves it).
_install-wiki *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-wiki >/dev/null 2>&1; then
        echo "Skipping jp-wiki rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/plugins/command/wiki --debug {{args}}

# Build and install the `jp-serve-chat` command plugin that backs `jp serve
# chat`.
#
# The plugin is not in the published registry, so `jp` picks it up from `$PATH`;
# the machine running the bridge approves it with
# `plugins.command.serve-chat.run = "allow"`.
_install-serve-chat *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v jp-serve-chat >/dev/null 2>&1; then
        echo "Skipping jp-serve-chat rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/plugins/command/serve-chat --debug {{args}}

# Install the four plugins the site needs, from this checkout.
#
# `jp vite serve` refuses to trust the RFD, ticket, and wiki pages unless `jp
# ticket`, `jp rfd`, and `jp wiki` were built from the same site files as `jp
# vite`, so the four are rebuilt together.
_install-site-plugins:
    #!/usr/bin/env sh
    set -eu
    JP_INSTALL=1 just _install-ticket
    JP_INSTALL=1 just _install-rfd
    JP_INSTALL=1 just _install-wiki
    JP_INSTALL=1 just _install-vite

# Build the `jp-serve-web` command plugin into JP's plugin directory.
_install-serve-web: (_install-registry-plugin "serve-web")

# Build a registry command plugin, `jp-<PLUGIN>`, into JP's plugin directory.
#
# Uses `cargo build` and overwrites the binary in JP's plugin directory rather
# than `cargo install` into `~/.cargo/bin`. A registry plugin may already have a
# released build in the plugin directory, and `jp` refuses to run a plugin when
# two binaries with the same name exist on `$PATH` and in the plugin directory.
# Overwriting the plugin directory copy lets the local checkout replace an
# installed release.
#
# PROFILE is the cargo profile to build with (defaults to `dev`).
#
# Deliberately ignores `JP_NO_INSTALL`: that variable exists to stop recipes from
# rebuilding `jp` itself, and this recipe's only job is to build the plugin.
_install-registry-plugin PLUGIN PROFILE="dev":
    #!/usr/bin/env sh
    set -eu

    # Mirrors `jp_workspace::user_data_dir`.
    if [ -n "${JP_USER_DATA_DIR:-}" ]; then
        data="$JP_USER_DATA_DIR"
    elif [ -n "${XDG_DATA_HOME:-}" ]; then
        data="$XDG_DATA_HOME/jp"
    elif [ "$(uname -s)" = "Darwin" ]; then
        data="$HOME/Library/Application Support/jp"
    else
        data="$HOME/.local/share/jp"
    fi

    bin="jp-{{PLUGIN}}"
    cargo build {{quiet_flag}} --locked --package "$bin" --profile "{{PROFILE}}"

    # Cargo writes the `dev` profile to `debug/`, and every other to its name.
    case "{{PROFILE}}" in
        dev) out=debug ;;
        *) out="{{PROFILE}}" ;;
    esac

    dir="$data/plugins/command"
    mkdir -p "$dir"
    target=$(cargo metadata --format-version 1 | jq -r .target_directory)

    # Copy beside the target and rename, so replacing the binary of a server
    # that's still running can't fail on a busy file.
    cp "$target/$out/$bin" "$dir/.$bin.new"
    chmod 755 "$dir/.$bin.new"
    mv -f "$dir/.$bin.new" "$dir/$bin"
    echo "Installed $bin to $dir" >&2

# Build and install the `bookworm` MCP server.
_install-bookworm *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v bookworm >/dev/null 2>&1; then
        echo "Skipping bookworm rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/contrib/bookworm {{args}}

# Build and install `rustqual`, the structural quality analyser.
#
# Built from source rather than `_install`: rustqual publishes no release
# binaries (every tag from v0.4.2 to v1.8.2 has zero assets), declares no
# `[package.metadata.binstall]`, and is absent from quickinstall, so
# `cargo binstall --only-signed` has nothing to resolve.
#
# `cargo install` is a sub-second no-op once the pinned version is present, so
# this is safe to depend on from every recipe. A version bump reinstalls
# without needing `JP_INSTALL=1`, unlike the path-installed tools below.
_install-rustqual *args:
    cargo install {{quiet_flag}} --locked rustqual@{{rustqual_version}} {{args}}

_install-comfort *args:
    #!/usr/bin/env sh
    set -eu
    if [ -z "${JP_INSTALL:-}" ] && command -v comfort >/dev/null 2>&1; then
        echo "Skipping comfort rebuild (set JP_INSTALL=1 to rebuild); using the installed binary." >&2
        exit 0
    fi
    cargo install {{quiet_flag}} --locked --path crates/contrib/comfort {{args}}

# The upstream installer downloads the release archive with `curl --retry`,
# which only retries timeouts and transient HTTP errors, not refused
# connections. Retry the whole installer so transient connection errors to
# GitHub do not fail the job.
#
# Save the installer to a file before running it. Piping `curl` directly into
# `sh` passes an empty script on download failure, causing `sh` to exit 0.
[unix]
_install-binstall:
    #!/usr/bin/env sh
    set -eu

    # Any installed version is fine locally. CI restores `~/.cargo/bin` from
    # cache, so require an exact match against `binstall_version` there.
    if command -v cargo-binstall >/dev/null 2>&1 \
        && { [ -z "${CI:-}" ] || [ "$(cargo-binstall -V)" = "{{binstall_version}}" ]; }; then
        exit 0
    fi

    installer=$(mktemp)
    trap 'rm -f "$installer"' EXIT

    curl -L --proto '=https' --tlsv1.2 -sSf --retry 10 --retry-all-errors --retry-max-time 60 -o "$installer" \
        https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh

    just _retry env BINSTALL_VERSION={{binstall_version}} sh "$installer" >&2

# Download the release archive for `binstall_version` and unpack it with
# Windows' built-in `tar.exe` instead of running an installer script from
# cargo-binstall's `main` branch. The PowerShell installer fails when
# `powershell.exe` is launched from PowerShell 7 via another process (as in CI)
# because it inherits PowerShell 7's module path and cannot find
# `New-TemporaryFile`.
[windows]
[script("bash")]
_install-binstall:
    set -euo pipefail

    # See the Unix recipe for why only CI requires `binstall_version`.
    if command -v cargo-binstall >/dev/null 2>&1 \
        && { [ -z "${CI:-}" ] || [ "$(cargo-binstall -V)" = "{{binstall_version}}" ]; }; then
        exit 0
    fi

    dir=$(mktemp -d)
    trap 'cd / && rm -rf "$dir"' EXIT
    cd "$dir"

    asset="cargo-binstall-$(uname -m)-pc-windows-msvc.zip"
    curl -L --proto '=https' --tlsv1.2 -sSf --retry 10 --retry-all-errors --retry-max-time 60 -o "$asset" \
        "https://github.com/cargo-bins/cargo-binstall/releases/download/v{{binstall_version}}/$asset"

    # Git Bash's own `tar` is GNU tar, which cannot read a zip archive.
    "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$asset" >&2

    ./cargo-binstall.exe --self-install >&2 \
        || ./cargo-binstall.exe -y --force "cargo-binstall@{{binstall_version}}" >&2

[working-directory: 'docs']
@_docs-install:
    yarn install --immutable

@_rustup_component +COMPONENTS:
    rustup component add {{COMPONENTS}}

# Internal: resolve a conversation by title.
#
# Looks up an active conversation whose title equals TITLE. If found and the
# caller is on a TTY, prompts the user for [c]ontinue / [n]ew (archive old) /
# [q]uit. Outputs one of:
#
#   CONTINUE <id>   - caller should resume this conversation
#   ARCHIVE <id>    - caller should archive this id and start fresh
#   NEW             - no existing match, just start fresh
#   QUIT            - caller should exit cleanly
#
# The caller archives the conversation with `jp conversation archive
# --no-confirm`, because choosing [n]ew already confirmed it. A failed archive
# stops the caller, so it never starts a second conversation with the same
# title.
[no-exit-message]
[private]
_resolve-conversation TITLE:
    #!/usr/bin/env sh
    set -eu

    existing=$(jp -F json conversation ls 2>/dev/null \
        | jq -r --arg t "{{TITLE}}" 'first(.[] | select(.title == $t) | .id) // empty' \
        2>/dev/null \
        || true)

    if [ -z "$existing" ]; then
        echo "NEW"
        exit 0
    fi

    if [ -r /dev/tty ] && [ -w /dev/tty ]; then
        printf "Found existing conversation %s titled '%s'.\n" "$existing" "{{TITLE}}" > /dev/tty
        printf "  [c]ontinue / [n]ew (archive old) / [q]uit: " > /dev/tty
        IFS= read -r choice < /dev/tty
    else
        choice=c
    fi

    case "$choice" in
        ""|c|C) echo "CONTINUE $existing" ;;
        n|N)    echo "ARCHIVE $existing" ;;
        q|Q)    echo "QUIT" ;;
        *)      echo "Unknown choice '$choice'; aborting." >&2; exit 1 ;;
    esac

# Internal: report whether the working tree holds the given PR's code.
#
# Resolves the PR head sha from refs/pull/N/head on the dcdpr/jp remote (no gh
# needed) and compares it to local HEAD. Outputs one of:
#
#   LOCAL <sha>   - HEAD is the PR head and the tree is clean
#   DIRTY <sha>   - HEAD is the PR head but the tree has uncommitted changes
#   REMOTE        - tree doesn't match the PR, or the head can't be resolved
#
# Callers inject the result into the prompt so the assistant knows whether to
# prefer the local fs_*/git_* tools over the slower github_* ones.
[no-exit-message]
[private]
_pr-checkout-state NNN:
    #!/usr/bin/env sh
    set -eu

    remote=$(git remote -v 2>/dev/null | awk '/dcdpr\/jp/ {print $1; exit}')
    remote=${remote:-origin}

    head_sha=$(git ls-remote "$remote" "refs/pull/{{NNN}}/head" 2>/dev/null \
        | awk '{print $1; exit}')

    [ -n "$head_sha" ] || { echo "REMOTE"; exit 0; }
    [ "$head_sha" = "$(git rev-parse HEAD 2>/dev/null || true)" ] \
        || { echo "REMOTE"; exit 0; }

    if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
        echo "DIRTY $head_sha"
    else
        echo "LOCAL $head_sha"
    fi

# Internal: look up a Bear note (or notes) by tag.
#
# Resolves `bear://search/?tag=TAG` against the local Bear database. Archived
# notes are excluded: they're kept for reference, not for feeding into a
# session. Outputs one of:
#
#   FOUND <bear-uri>   - at least one note matched; caller should attach URI
#   EDIT               - no notes matched; caller should add `--edit`
#   CONTINUE           - no notes matched; caller should skip notes silently
#   QUIT               - caller should exit cleanly
#
# Resolution uses `jp attachment print`, which is read-only and stateless.
[no-exit-message]
[private]
_bear-note TAG:
    #!/usr/bin/env sh
    set -eu

    uri="bear://search/?tag={{TAG}}&exclude_archived=true"
    if jp attachment print "$uri" 2>/dev/null | grep -q .; then
        echo "FOUND $uri"
        exit 0
    fi

    if [ -r /dev/tty ] && [ -w /dev/tty ]; then
        printf "No Bear note tagged '%s' found.\n" "{{TAG}}" > /dev/tty
        printf "  [c]ontinue without note / [e]dit prompt inline / [q]uit: " > /dev/tty
        IFS= read -r ans < /dev/tty
    else
        ans=c
    fi

    case "$ans" in
        ""|c|C) echo "CONTINUE" ;;
        e|E)    echo "EDIT" ;;
        q|Q)    echo "QUIT" ;;
        *)      echo "Unknown choice '$ans'; aborting." >&2; exit 1 ;;
    esac

# Internal: shape a recipe's `*ARGS` and a default prompt MSG into a single
# `args` string that the recipe forwards to `jp query`.
#
# Resolves four shapes (in this order):
#
#   1. ARGS starts with a single `-- text` arg: pass-through. The user
#      supplied their own prompt; don't double up with MSG.
#   2. ARGS starts with a flag (-X) and doesn't contain `--`: the user is
#      passing jp flags only, so append `-- $MSG` to make MSG the prompt.
#   3. ARGS is non-empty free-form text: use MSG as preamble, ARGS as extra
#      context (separated by `\n\n Here is additional context: `).
#   4. ARGS is empty: use MSG alone.
#
# In every shape the free-text message is placed after a `--` so `jp query`
# treats it as the positional query, never as flags. Without this guard, a
# preceding option (e.g. `--edit`) word-split next to the message would swallow
# its first token as the option's value.
#
# Prints the resulting `args` string to stdout with no trailing newline.
# Callers use it as: `args=$(just _shape-args "$msg" "$@")`.
[no-exit-message]
[private]
[positional-arguments]
_shape-args MSG *ARGS:
    #!/usr/bin/env sh
    set -eu

    msg="$1"; shift

    starts_with() { case ${2-} in "$1"*) true;; *) false;; esac; }
    contains()    { case ${2-} in *"$1"*) true;; *) false;; esac; }

    args="$*"
    if starts_with "-- " "$@"; then
        :
    elif starts_with "-" "$@" && ! contains "-- " "$@"; then
        args="$* -- $msg"
    elif [ -n "$args" ]; then
        args="-- $msg\n\n Here is additional context: $args"
    else
        args="-- $msg"
    fi

    printf '%s' "$args"
