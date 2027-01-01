import assert from 'node:assert/strict'
import { test } from 'node:test'

import { formatSize, pageHtml, referencesTo, viewHtml } from '../site/jp-vite/source-html.mjs'

const SITE = { base: '/', cleanUrls: true, repository: null }

const file = (lines, styles = []) => ({ file: { size: 1, styles, lines } })

// Style 0 is the most common, so its text gets no tag and the lines its color.
test('a file is its path, then its lines, each with an anchor and a link to it', () => {
    const styles = ['color:#000', '--shiki-light:#c00;--shiki-dark:#f00']

    assert.equal(
        viewHtml('a/b.rs', file([[1, 'if ', 0, 'x'], [], [0, 'y']], styles), [], SITE),
        '<p class="source-crumbs"><a href="/source/">Source</a>' +
            '<span class="source-crumbs-separator">/</span><a href="/source/a/">a</a>' +
            '<span class="source-crumbs-separator">/</span><a href="/source/a/b.rs">b.rs</a></p>' +
            '<style>.source-code ol{--shiki-light:#000;--shiki-dark:#000}' +
            '.source-code .s1{--shiki-light:#c00;--shiki-dark:#f00}</style>' +
            '<div class="source-code vp-raw" style="--digits:1"><ol>' +
            '<li id=L1><a href=#L1></a><b class=s1>if </b>x' +
            '<li id=L2><a href=#L2></a>' +
            '<li id=L3><a href=#L3></a>y' +
            '</ol></div>',
    )
})

// The files are shown as HTML, so nothing in one may read as markup, and nothing
// may end the `<noscript>` or the `<style>` it is in. Quotes mean nothing there.
test('nothing in a file or its name is markup', () => {
    const plain = viewHtml('<i>.rs', file(['<a href="x">it\'s & more', '</noscript><script>']), [], SITE)
    assert.ok(plain.includes('<a href="/source/%3Ci%3E.rs">&lt;i&gt;.rs</a>'), plain)
    assert.ok(plain.includes('</a>&lt;a href="x"&gt;it\'s &amp; more<li'), plain)
    assert.ok(plain.includes('</a>&lt;/noscript&gt;&lt;script&gt;</ol>'), plain)

    const colored = viewHtml('a', file([[1, '</b><script>', 0, '<i>', 0, '&']], ['x', '}</style><b>']), [], SITE)
    assert.ok(colored.includes('<b class=s1>&lt;/b&gt;&lt;script&gt;</b>&lt;i&gt;&amp;</ol>'), colored)
    assert.ok(colored.includes('.source-code .s1{/style>b>}</style>'), colored)
})

// A tag can't undo the color of the lines around it, so text without a color
// decides what they have, however rare it is.
test('text without a style keeps the color of the page', () => {
    const html = viewHtml('a', file([[0, 'fn', 1, 'a', 0, 'b']], ['color:#c00', '']), [], SITE)

    assert.ok(html.includes('.source-code ol{}'), html)
    assert.ok(html.includes('<b class=s0>fn</b>a<b class=s0>b</b>'), html)
})

test('a directory lists its entries', () => {
    const entries = [
        { name: 'src', path: 'a/src', children: [] },
        { name: 'x.html', path: 'a/x.html', children: null },
    ]

    assert.equal(
        viewHtml('a', { entries }, [], { ...SITE, repository: 'https://example.com/r' }),
        '<p class="source-crumbs"><a href="/source/">Source</a>' +
            '<span class="source-crumbs-separator">/</span><a href="/source/a/">a</a>' +
            '<a class="source-forge" href="https://example.com/r/tree/HEAD/a" target="_blank" rel="noreferrer">GitHub ↗</a></p>' +
            '<ul class="source-listing"><li><a href="/source/a/src/">src/</a></li>' +
            '<li><a href="/source/a/x.html">x.html</a></li></ul>',
    )
})

test('a file without lines to show says why', () => {
    const shown = given => viewHtml('a', { file: given }, [], SITE).replace(/^.*?<\/p>/, '')

    assert.equal(shown({ size: 1434, binary: true }), '<p class="source-notice">A binary file of 1.4 KiB.</p>')
    assert.equal(
        shown({ size: 3 * 1024 * 1024, large: true }),
        '<p class="source-notice">A file of 3.0 MiB, which is too large to show here.</p>',
    )
    assert.equal(shown({ size: 0, styles: [], lines: [] }), '<p class="source-notice">An empty file.</p>')
})

// The lines a document cites are found without JavaScript through an anchor of
// that name; a single line has one already.
test('the documents that link to a file are named above it, with the lines they cite', () => {
    const references = [
        { label: 'RFD 116', title: 'RFD 116: "Tooling"', status: 'In Progress', path: '/rfd/116-tooling', lines: ['L1-L2', 'L2'] },
        { label: 'W-0a1b2c3', title: 'W-0a1b2c3: Page', status: null, path: '/wiki/0a1b2c3-page', lines: [] },
    ]
    const html = viewHtml('a', file(['x', 'y']), references, { ...SITE, base: '/docs/', cleanUrls: false })

    assert.equal(
        html,
        '<p class="source-crumbs"><a href="/docs/source/">Source</a>' +
            '<span class="source-crumbs-separator">/</span><a href="/docs/source/a.html">a</a></p>' +
            '<p class="source-references"><span class="source-references-title">Referenced by</span>' +
            '<span class="source-reference"><a class="doc-badge doc-badge--in-progress" ' +
            'href="/docs/rfd/116-tooling.html" title="RFD 116: &quot;Tooling&quot;">RFD 116</a>' +
            '<a class="source-reference-lines vp-raw" href="#L1-L2">L1-L2</a>' +
            '<a class="source-reference-lines vp-raw" href="#L2">L2</a></span>' +
            '<span class="source-reference"><a class="doc-badge" ' +
            'href="/docs/wiki/0a1b2c3-page.html" title="W-0a1b2c3: Page">W-0a1b2c3</a></span></p>' +
            '<div class="source-code vp-raw" style="--digits:1"><ol>' +
            '<li id=L1><span id=L1-L2></span><a href=#L1></a>x' +
            '<li id=L2><a href=#L2></a>y</ol></div>',
    )
})

const RFD = { label: 'RFD 116', title: 'RFD 116: Tooling', status: 'Accepted', path: '/rfd/116-tooling' }
const TICKET = { label: 'T-005zd00', title: 'T-005zd00: Board', status: 'Todo', path: '/ticket/005zd00-board' }
const PAGE = { label: 'W-0a1b2c3', title: 'W-0a1b2c3: Page', status: 'Reference', path: '/wiki/0a1b2c3-page' }
const ROOT = { label: 'RFD 001', title: 'RFD 001: Process', status: 'Implemented', path: '/rfd/001-process' }

const REFERENCES = {
    'crates/a/src/lib.rs': [
        { ...PAGE, lines: 'L88-L125' },
        { ...RFD, lines: null },
        { ...PAGE, lines: 'L3' },
    ],
    'crates/a': [{ ...RFD, lines: null }, { ...TICKET, lines: null }],
    '': [{ ...ROOT, lines: null }],
}

// A document linking to the file and to its directory is one reference.
test('a file is referenced by the documents linking to it or to a directory above it', () => {
    assert.deepEqual(referencesTo(REFERENCES, 'crates/a/src/lib.rs'), [
        { ...ROOT, lines: [] },
        { ...RFD, lines: [] },
        { ...TICKET, lines: [] },
        { ...PAGE, lines: ['L88-L125', 'L3'] },
    ])
    assert.deepEqual(referencesTo(REFERENCES, 'crates/a'), [
        { ...ROOT, lines: [] },
        { ...RFD, lines: [] },
        { ...TICKET, lines: [] },
    ])
    assert.deepEqual(referencesTo(REFERENCES, ''), [{ ...ROOT, lines: [] }])
    assert.deepEqual(referencesTo({}, 'justfile'), [])
})

// `$&` would stand for the text replaced if it were read as a pattern.
test('a page is the explorer\'s with a title and content of its own', () => {
    const shell = '<title>Source | Site</title><nav></nav><noscript class="source-static"></noscript>'
    const page = pageHtml(shell, 'a"b.rs', 'a<b.rs | $& Site', '<p>$&</p>')

    assert.ok(page.startsWith('<title>a&lt;b.rs | $&amp; Site</title><nav></nav><noscript class="source-static"><style>'), page)
    assert.ok(page.endsWith('</style><div class="source-view" data-path="a&quot;b.rs"><p>$&</p></div></noscript>'), page)
})

test('a page fetches the script it is opened with', () => {
    const shell = '<link rel="modulepreload" href="/assets/theme.x.js">' +
        '<link rel="modulepreload" href="/assets/source_index.md.y.lean.js">' +
        '<noscript class="source-static"></noscript>'

    assert.ok(pageHtml(shell, 'a', 'a', '').startsWith(
        '<link rel="modulepreload" href="/assets/theme.x.js">' +
            '<link rel="modulepreload" href="/assets/source_index.md.y.js">',
    ))
})

test('a page without the explorer can\'t be made', () => {
    assert.throws(() => pageHtml('<title>Source</title>', 'a', 'a', ''), {
        message: 'The page `source/index.md` doesn\'t show `<SourceExplorer />`, which the pages of ' +
            'the published source files are made from. Delete it and run `jp vite sync` to write it ' +
            'again.',
    })
})

test('a size is given in the unit it reads best in', () => {
    assert.equal(formatSize(1), '1 byte')
    assert.equal(formatSize(812), '812 bytes')
    assert.equal(formatSize(1434), '1.4 KiB')
    assert.equal(formatSize(2 * 1024 * 1024), '2.0 MiB')
})
