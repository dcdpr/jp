import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, posix, resolve } from 'node:path'

import { readMetadata } from './loaders/metadata.mjs'
import { referencedFiles } from './loaders/rfd-shared.mjs'
import { knownDocuments } from './references.mjs'
import { readSettings, SRC_DIR } from './settings.mjs'
import { cacheStamp, openCache } from './source-cache.mjs'
import {
    eligibleFiles,
    readSource,
    splitLines,
    workspaceRoot,
} from './source-files.mjs'
import { highlightedLines, languageOf, PLAIN } from './source-highlight.mjs'
import { isExplorerPage, pageHtml, referencesTo, viewHtml } from './source-html.mjs'
import { servedPages } from './source-links.mjs'
import { explorerActive } from './source-settings.mjs'
import { copyPath, explorerUrl, INDEX_FILE, isHidden, pagePath } from './source-urls.mjs'
import { nodeAt, treeOf } from './theme/source-view.mjs'

// Source explorer backend shared by the dev middleware (`./middleware.mjs`) and
// static build output (`writeSource`).

// Maximum file size (bytes) sent to Shiki; larger files render as plain text to
// keep builds fast.
const MAX_HIGHLIGHTED_SIZE = 256 * 1024

// Read and highlight `path` under `root`, consulting `cache` when provided.
// Returns `null` if the file is unavailable in the working tree.
async function sourceFile(path, explorer, root, cache) {
    const read = readSource(root, path)
    if (!read) return null
    if (read.text === undefined) return read

    const language = read.size > MAX_HIGHLIGHTED_SIZE ? PLAIN : languageOf(path)
    const highlight = () => highlightedLines(explorer, splitLines(read.text), language)
    const { styles, lines } = cache
        ? await cache.lines(language, read.text, highlight)
        : await highlight()

    return { size: read.size, styles, lines }
}

// Scan all RFD, ticket, and wiki documents under `srcDir` and return a `Map` from
// each linked eligible workspace path to the documents linking to it. `servesPage`
// comes from `servedPages` in `./source-links.mjs`.
export function sourceReferences(settings, eligible, srcDir = SRC_DIR, servesPage = undefined) {
    const root = workspaceRoot(settings, srcDir)
    const documents = [...knownDocuments(settings, srcDir)]
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))

    const references = new Map()
    for (const [name, file] of documents) {
        let content
        try {
            content = readFileSync(resolve(srcDir, file), 'utf-8')
        } catch {
            continue
        }

        const pageDir = posix.dirname(posix.join(settings.site, file))
        const linked = referencedFiles(content, pageDir, settings, root, servesPage)
            .filter(({ path }) => eligible.files.has(path) || eligible.dirs.has(path))
        if (linked.length === 0) continue

        const label = /^[TW]-/.test(name) ? name : `RFD ${name}`
        const meta = readMetadata(content)
        const title = meta.title ?? label
        const document = {
            label,
            // An RFD's heading opens with its name already.
            title: title.startsWith(label) ? title : `${label}: ${title}`,
            // `Superseded` from `Superseded (034)`.
            status: meta.get('Status')?.match(/^[A-Za-z]+(?: [A-Za-z]+)*/)?.[0] ?? null,
            path: `/${file.replace(/\.md$/, '')}`,
        }
        for (const { path, lines } of linked) {
            if (!references.has(path)) references.set(path, [])
            references.get(path).push({ ...document, lines })
        }
    }

    return references
}

// Create a lazy source explorer reader returning sorted `files`, `directories`,
// and an async `view(path)` HTML renderer.
export function openSource(
    explorer,
    { settings = readSettings(), srcDir = SRC_DIR, base = '/', cache = null } = {},
) {
    const root = workspaceRoot(settings, srcDir)
    const eligible = eligibleFiles(settings, root)
    const files = [...eligible.files].sort()
    const site = { base, cleanUrls: explorer.cleanUrls, repository: settings.repository ?? null }

    // Computed lazily on first `view()` call so `?tree=1` skips scanning docs.
    let references = null
    let tree = null

    return {
        files,
        directories: [...eligible.dirs].sort(),
        async view(path) {
            let content
            if (eligible.dirs.has(path)) {
                tree ??= treeOf(files)
                content = { entries: nodeAt(tree, path).children }
            } else if (eligible.files.has(path)) {
                content = { file: await sourceFile(path, explorer, root, cache) }
                if (!content.file) return null
            } else {
                return null
            }

            references ??= sourceReferences(settings, eligible, srcDir, servedPages(explorer.siteConfig))

            return viewHtml(path, content, referencesTo(references, path), site)
        },
    }
}

// Throw if the site has a page of its own under `/source/`. The explorer's router
// claims every route there, and a source page could overwrite the built page.
function rejectSitePages({ pages, rewrites }) {
    const page = pages.find((file) => {
        const served = rewrites.map[file] ?? file
        return served.startsWith('source/') && served !== 'source/index.md'
    })
    if (!page) return

    throw new Error(`The site has its own page \`${page}\` under \`/source/\`, where the source ` +
        'explorer serves workspace files. Move the page, or disable the explorer with ' +
        '`plugins.command.vite.options.source.enable = false`.')
}

// Throw if a source page would replace a page already in the build output, such as
// a redirect stub or a file from `public/`. Explorer pages are replaced: VitePress
// writes `source/index.html`, and keeps the output of earlier builds in MPA mode.
function rejectOccupied(path, directory, outDir, cleanUrls) {
    const file = resolve(outDir, pagePath(path, directory, cleanUrls))
    if (!existsSync(file) || isExplorerPage(readFileSync(file, 'utf-8'))) return

    throw new Error(`The site already has a page at \`${explorerUrl(path, { directory, cleanUrls })}\`, ` +
        `where the source explorer publishes \`${path}\`. Remove the redirect or \`public/\` file at ` +
        `that address, or add \`${path}${directory ? '/**' : ''}\` to ` +
        '`plugins.command.vite.options.source.exclude`.')
}

// Emit static source explorer pages and `source-index.json` during `buildEnd`
// when `source.enable` and `source.publish` are both true.
//
// Directories are written before files so directory index pages win collisions;
// colliding and dotfile paths also emit fallback copies under `source-copies/`.
export async function writeSource(siteConfig, explorer, settings = readSettings()) {
    if (!explorerActive(settings, true)) return

    const { srcDir, outDir, site } = siteConfig
    if (!site.base.startsWith('/')) {
        throw new Error('`source.publish` requires a `base` URL starting with `/`, because ' +
            'published source pages are copied from `source/index.html` and asset links must ' +
            'resolve from every directory.')
    }
    rejectSitePages(siteConfig)

    const stamp = cacheStamp(srcDir, explorer, settings)
    const cache = stamp ? openCache(siteConfig.cacheDir, stamp) : null
    const source = openSource(explorer, { settings, srcDir, base: site.base, cache })
    // Read `source/index.html` before the root directory view overwrites it.
    const shell = readFileSync(resolve(outDir, pagePath('', true)), 'utf-8')

    // `pageHtml` checks the shell itself, with advice that fits it.
    const directories = source.directories.filter(path => path !== '')
    for (const path of directories) rejectOccupied(path, true, outDir, explorer.cleanUrls)
    for (const path of source.files) rejectOccupied(path, false, outDir, explorer.cleanUrls)

    const pages = new Set()
    const write = (file, html) => {
        const dest = resolve(outDir, file)
        mkdirSync(dirname(dest), { recursive: true })
        writeFileSync(dest, html)
    }
    const publish = async (path, directory) => {
        const html = await source.view(path)
        if (html === null) return

        const page = pagePath(path, directory, explorer.cleanUrls)
        const taken = pages.has(page)
        pages.add(page)
        if (!taken) write(page, pageHtml(shell, path, `${path || 'Source'} | ${site.title}`, html))
        if (taken || isHidden(path)) write(copyPath(path, directory), html)
    }
    for (const path of source.directories) await publish(path, true)
    for (const path of source.files) await publish(path, false)
    cache?.save()

    writeFileSync(resolve(outDir, INDEX_FILE), JSON.stringify({ files: source.files }))
}
