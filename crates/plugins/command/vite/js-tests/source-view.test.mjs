import assert from 'node:assert/strict'
import { test } from 'node:test'

import { nodeAt, parentsOf, selectedLines, treeOf } from '../site/jp-vite/theme/source-view.mjs'

// The index's files, sorted the way the index sorts them.
const FILES = [
    'Cargo.toml',
    'crates/a/src/lib.rs',
    'crates/a/src/main.rs',
    'crates/b/Cargo.toml',
    'justfile',
]

// A tree as indented names, a directory ending in `/`.
function outline(node, depth = 0) {
    return (node.children ?? []).flatMap(child => [
        `${'  '.repeat(depth)}${child.name}${child.children ? '/' : ''}`,
        ...outline(child, depth + 1),
    ])
}

test('the files form a tree, each directory listing its directories first', () => {
    assert.deepEqual(outline(treeOf(FILES)), [
        'crates/',
        '  a/',
        '    src/',
        '      lib.rs',
        '      main.rs',
        '  b/',
        '    Cargo.toml',
        'Cargo.toml',
        'justfile',
    ])
    assert.deepEqual(outline(treeOf([])), [])
})

test('a path names a file, a directory, the root, or nothing', () => {
    const tree = treeOf(FILES)

    assert.deepEqual(nodeAt(tree, 'crates/a/src/lib.rs'), {
        name: 'lib.rs',
        path: 'crates/a/src/lib.rs',
        children: null,
    })
    assert.equal(nodeAt(tree, 'crates/a').path, 'crates/a')
    assert.deepEqual(nodeAt(tree, 'crates/a').children.map(child => child.name), ['src'])
    assert.equal(nodeAt(tree, ''), tree)
    assert.equal(nodeAt(tree, 'crates/c'), null)
    assert.equal(nodeAt(tree, 'Cargo.toml/inside'), null)
})

test('the directories above a path are named from the top', () => {
    assert.deepEqual(parentsOf('crates/a/src/lib.rs'), ['crates', 'crates/a', 'crates/a/src'])
    assert.deepEqual(parentsOf('Cargo.toml'), [])
    assert.deepEqual(parentsOf(''), [])
})

test('a fragment selects the lines it names', () => {
    assert.deepEqual(selectedLines('#L12-L24', 100), [12, 24])
    assert.deepEqual(selectedLines('#L12', 100), [12, 12])
    assert.deepEqual(selectedLines('#12-24', 100), [12, 24])
    assert.deepEqual(selectedLines('L12-24', 100), [12, 24])
})

test('a fragment selects only lines the file has', () => {
    assert.deepEqual(selectedLines('#L90-L120', 100), [90, 100])
    assert.equal(selectedLines('#L101', 100), null)
    assert.equal(selectedLines('#L0-L3', 100), null)
    assert.equal(selectedLines('#L24-L12', 100), null)
    assert.equal(selectedLines('#summary', 100), null)
    assert.equal(selectedLines('', 100), null)
    // A directory has no lines.
    assert.equal(selectedLines('#L1', 0), null)
})
