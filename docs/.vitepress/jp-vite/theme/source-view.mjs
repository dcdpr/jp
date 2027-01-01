import { lineRange } from '../lines.mjs'

// The parts of the source explorer that don't need a page: the file tree, the
// directories above a path, and the lines a fragment selects.
//
// No Node imports, so the browser can use it too.

// `files`, sorted workspace-relative paths, as a tree: the root directory, each
// directory as `{ name, path, children }` and each file as `{ name, path,
// children: null }`. A directory lists its directories first, then its files,
// each by name.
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

// The file or directory at `path` in `tree`, the root for `''`; `null` when
// the tree has none there.
export function nodeAt(tree, path) {
    if (path === '') return tree

    let node = tree
    for (const name of path.split('/')) {
        node = node.children?.find(child => child.name === name) ?? null
        if (!node) return null
    }

    return node
}

// The directories above `path`, outermost first, without the root: `a` and
// `a/b` for `a/b/c.rs`.
export function parentsOf(path) {
    const parts = path.split('/').slice(0, -1)

    return parts.map((_, index) => parts.slice(0, index + 1).join('/'))
}

// The lines the address fragment `hash` selects in a file of `count` lines, as
// `[start, end]`, or `null` when it names none of them. A range running past
// the end of the file stops there.
export function selectedLines(hash, count) {
    const range = lineRange(hash.replace(/^#/, ''))
    if (!range) return null

    const [start, end] = range
    if (start < 1 || end < start || start > count) return null

    return [start, Math.min(end, count)]
}
