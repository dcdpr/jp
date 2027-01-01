import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, posix, resolve } from 'node:path'

import { readMetadata } from './loaders/metadata.mjs'
import { referencedFiles } from './loaders/rfd-shared.mjs'
import { knownDocuments } from './references.mjs'
import { readSettings, SRC_DIR } from './settings.mjs'
import { cacheStamp, openCache } from './source-cache.mjs'
import {
    eligibleFiles,
    readSource,
    sourceSettings,
    splitLines,
    workspaceRoot,
} from './source-files.mjs'
import { highlightedLines, languageOf, PLAIN } from './source-highlight.mjs'
import { pageHtml, referencesTo, viewHtml } from './source-html.mjs'
import { copyPath, INDEX_FILE, isHidden, pagePath } from './source-urls.mjs'
import { nodeAt, treeOf } from './theme/source-view.mjs'

// What the source explorer shows: the eligible files, and each file and directory
// as HTML, with the documents that link to it.
//
// The dev server answers both from the working tree on request (`/__source` in
// `./middleware.mjs`). A static build that publishes its source writes a page for
// each file and directory into its output (`writeSource`).

// The largest file that is highlighted, in bytes. A larger one is shown as
// plain text, because highlighting it takes seconds.
const MAX_HIGHLIGHTED_SIZE = 256 * 1024

// The file at `path` below the workspace `root`, or `null` when the working tree
// doesn't have it:
//
// - `{ size, styles, lines }` for a text file, its lines as `highlightedLines`
//   gives them,
// - `{ size, binary: true }` for a binary one, or
// - `{ size, large: true }` for one too large to show.
//
// `explorer` holds the highlighter; see `highlightedLines`. `cache` holds the
// highlighted lines of an earlier build, if any; see `openCache`.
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

// The documents that link to each file or directory `eligible` holds, by its
// workspace-relative path: each as `{ label, title, status, path, lines }`, with
// the document's name, `RFD 116` or `W-0a1b2c3`, its title with that name in
// front, its status, its path on the site, and the lines its link names,
// `L88-L125`, or `null`.
//
// Reads every RFD, ticket, and wiki page below `srcDir`, in the order of their
// labels.
export function sourceReferences(settings, eligible, srcDir = SRC_DIR) {
    const root = workspaceRoot(settings, srcDir)
    const documents = [...knownDocuments(settings, srcDir)]
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))

    const references = {}
    for (const [name, file] of documents) {
        let content
        try {
            content = readFileSync(resolve(srcDir, file), 'utf-8')
        } catch {
            continue
        }

        const pageDir = posix.dirname(posix.join(settings.site, file))
        const linked = referencedFiles(content, pageDir, settings, root)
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
            references[path] ??= []
            references[path].push({ ...document, lines })
        }
    }

    return references
}

// The workspace's source as the explorer shows it:
//
// - `files` and `directories`, the workspace-relative paths it has, sorted, the
//   root as `''`, and
// - `view(path)`, the HTML for one of them, or `null` for a path that is neither,
//   or a file the working tree has lost.
//
// `explorer` holds the highlighter, see `highlightedLines`, and the site's
// `cleanUrls`. `base` is the site's, and `srcDir` its source directory.
export function openSource(
    explorer,
    { settings = readSettings(), srcDir = SRC_DIR, base = '/', cache = null } = {},
) {
    const root = workspaceRoot(settings, srcDir)
    const eligible = eligibleFiles(settings, root)
    const files = [...eligible.files].sort()
    const site = { base, cleanUrls: explorer.cleanUrls, repository: settings.repository ?? null }

    // Read when the first view asks for them: the index needs neither.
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

            references ??= sourceReferences(settings, eligible, srcDir)

            return viewHtml(path, content, referencesTo(references, path), site)
        },
    }
}

// Write a page for each file and directory the explorer has into the build
// output, for a site that publishes its source, where `pagePath` in
// `./source-urls.mjs` says, and the list of files as `source-index.json`. Call
// from `buildEnd`.
//
// A path whose address a host may not answer also gets a copy of its content; see
// `copyPath` there. Of two paths with the same page, the first written keeps it, a
// directory before a file, and the other has only its copy.
//
// Each page is the explorer's own, `source/index.html`, with the file's content
// on it. See `openSource` for `explorer`.
export async function writeSource(siteConfig, explorer, settings = readSettings()) {
    const { enable, publish: published } = sourceSettings(settings)
    if (!enable || !published) return

    const { srcDir, outDir, site } = siteConfig
    if (!site.base.startsWith('/')) {
        throw new Error('`source.publish` needs a site whose `base` starts with a `/`: the pages of ' +
            'the source files are copies of one page, whose links to the site\'s assets have to work ' +
            'from every directory.')
    }

    const stamp = cacheStamp(srcDir, explorer, settings)
    const cache = stamp ? openCache(siteConfig.cacheDir, stamp) : null
    const source = openSource(explorer, { settings, srcDir, base: site.base, cache })
    // Read before the root directory's page takes its place.
    const shell = readFileSync(resolve(outDir, pagePath('', true)), 'utf-8')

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
