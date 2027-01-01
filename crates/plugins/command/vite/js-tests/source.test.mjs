import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { test } from 'node:test'

import { eligibleOf } from '../site/jp-vite/source-files.mjs'
import { openSource, sourceReferences, writeSource } from '../site/jp-vite/source.mjs'

// An explorer whose highlighter gives each line as one token in one color.
const EXPLORER = {
    cleanUrls: true,
    options: {},
    highlighter: {
        getLoadedLanguages: () => ['rust', 'toml', 'markdown'],
        codeToTokens: code => ({
            tokens: code.split('\n').map(content => (content ? [{ content, color: '#c00' }] : [])),
        }),
    },
}

function write(root, files) {
    for (const [file, content] of Object.entries(files)) {
        mkdirSync(dirname(join(root, file)), { recursive: true })
        writeFileSync(join(root, file), content)
    }
}

// Git as the tests run it: without the user's and the system's configuration.
function git(root, args) {
    execFileSync('git', args, {
        cwd: root,
        env: { ...process.env, GIT_CONFIG_GLOBAL: '', GIT_CONFIG_SYSTEM: '' },
        stdio: 'ignore',
    })
}

// The explorer's page as VitePress builds it.
const SHELL = '<title>Source | Site</title><main><noscript class="source-static"></noscript></main>'

// A git work tree with a crate, a fixture, and a site in `docs` holding an RFD
// and a wiki page that link to the crate. It tracks everything but
// `untracked.txt`, and `siteConfig` builds the site into `out`.
function workspace() {
    const root = mkdtempSync(join(tmpdir(), 'jp-vite-source-'))
    write(root, {
        '.gitignore': '/out\n',
        'Cargo.toml': '[workspace]\n',
        'logo.bin': Buffer.from([0x89, 0x50, 0x00, 0x01]),
        'crates/x/src/lib.rs': 'fn a() {}\nfn b() {}\n',
        'crates/x/fixtures/recorded.yml': 'secret: true\n',
        'docs/rfd/116-tooling.md': [
            '# RFD 116: Tooling',
            '',
            '- **Status**: Superseded (120)',
            '',
            'See [`a`](../../crates/x/src/lib.rs#L1-L2), the [crate](../../crates/x),',
            'and a [fixture](../../crates/x/fixtures/recorded.yml).',
            '',
            '```md',
            '[quoted](../../Cargo.toml)',
            '```',
            '',
        ].join('\n'),
        'docs/wiki/0a1b2c3-page.md': '# Page\n\nThe [library][lib].\n\n[lib]: ../../crates/x/src/lib.rs\n',
    })
    git(root, ['init', '--quiet'])
    git(root, ['add', '--all'])
    write(root, { 'untracked.txt': 'not in git\n', 'out/source/index.html': SHELL })

    return {
        root,
        srcDir: join(root, 'docs'),
        siteConfig: {
            srcDir: join(root, 'docs'),
            outDir: join(root, 'out'),
            site: { base: '/', title: 'Site' },
            pages: ['rfd/116-tooling.md', 'source/index.md', 'wiki/0a1b2c3-page.md'],
            rewrites: { map: {} },
        },
    }
}

const SETTINGS = {
    site: 'docs',
    source: { enable: true, publish: true, exclude: ['**/fixtures/**'] },
    rfd: { route: 'rfd' },
    wiki: { route: 'wiki' },
}

const RFD = {
    label: 'RFD 116',
    title: 'RFD 116: Tooling',
    status: 'Superseded',
    path: '/rfd/116-tooling',
}
const PAGE = {
    label: 'W-0a1b2c3',
    title: 'W-0a1b2c3: Page',
    status: null,
    path: '/wiki/0a1b2c3-page',
}

test('each eligible path lists the documents that link to it', () => {
    const { srcDir } = workspace()
    const eligible = eligibleOf(
        ['Cargo.toml', 'crates/x/src/lib.rs', 'crates/x/fixtures/recorded.yml'],
        ['**/fixtures/**'],
    )

    assert.deepEqual(sourceReferences(SETTINGS, eligible, srcDir), new Map([
        ['crates/x/src/lib.rs', [{ ...RFD, lines: 'L1-L2' }, { ...PAGE, lines: null }]],
        ['crates/x', [{ ...RFD, lines: null }]],
    ]))
})

test('the source holds the files git tracks, and the directories they are in', () => {
    const { srcDir } = workspace()
    const source = openSource(EXPLORER, { settings: SETTINGS, srcDir })

    assert.deepEqual(source.files, [
        '.gitignore',
        'Cargo.toml',
        'crates/x/src/lib.rs',
        'docs/rfd/116-tooling.md',
        'docs/wiki/0a1b2c3-page.md',
        'logo.bin',
    ])
    assert.deepEqual(source.directories, ['', 'crates', 'crates/x', 'crates/x/src', 'docs', 'docs/rfd', 'docs/wiki'])
})

test('a file and a directory are shown, the file highlighted', async () => {
    const { srcDir } = workspace()
    const source = openSource(EXPLORER, { settings: SETTINGS, srcDir })

    const file = await source.view('crates/x/src/lib.rs')
    assert.ok(file.includes('title="RFD 116: Tooling">RFD 116</a>'), file)
    assert.ok(file.endsWith(
        '<ol><li id=L1><span id=L1-L2></span><a href=#L1></a>fn a() {}' +
            '<li id=L2><a href=#L2></a>fn b() {}</ol></div>',
    ), file)

    const directory = await source.view('crates')
    assert.ok(directory.endsWith('<ul class="source-listing"><li><a href="/source/crates/x/">x/</a></li></ul>'), directory)
})

// Reject excluded, untracked, out-of-workspace, and trailing-slash paths.
test('a path that is not eligible is not shown', async () => {
    const { srcDir } = workspace()
    const source = openSource(EXPLORER, { settings: SETTINGS, srcDir })

    for (const path of ['crates/x/fixtures/recorded.yml', 'crates/x/fixtures', 'untracked.txt', '../outside.txt', 'crates/']) {
        assert.equal(await source.view(path), null, path)
    }
})

const built = (root, file) => readFileSync(join(root, 'out', file), 'utf-8')

// The files of the build output, sorted.
function output(root) {
    const out = join(root, 'out')

    return readdirSync(out, { recursive: true, withFileTypes: true })
        .filter(entry => entry.isFile())
        .map(entry => join(entry.parentPath, entry.name).slice(out.length + 1).replaceAll('\\', '/'))
        .sort()
}

test('a build that publishes its source writes a page for each file and directory', async () => {
    const { root, siteConfig } = workspace()

    await writeSource(siteConfig, EXPLORER, SETTINGS)

    // Neither the excluded fixture nor the file git doesn't track.
    assert.deepEqual(output(root), [
        'source-copies/_.gitignore.html',
        'source-index.json',
        'source/.gitignore.html',
        'source/Cargo.toml.html',
        'source/crates/index.html',
        'source/crates/x/index.html',
        'source/crates/x/src/index.html',
        'source/crates/x/src/lib.rs.html',
        'source/docs/index.html',
        'source/docs/rfd/116-tooling.md.html',
        'source/docs/rfd/index.html',
        'source/docs/wiki/0a1b2c3-page.md.html',
        'source/docs/wiki/index.html',
        'source/index.html',
        'source/logo.bin.html',
    ])

    const page = built(root, 'source/crates/x/src/lib.rs.html')
    assert.ok(page.startsWith('<title>crates/x/src/lib.rs | Site</title><main><noscript class="source-static">'), page)
    assert.ok(page.includes('<div class="source-view" data-path="crates/x/src/lib.rs">'), page)
    assert.ok(page.includes('fn b() {}</ol></div></div></noscript></main>'), page)
    assert.ok(built(root, 'source/index.html').startsWith('<title>Source | Site</title>'))
    assert.ok(built(root, 'source/index.html').includes('<a href="/source/crates/">crates/</a>'))
    assert.equal(JSON.parse(built(root, 'source-index.json')).files.length, 6)
    // A copy is the content alone.
    assert.ok(built(root, 'source-copies/_.gitignore.html').startsWith('<p class="source-crumbs">'))
})

// A host answers `/source/web/index.html` with the page of `web/`, and
// `/source/web/a.html` with that of `web/a`.
test('of two paths with one page, the directory or the first file keeps it', async () => {
    const { root, siteConfig } = workspace()
    write(root, { 'web/index.html': 'index\n', 'web/a': 'a\n', 'web/a.html': 'a.html\n', 'web/b.html': 'b\n' })
    git(root, ['add', 'web'])

    await writeSource(siteConfig, EXPLORER, SETTINGS)

    assert.deepEqual(output(root).filter(file => file.includes('web/')), [
        'source-copies/web/a.html.html',
        'source-copies/web/index.html.html',
        'source/web/a.html',
        'source/web/b.html',
        'source/web/index.html',
    ])
    assert.ok(built(root, 'source/web/index.html').includes('data-path="web"'))
    assert.ok(built(root, 'source/web/a.html').includes('data-path="web/a"'))
    assert.ok(built(root, 'source/web/b.html').includes('data-path="web/b.html"'))
    assert.ok(built(root, 'source-copies/web/index.html.html').includes('</a>index</ol>'))
})

// Every object inherits a `constructor`, so these names must not be looked up as
// plain object keys. The cache hashes the language, which must be a string.
test('a directory and a file named `constructor` are published', async () => {
    const { root, siteConfig } = workspace()
    write(root, {
        'constructor/a.txt': 'a\n',
        'web/constructor': 'b\n',
        'docs/node_modules/vitepress/package.json': '{"version":"2.0.0"}',
    })
    git(root, ['add', 'constructor', 'web'])
    siteConfig.cacheDir = join(root, 'cache')

    await writeSource(siteConfig, EXPLORER, SETTINGS)

    assert.ok(built(root, 'source/constructor/index.html').includes('<a href="/source/constructor/a.txt">a.txt</a>'))
    assert.ok(built(root, 'source/web/constructor.html').includes('</a>b</ol>'))
})

// The explorer's router claims every route under `/source/`, so such a page is
// unreachable even when no source page has the same output file.
test('a site with its own page under /source/ can\'t publish its source', async () => {
    for (const [page, map] of [
        ['source/crates/x/src/lib.rs.md', {}],
        ['source/guide.md', {}],
        ['guides/a.md', { 'guides/a.md': 'source/a.md' }],
    ]) {
        const { root, siteConfig } = workspace()
        siteConfig.pages.push(page)
        siteConfig.rewrites = { map }

        await assert.rejects(writeSource(siteConfig, EXPLORER, SETTINGS), {
            message: `The site has its own page \`${page}\` under \`/source/\`, where the source ` +
                'explorer serves workspace files. Move the page, or disable the explorer with ' +
                '`plugins.command.vite.options.source.enable = false`.',
        })
        assert.deepEqual(output(root), ['source/index.html'])
    }
})

// Redirect stubs and `public/` files are in the output before the source pages.
test('a build refuses to replace a page that is already at a source page\'s address', async () => {
    for (const [file, path, address, glob] of [
        ['source/Cargo.toml.html', 'Cargo.toml', '/source/Cargo.toml', 'Cargo.toml'],
        ['source/crates/index.html', 'crates', '/source/crates/', 'crates/**'],
    ]) {
        const { root, siteConfig } = workspace()
        write(root, { [`out/${file}`]: '<title>Redirecting to /guide</title>' })

        await assert.rejects(writeSource(siteConfig, EXPLORER, SETTINGS), {
            message: `The site already has a page at \`${address}\`, where the source explorer ` +
                `publishes \`${path}\`. Remove the redirect or \`public/\` file at that address, or ` +
                `add \`${glob}\` to \`plugins.command.vite.options.source.exclude\`.`,
        })
        assert.deepEqual(output(root), [file, 'source/index.html'].sort())
        assert.equal(built(root, file), '<title>Redirecting to /guide</title>')
    }
})

test('a redirect from an address without a source page is kept', async () => {
    const { root, siteConfig } = workspace()
    write(root, { 'out/source/guide.html': 'stub' })

    await writeSource(siteConfig, EXPLORER, SETTINGS)

    assert.equal(built(root, 'source/guide.html'), 'stub')
})

// Second build reuses cached highlights and only re-highlights modified files.
test('a build highlights only the files that changed since the last one', async () => {
    const { root, siteConfig } = workspace()
    write(root, { 'docs/node_modules/vitepress/package.json': '{"version":"2.0.0"}' })
    siteConfig.cacheDir = join(root, 'cache')
    const highlighted = []
    const codeToTokens = (code, options) => {
        highlighted.push(options.lang)
        return EXPLORER.highlighter.codeToTokens(code)
    }
    const explorer = { ...EXPLORER, highlighter: { ...EXPLORER.highlighter, codeToTokens } }

    await writeSource(siteConfig, explorer, SETTINGS)
    assert.deepEqual(highlighted.splice(0), ['toml', 'rust', 'markdown', 'markdown'])

    // VitePress writes its page again in each build.
    write(root, { 'crates/x/src/lib.rs': 'fn c() {}\n', 'out/source/index.html': SHELL })
    await writeSource(siteConfig, explorer, SETTINGS)
    assert.deepEqual(highlighted, ['rust'])
    assert.ok(built(root, 'source/crates/x/src/lib.rs.html').includes('</a>fn c() {}</ol>'))
    assert.ok(built(root, 'source/Cargo.toml.html').includes('</a>[workspace]</ol>'))
})

test('skips emitting source pages when disabled or unpublished', async () => {
    for (const source of [{ enable: true, publish: false }, { enable: false, publish: true }, undefined]) {
        const { root, siteConfig } = workspace()

        await writeSource(siteConfig, EXPLORER, { ...SETTINGS, source })

        assert.equal(existsSync(join(root, 'out/source-index.json')), false)
        assert.deepEqual(readdirSync(join(root, 'out/source')), ['index.html'])
        assert.equal(built(root, 'source/index.html'), SHELL)
    }
})

// Published pages are copied from `source/index.html`, so asset links must
// resolve from every nested directory.
test('a site with a relative base can\'t publish its source', async () => {
    const { siteConfig } = workspace()
    siteConfig.site.base = './'

    await assert.rejects(writeSource(siteConfig, EXPLORER, SETTINGS), /requires a `base` URL starting with `\/`/)
})
