import { lineRange } from '../lines.mjs'

// Pure source-explorer helpers (file tree construction, ancestor paths, and
// line selection) shared between build and browser code.

// Build a nested directory tree from sorted workspace-relative file paths.
// Directories sort before files alphabetically within each folder.
export function treeOf(files) {
    const root = { name: '', path: '', children: [] }
    const directories = new Map([['', root]])
    const directory = (path) => {
        const known = directories.get(path)
        if (known) return known

        const slash = path.lastIndexOf('/')
        const made = { name: path.slice(slash + 1), path, children: [] }
        directories.set(path, made)
        directory(slash < 0 ? '' : path.slice(0, slash)).children.push(made)

        return made
    }

    for (const file of files) {
        const slash = file.lastIndexOf('/')
        directory(slash < 0 ? '' : file.slice(0, slash)).children.push({
            name: file.slice(slash + 1),
            path: file,
            children: null,
        })
    }

    for (const { children } of directories.values()) {
        children.sort((a, b) => {
            if ((a.children === null) !== (b.children === null)) return a.children === null ? 1 : -1
            return a.name < b.name ? -1 : a.name > b.name ? 1 : 0
        })
    }

    return root
}

// Look up the tree node at workspace-relative `path` (returning `tree` for
// `''`), or `null` if absent.
export function nodeAt(tree, path) {
    if (path === '') return tree

    let node = tree
    for (const name of path.split('/')) {
        node = node.children?.find(child => child.name === name) ?? null
        if (!node) return null
    }

    return node
}

// Return ancestor directory paths of `path` from outermost to innermost,
// excluding the root (e.g. `['a', 'a/b']` for `'a/b/c.rs'`).
export function parentsOf(path) {
    const parts = path.split('/').slice(0, -1)

    return parts.map((_, index) => parts.slice(0, index + 1).join('/'))
}

// Parse a URL hash into a clamped 1-based `[start, end]` line range for a file
// of `count` lines, or `null` if invalid.
export function selectedLines(hash, count) {
    const range = lineRange(hash.replace(/^#/, ''))
    if (!range) return null

    const [start, end] = range
    if (start < 1 || end < start || start > count) return null

    return [start, Math.min(end, count)]
}
