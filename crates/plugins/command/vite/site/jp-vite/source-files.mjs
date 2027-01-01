import { execFileSync } from 'node:child_process'
import { lstatSync, readFileSync, realpathSync } from 'node:fs'
import { resolve, sep } from 'node:path'

import { SRC_DIR } from './settings.mjs'

// The workspace files the source explorer serves and publishes.
//
// A file is eligible when git tracks it as a regular file and no
// `source.exclude` glob matches it. Untracked files never are, whatever the
// ignore rules say, so a secret or a build artifact in the working tree stays
// out of the site. A tracked symlink isn't either: it could lead out of the
// workspace. A directory is eligible when it holds an eligible file.
//
// The dev server's endpoint, the static build, and the rule that rewrites links
// all ask `eligibleFiles`, so they agree on what the explorer has.

// The explorer's settings, with the defaults of a snapshot that has none.
export function sourceSettings(settings) {
    const source = settings.source ?? {}

    return {
        enable: source.enable ?? true,
        publish: source.publish ?? false,
        exclude: source.exclude ?? [],
    }
}

// The workspace root: `settings.site` names the source directory relative to
// it, so it is as many directories above `srcDir` as that path has parts.
export function workspaceRoot(settings, srcDir = SRC_DIR) {
    if (settings.site === '.') return srcDir

    return resolve(srcDir, ...settings.site.split('/').map(() => '..'))
}

// `glob` as a pattern for a whole workspace-relative path. `*` and `?` match
// within one path component, `**` matches across them, and `**/` also matches
// no component at all, so `crates/**/fixtures/**` covers `crates/fixtures/a`.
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

// A function saying whether one of `globs` matches a workspace-relative path.
export function excluder(globs) {
    const patterns = globs.map(globPattern)

    return path => patterns.some(pattern => pattern.test(path))
}

// The regular files in `listing`, the output of `git ls-files --stage -z`: one
// `<mode> <object> <stage>\t<path>` entry per file, ending in a NUL. A symlink
// (`120000`) or a submodule (`160000`) is left out, and a file in a merge
// conflict, which has an entry per side, is named once.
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

// The files git tracks below `root` as regular files, relative to it. Without
// git, or outside a work tree, there are none.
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

// The eligible files among `tracked`, and every directory holding one, the
// workspace root as `''`: `{ files, dirs }`, both sets of workspace-relative
// paths.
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

// How long a listing of the eligible files is reused, in milliseconds: long
// enough that rendering a page asks git once, short enough that a file staged
// with `git add` shows on the next refresh.
const LISTING_AGE = 2000

// The last listing, with the root and globs it was made for.
let listed = null

// The eligible files of the workspace, as `eligibleOf` gives them.
export function eligibleFiles(settings, root = workspaceRoot(settings)) {
    const { exclude } = sourceSettings(settings)
    const key = JSON.stringify([root, exclude])
    const now = Date.now()
    if (listed && listed.key === key && now - listed.at < LISTING_AGE) return listed.eligible

    const eligible = eligibleOf(trackedFiles(root), exclude)
    listed = { key, at: now, eligible }

    return eligible
}

// How much of a file is read to tell text from binary, in bytes.
const SNIFFED_SIZE = 8192

// The largest file the explorer shows, in bytes. A larger one, such as a
// recorded fixture, would make a page of tens of thousands of rows.
export const MAX_SHOWN_SIZE = 2 * 1024 * 1024

// The eligible file at `path`, read from the working tree below `root`:
//
// - `{ size, text }` for a text file,
// - `{ size, binary: true }` for one with a NUL in its first 8,192 bytes,
// - `{ size, large: true }` for one above `MAX_SHOWN_SIZE`, or
// - `null` when the working tree has no regular file there inside the
//   workspace: git tracks a file that was since deleted, replaced by a symlink,
//   or moved below a symlinked directory.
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

// The lines of `text`. A file ending in a newline has no line after it.
export function splitLines(text) {
    const lines = text.split(/\r?\n/)
    if (lines.at(-1) === '') lines.pop()

    return lines
}
