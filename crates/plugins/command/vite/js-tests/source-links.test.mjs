import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { test } from 'node:test'

import { eligibleOf } from '../site/jp-vite/source-files.mjs'
import {
    inspectTarget,
    keepExplorerLinks,
    servedPages,
    setSourceLink,
    sourceLink,
    sourceTarget,
    workspaceEntry,
} from '../site/jp-vite/source-links.mjs'

// A site in `docs`, linking repository files on GitHub.
const SETTINGS = { site: 'docs', repository: 'https://github.com/dcdpr/jp' }

// A workspace with a crate, and a site in `docs` with pages, a public file,
// and its VitePress configuration.
function workspace() {
    const root = mkdtempSync(join(tmpdir(), 'jp-vite-source-links-'))
    for (const [file, content] of [
        ['Cargo.toml', '[workspace]\n'],
        ['crates/x/src/lib.rs', 'one\ntwo\nthree\n'],
        ['crates/x/src/my file.rs', 'one\n'],
        ['docs/index.md', '# Home\n'],
        ['docs/guide.md', '# Guide\n'],
        ['docs/rfd/index.md', '# RFDs\n'],
        ['docs/rfd/001-a.md', '# RFD 001: A\n'],
        ['docs/public/logo.png', 'png'],
        ['docs/.vitepress/config.mts', 'export default {}\n'],
    ]) {
        mkdirSync(dirname(join(root, file)), { recursive: true })
        writeFileSync(join(root, file), content)
    }

    return root
}

const ROOT = workspace()

// The link `href` on an RFD's page.
const target = (href, settings = SETTINGS) => sourceTarget(href, 'docs/rfd', settings, ROOT)

test('a link out of the site to a workspace file is a source link', () => {
    assert.deepEqual(target('../../crates/x/src/lib.rs'), {
        path: 'crates/x/src/lib.rs',
        query: '',
        range: null,
        fragment: '',
    })
    assert.deepEqual(target('../../crates/x/src/lib.rs?plain=1#L2'), {
        path: 'crates/x/src/lib.rs',
        query: '?plain=1',
        range: [2, 2],
        fragment: 'L2',
    })
    assert.deepEqual(target('../../crates/x/src/lib.rs#L2-3'), {
        path: 'crates/x/src/lib.rs',
        query: '',
        range: [2, 3],
        fragment: 'L2-3',
    })
    assert.deepEqual(target('../../crates/x/src/lib.rs#by_rfd'), {
        path: 'crates/x/src/lib.rs',
        query: '',
        range: null,
        fragment: 'by_rfd',
    })
    assert.equal(target('../../crates/x/src/my%20file.rs').path, 'crates/x/src/my file.rs')
})

test('a link to a directory, or to the workspace root, is a source link', () => {
    assert.equal(target('../../crates/x/').path, 'crates/x')
    assert.equal(target('../../crates/x').path, 'crates/x')
    assert.equal(target('../..').path, '')
})

// With or without its extension, or as the directory it is the index of.
test('a link to a page or a public file of the site is left to VitePress', () => {
    for (const href of [
        './001-a.md',
        './001-a',
        '001-a.html',
        './',
        '../',
        '../guide.md#setup',
        '../guide',
        '../public/logo.png',
        // A page that isn't there is VitePress's dead link to report.
        './missing.md',
    ]) {
        assert.equal(target(href), null, href)
    }
})

test('any other file inside the source directory is a source link', () => {
    assert.equal(target('../.vitepress/config.mts').path, 'docs/.vitepress/config.mts')
    assert.equal(target('../.vitepress').path, 'docs/.vitepress')
})

test('ignores non-relative links and paths escaping the workspace', () => {
    for (const href of [
        'https://example.com/a.rs',
        '//example.com/a.rs',
        'mailto:a@example.com',
        '#summary',
        '?tab=1',
        '/rfd/',
        '../../../etc/passwd',
        '../../..',
        '',
        null,
    ]) {
        assert.equal(target(href), null, String(href))
    }
})

// A site at the workspace root still has files that are no pages of it.
test('a site at the workspace root tells its pages from its other files', () => {
    const root = { site: '.' }

    assert.equal(sourceTarget('crates/x/src/lib.rs', '.', root, ROOT).path, 'crates/x/src/lib.rs')
    assert.equal(sourceTarget('docs/guide.md', '.', root, ROOT), null)
    assert.equal(sourceTarget('docs/guide', '.', root, ROOT), null)
})

// VitePress serves `handbook/index.md` from `manual/overview.md`, and
// `packages/a.md` from the dynamic route `packages/[name].md`.
const SERVED = servedPages({
    pages: ['index.md', 'manual/overview.md', 'packages/a.md'],
    rewrites: {
        map: { 'manual/overview.md': 'handbook/index.md' },
        inv: { 'handbook/index.md': 'manual/overview.md' },
    },
})

test('a link to a page without a file of its own is left to VitePress', () => {
    const link = (href, root = ROOT) => sourceTarget(href, 'docs', SETTINGS, root, SERVED)

    for (const href of ['./handbook/', './handbook', './handbook/index', './packages/a']) {
        assert.equal(link(href), null, href)
    }
    assert.equal(link('./packages/b').path, 'docs/packages/b')

    // A directory holding other files doesn't take the page's place.
    const root = workspace()
    mkdirSync(join(root, 'docs/handbook'))
    writeFileSync(join(root, 'docs/handbook/sample.toml'), '')
    assert.equal(link('./handbook/', root), null)
    assert.equal(link('./handbook/sample.toml', root).path, 'docs/handbook/sample.toml')
})

test('without VitePress\'s configuration no page is known to be served', () => {
    assert.equal(servedPages(undefined)('index.md'), false)
})

const inspect = href => inspectTarget(target(href), ROOT)

test('a source link has to lead to a file or a directory', () => {
    assert.deepEqual(inspect('../../crates/x/src/lib.rs'), { directory: false })
    assert.deepEqual(inspect('../../crates/x'), { directory: true })
    assert.deepEqual(inspect('../..'), { directory: true })
    assert.deepEqual(inspect('../../crates/x/src/gone.rs'), {
        problem: 'points at `crates/x/src/gone.rs`, which doesn\'t exist.',
    })
})

test('the lines a source link names have to be lines of the file', () => {
    assert.deepEqual(inspect('../../crates/x/src/lib.rs#L1'), { directory: false })
    assert.deepEqual(inspect('../../crates/x/src/lib.rs#L1-L3'), { directory: false })
    assert.deepEqual(inspect('../../crates/x/src/lib.rs#L2-L9'), {
        problem: 'names lines 2 to 9, and the file has 3.',
    })
    assert.deepEqual(inspect('../../crates/x/src/lib.rs#L0-L2'), {
        problem: 'names lines 0 to 2, and the file has 3.',
    })
    assert.deepEqual(inspect('../../crates/x/src/lib.rs#L3-L2'), {
        problem: 'names lines 3 to 2, and the file has 3.',
    })
    assert.deepEqual(inspect('../../crates/x#L1-L2'), {
        problem: 'names lines 1 to 2 of `crates/x`, which is a directory.',
    })
})

// Build a link-rewriting context for an RFD page where git tracks `Cargo.toml`
// and `crates/x/src/lib.rs`.
function context(overrides = {}) {
    return {
        page: 'rfd/001-a.md',
        pageDir: 'docs/rfd',
        settings: SETTINGS,
        root: ROOT,
        explorer: true,
        cleanUrls: true,
        servesPage: SERVED,
        eligible: () => eligibleOf(['Cargo.toml', 'crates/x/src/lib.rs'], []),
        ...overrides,
    }
}

// `jp wiki check` reads four forms of line range; the explorer is given one.
test('a source link the explorer has leads to the explorer', () => {
    const link = href => sourceLink(href, context())

    assert.equal(link('../../crates/x/src/lib.rs'), '/source/crates/x/src/lib.rs')
    assert.equal(link('../../crates/x/src/lib.rs#L2'), '/source/crates/x/src/lib.rs#L2')
    assert.equal(link('../../crates/x/src/lib.rs#L2-L3'), '/source/crates/x/src/lib.rs#L2-L3')
    assert.equal(link('../../crates/x/src/lib.rs#L2-3'), '/source/crates/x/src/lib.rs#L2-L3')
    assert.equal(link('../../crates/x/src/lib.rs#2-3'), '/source/crates/x/src/lib.rs#L2-L3')
    assert.equal(link('../../crates/x/src/lib.rs?plain=1#L2'), '/source/crates/x/src/lib.rs#L2')
    assert.equal(link('../../crates/x/'), '/source/crates/x/')
    assert.equal(link('../../crates/x'), '/source/crates/x/')
    assert.equal(link('../..'), '/source/')
    assert.equal(
        sourceLink('../../crates/x/src/lib.rs#L2', context({ cleanUrls: false })),
        '/source/crates/x/src/lib.rs.html#L2',
    )
})

test('a source link the explorer does not have leads to the repository', () => {
    assert.equal(
        sourceLink('../.vitepress/config.mts', context()),
        'https://github.com/dcdpr/jp/blob/HEAD/docs/.vitepress/config.mts',
    )
    assert.equal(
        sourceLink('../.vitepress', context()),
        'https://github.com/dcdpr/jp/tree/HEAD/docs/.vitepress',
    )
})

// A static build that doesn't publish its source, or a site with the explorer
// turned off.
test('without the explorer, every source link leads to the repository', () => {
    const base = 'https://github.com/dcdpr/jp/blob/HEAD/crates/x/src/lib.rs'
    const link = href => sourceLink(href, context({ explorer: false }))

    assert.equal(link('../../crates/x/src/lib.rs'), base)
    assert.equal(link('../../crates/x/src/lib.rs#L2'), `${base}#L2`)
    assert.equal(link('../../crates/x/src/lib.rs#L2-3'), `${base}#L2-L3`)
    assert.equal(link('../../crates/x/src/lib.rs#2-3'), `${base}#L2-L3`)
    assert.equal(link('../../crates/x/src/lib.rs#by_rfd'), `${base}#by_rfd`)
    assert.equal(link('../../crates/x/src/lib.rs?raw=true'), `${base}?raw=true`)
    assert.equal(link('../../crates/x/src/lib.rs?plain=1#L2-3'), `${base}?plain=1#L2-L3`)
    assert.equal(link('../../crates/x'), 'https://github.com/dcdpr/jp/tree/HEAD/crates/x')
    assert.equal(
        link('../../crates/x/src/my%20file.rs'),
        'https://github.com/dcdpr/jp/blob/HEAD/crates/x/src/my%20file.rs',
    )
})

test('a link the site handles itself, or has nowhere to send, stays as written', () => {
    const nowhere = context({ explorer: false, settings: { site: 'docs', repository: null } })

    assert.equal(sourceLink('./001-a.md', context()), null)
    assert.equal(sourceLink('../handbook/', context()), null)
    assert.equal(sourceLink('https://example.com/a.rs', context()), null)
    assert.equal(sourceLink('../../crates/x/src/lib.rs', nowhere), null)
})

// Wherever the link would lead: a site without a repository or an explorer
// still names the file a document lost.
test('a broken source link fails, naming the page and what is wrong', () => {
    const nowhere = context({ explorer: false, settings: { site: 'docs', repository: null } })

    for (const given of [context(), context({ explorer: false }), nowhere]) {
        assert.throws(() => sourceLink('../../crates/x/src/gone.rs', given), {
            message: 'rfd/001-a.md: the link `../../crates/x/src/gone.rs` points at ' +
                '`crates/x/src/gone.rs`, which doesn\'t exist.',
        })
        assert.throws(() => sourceLink('../../crates/x/src/lib.rs#L2-L9', given), {
            message: 'rfd/001-a.md: the link `../../crates/x/src/lib.rs#L2-L9` names lines 2 to ' +
                '9, and the file has 3.',
        })
    }
})

// The parts of markdown-it's `Token` a link uses.
function linkTo(url) {
    const attrs = {}
    const token = {
        meta: { vpLine: 7 },
        attrGet: name => attrs[name],
        attrSet(name, value) {
            attrs[name] = value
        },
    }
    setSourceLink(token, url)

    return token
}

// A renderer whose link rule does what VitePress's does to a link on the site:
// drop an `.md`, lowercase the fragment, add the base, and record the page to look
// for.
function renderer(base) {
    const found = []
    const link_open = (tokens, index) => {
        const [path, fragment] = tokens[index].attrGet('href').split('#')
        const page = path.replace(/\.md$/, '')
        found.push(page)
        return `<a class="x" href="${base}${page.slice(1)}${fragment ? `#${fragment.toLowerCase()}` : ''}">`
    }
    const escapeHtml = text => text.replaceAll('&', '&amp;')

    return { found, rule: link_open, utils: { escapeHtml }, renderer: { rules: { link_open } } }
}

const render = (md, token) => md.renderer.rules.link_open([token], 0, {}, {}, {})

test('a link to the explorer is written as it is, below the site\'s base', () => {
    const md = renderer('/docs/')
    keepExplorerLinks(md)

    const token = linkTo('/source/a&b/README.md#L2-L3')
    assert.equal(render(md, token), '<a class="x" href="/docs/source/a&amp;b/README.md#L2-L3">')
    // VitePress validates `/source/` while preserving the original token href.
    assert.deepEqual(md.found, ['/source/'])
    assert.equal(token.attrGet('href'), '/source/a&b/README.md#L2-L3')
    assert.deepEqual(token.meta, { vpLine: 7, jpViteSource: true })
})

test('any other link is left to VitePress', () => {
    const md = renderer('/')
    keepExplorerLinks(md)

    assert.equal(render(md, linkTo('/rfd/001-a.md#Summary')), '<a class="x" href="/rfd/001-a#summary">')
})

// VitePress can put its rule back after the site's configuration ran.
test('the rule is kept once, and again when VitePress sets its own', () => {
    const md = renderer('/')
    keepExplorerLinks(md)
    const kept = md.renderer.rules.link_open
    keepExplorerLinks(md)
    assert.equal(md.renderer.rules.link_open, kept)

    md.renderer.rules.link_open = md.rule
    keepExplorerLinks(md)
    assert.equal(render(md, linkTo('/source/a.md')), '<a class="x" href="/source/a.md">')
})

// Metadata callback consumed by `md-html-node`.
test('a workspace path is described by what is there and whether the explorer has it', () => {
    const served = context({ eligible: () => eligibleOf(['crates/x/src/lib.rs'], []) })

    assert.deepEqual(workspaceEntry('crates/x/src/lib.rs', served), { directory: false, lineCount: 3, served: true })
    assert.deepEqual(workspaceEntry('crates/x', served), { directory: true, lineCount: 0, served: true })
    assert.deepEqual(workspaceEntry('', served), { directory: true, lineCount: 0, served: true })
    assert.deepEqual(workspaceEntry('Cargo.toml', served), { directory: false, lineCount: 1, served: false })
    assert.equal(workspaceEntry('crates/x/src/gone.rs', served), null)
    // The renderer asks for these files to tell a page from a workspace path.
    assert.deepEqual(workspaceEntry('docs/handbook/index.md', served), { directory: false, lineCount: 0, served: false })
    assert.equal(workspaceEntry('handbook/index.md', served), null)
    assert.deepEqual(
        workspaceEntry('crates/x/src/lib.rs', { ...served, explorer: false }),
        { directory: false, lineCount: 3, served: false },
    )
})
