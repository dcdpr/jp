import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
    copyPath,
    explorerUrl,
    isHidden,
    pagePath,
    repositoryUrl,
    sourcePath,
} from '../site/jp-vite/source-urls.mjs'

test('a file and a directory have the address of their path', () => {
    assert.equal(explorerUrl('crates/x/src/lib.rs'), '/source/crates/x/src/lib.rs')
    assert.equal(explorerUrl('crates/x', { directory: true }), '/source/crates/x/')
    assert.equal(explorerUrl('', { directory: true }), '/source/')
    assert.equal(explorerUrl('a/b.rs', { range: [3, 3] }), '/source/a/b.rs#L3')
    assert.equal(explorerUrl('a/b.rs', { range: [3, 9] }), '/source/a/b.rs#L3-L9')
    assert.equal(explorerUrl('a b/c#d.rs'), '/source/a%20b/c%23d.rs')
})

test('a site that shows `.html` in its addresses shows it in a file\'s', () => {
    const options = { cleanUrls: false, range: [3, 3] }

    assert.equal(explorerUrl('a/b.rs', options), '/source/a/b.rs.html#L3')
    assert.equal(explorerUrl('a', { ...options, range: null, directory: true }), '/source/a/')
    assert.equal(sourcePath('/source/a/b.rs.html', '/source/', false), 'a/b.rs')
    assert.equal(explorerUrl('a/b.html', { cleanUrls: false }), '/source/a/b.html.html')
})

// Dotfiles, and the ends of an address VitePress drops elsewhere.
test('every name is in its address as it is', () => {
    assert.equal(explorerUrl('.jp/config.toml'), '/source/.jp/config.toml')
    assert.equal(explorerUrl('src/ui/shell.html'), '/source/src/ui/shell.html')
    assert.equal(explorerUrl('src/index'), '/source/src/index')
    assert.equal(explorerUrl('src/index.html'), '/source/src/index.html')
})

// Names that differ only in what an address or a host may drop or refuse.
const PATHS = [
    'Cargo.toml',
    'crates/x/src/lib.rs',
    'a b/c#d%20.rs',
    '.jp/.id',
    '_.jp/.id',
    '__init__.py',
    'index',
    '_index',
    '_index.html',
    'index/a.rs',
    'index.html',
    'a',
    'a.html',
    'a/index',
    'a/_index',
    'a/index.html',
    '.html',
    'docs/café.md',
]

test('an address reads back as the path it was made for', () => {
    for (const path of ['', ...PATHS]) {
        for (const cleanUrls of [true, false]) {
            assert.equal(sourcePath(explorerUrl(path, { cleanUrls }), '/source/', cleanUrls), path, path)
        }
        assert.equal(sourcePath(explorerUrl(path, { directory: true })), path, path)
    }
})

// A copy is there for a host that refuses a dotfile, or gives two paths one page.
test('no two paths share a copy, and none is a dotfile', () => {
    const copies = PATHS.flatMap(path => [copyPath(path, false), copyPath(path, true)])

    assert.equal(new Set(copies).size, copies.length)
    assert.deepEqual(copies.filter(isHidden), [])
    assert.equal(copyPath('.jp/config.toml', false), 'source-copies/_.jp/config.toml.html')
    assert.equal(copyPath('.jp', true), 'source-copies/_.jp/_index.html')
})

test('a path is hidden when any part of it starts with a dot', () => {
    assert.equal(isHidden('.jp/config.toml'), true)
    assert.equal(isHidden('docs/.vitepress/config.mts'), true)
    assert.equal(isHidden('docs/.gitignore'), true)
    assert.equal(isHidden('crates/x/src/lib.rs'), false)
    assert.equal(isHidden(''), false)
})

test('an address outside the explorer names no path', () => {
    assert.equal(sourcePath('/rfd/128-explorer'), null)
    assert.equal(sourcePath('/sources/a.rs'), null)
    assert.equal(sourcePath('/'), null)
    assert.equal(sourcePath('/source/%E0%A4%A'), null)
    assert.equal(sourcePath('/source'), '')
})

test('the explorer is found below the base of the site', () => {
    assert.equal(sourcePath('/docs/source/a.rs', '/docs/source/'), 'a.rs')
    assert.equal(sourcePath('/source/a.rs', '/docs/source/'), null)
})

// A host answers `/source/a/b.rs` with the file `b.rs.html`, and `/source/a/`
// with the `index.html` in it.
test('a page is written where a host looks for its address', () => {
    assert.equal(pagePath('a/b.rs', false), 'source/a/b.rs.html')
    assert.equal(pagePath('a', true), 'source/a/index.html')
    assert.equal(pagePath('', true), 'source/index.html')
    assert.equal(pagePath('.jp/config.toml', false), 'source/.jp/config.toml.html')
    // A host looks for the file an address names before it adds `.html`.
    assert.equal(pagePath('a/shell.html', false), 'source/a/shell.html')
    assert.equal(pagePath('a/shell.html', false, false), 'source/a/shell.html.html')
})

test('a repository address keeps the `/` of a path and encodes the rest', () => {
    assert.equal(
        repositoryUrl('https://example.com/r', 'a b/c.rs', false, [1, 2]),
        'https://example.com/r/blob/HEAD/a%20b/c.rs#L1-L2',
    )
    assert.equal(repositoryUrl('https://example.com/r', '', true), 'https://example.com/r/tree/HEAD/')
})
