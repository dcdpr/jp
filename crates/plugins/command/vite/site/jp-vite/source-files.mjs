import { execFileSync } from 'node:child_process'
import { lstatSync, readFileSync, realpathSync } from 'node:fs'
import { resolve, sep } from 'node:path'

import { SRC_DIR } from './settings.mjs'

// Eligibility and reading of workspace files for the source explorer.
//
// A file is eligible if git tracks it as a regular file and no `source.exclude`
// glob matches it. Untracked files and tracked symlinks are excluded so
// secrets, build artifacts, and out-of-workspace targets are never served. A
// directory is eligible if it contains at least one eligible file.
//
// The dev middleware, static build, and link rewriter all query `eligibleFiles`
// so they agree on the served file set.

// Extract source explorer settings with defaults applied.
export function sourceSettings(settings) {
    const source = settings.source ?? {}

    return {
        enable: source.enable ?? true,
        publish: source.publish ?? false,
        exclude: source.exclude ?? [],
    }
}

// Resolve the workspace root from `settings.site` and `srcDir`.
export function workspaceRoot(settings, srcDir = SRC_DIR) {
    if (settings.site === '.') return srcDir

    return resolve(srcDir, ...settings.site.split('/').map(() => '..'))
}

// Compile a workspace-relative glob into a `RegExp`. `*` and `?` match within
// one path segment, `**` matches across segments, and `**/` also matches zero
// segments (so `crates/**/fixtures/**` matches `crates/fixtures/a`).
function globPattern(glob) {
    let source = ''
    for (let index = 0; index < glob.length; index++) {
        const char = glob[index]
        if (char === '*' && glob[index + 1] === '*') {
            index++
            if (glob[index + 1] === '/') {
                index++
                source += '(?:.*/)?'
            } else {
                source += '.*'
            }
        } else if (char === '*') {
            source += '[^/]*'
        } else if (char === '?') {
            source += '[^/]'
        } else {
            source += char.replace(/[\\^$.+()[\]{}|]/g, '\\$&')
        }
    }

    return new RegExp(`^${source}$`)
}

// Return a predicate testing whether a workspace-relative path matches any glob
// in `globs`.
export function excluder(globs) {
    const patterns = globs.map(globPattern)

    return path => patterns.some(pattern => pattern.test(path))
}

// Parse regular file paths from `git ls-files --stage -z` output
// (`<mode> <object> <stage>\t<path>\0`). Symlinks (`120000`) and submodules
// (`160000`) are omitted, and merge-conflict entries are deduplicated.
export function regularFiles(listing) {
    const files = new Set()
    for (const entry of listing.split('\0')) {
        const tab = entry.indexOf('\t')
        if (tab < 0) continue

        const mode = entry.slice(0, entry.indexOf(' '))
        if (mode === '100644' || mode === '100755') files.add(entry.slice(tab + 1))
    }

    return [...files]
}

// List git-tracked regular files under `root` as workspace-relative paths.
// Returns `[]` if git is unavailable or `root` is outside a work tree.
function trackedFiles(root) {
    try {
        return regularFiles(execFileSync('git', ['ls-files', '--cached', '--stage', '-z'], {
            cwd: root,
            encoding: 'utf-8',
            maxBuffer: 1024 * 1024 * 1024,
            stdio: ['ignore', 'pipe', 'ignore'],
            windowsHide: true,
        }))
    } catch {
        return []
    }
}

// Filter `tracked` paths by `exclude` globs and collect all ancestor
// directories (with `''` for the workspace root).
export function eligibleOf(tracked, exclude) {
    const excluded = excluder(exclude)
    const files = new Set(tracked.filter(path => !excluded(path)))
    const dirs = new Set()

    for (const file of files) {
        let dir = file
        while (dir !== '') {
            const slash = dir.lastIndexOf('/')
            dir = slash < 0 ? '' : dir.slice(0, slash)
            if (dirs.has(dir)) break
            dirs.add(dir)
        }
    }

    return { files, dirs }
}

// Cache lifetime for the git file listing (ms): avoids repeated git calls
// within one page render while picking up newly staged files on refresh.
const LISTING_AGE = 2000

// Cached eligible-file listing keyed by root and exclude globs.
let listed = null

// Return `{ files, dirs }` of eligible workspace paths, cached briefly by root
// and exclude globs.
export function eligibleFiles(settings, root = workspaceRoot(settings)) {
    const { exclude } = sourceSettings(settings)
    const key = JSON.stringify([root, exclude])
    const now = Date.now()
    if (listed && listed.key === key && now - listed.at < LISTING_AGE) return listed.eligible

    const eligible = eligibleOf(trackedFiles(root), exclude)
    listed = { key, at: now, eligible }

    return eligible
}

// Number of leading bytes inspected for NUL bytes to detect binary files.
const SNIFFED_SIZE = 8192

// Maximum file size (bytes) rendered in the source explorer; larger files show
// a size notice instead.
export const MAX_SHOWN_SIZE = 2 * 1024 * 1024

// Read an eligible workspace file from the working tree under `root`:
//
// - `{ size, text }` for a UTF-8 text file
// - `{ size, binary: true }` if a NUL byte appears in the first 8,192 bytes
// - `{ size, large: true }` if the file exceeds `MAX_SHOWN_SIZE`
// - `null` if the path is missing, not a regular file, or resolves outside
//   `root` (e.g. deleted or replaced by a symlink in the working tree)
export function readSource(root, path) {
    const file = resolve(root, path)
    try {
        const stat = lstatSync(file)
        if (!stat.isFile()) return null
        if (!realpathSync(file).startsWith(realpathSync(root) + sep)) return null
        if (stat.size > MAX_SHOWN_SIZE) return { size: stat.size, large: true }

        const bytes = readFileSync(file)
        if (bytes.subarray(0, SNIFFED_SIZE).includes(0)) return { size: bytes.length, binary: true }

        return { size: bytes.length, text: bytes.toString('utf-8') }
    } catch {
        return null
    }
}

// Split `text` into lines, stripping a single trailing empty line after a final
// newline.
export function splitLines(text) {
    const lines = text.split(/\r?\n/)
    if (lines.at(-1) === '') lines.pop()

    return lines
}
