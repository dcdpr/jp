import { readFileSync, statSync } from 'node:fs'
import { posix, resolve } from 'node:path'

import { lineRange } from './lines.mjs'
import { splitLines, workspaceRoot } from './source-files.mjs'
import { explorerUrl, repositoryUrl, SOURCE_ROUTE } from './source-urls.mjs'

// Source links: relative links from a document to a file or directory of the
// workspace that is no page of the site.
//
//     [`Links::by_rfd`](../../crates/plugins/command/rfd/src/links.rs#L88-L125)
//
// The markdown keeps a plain relative link, which an editor follows and a forge
// resolves. The site checks that the file or directory exists and holds the
// lines the link names, then points the link at the source explorer when the
// explorer has the file, and at the repository otherwise.
//
// A link belongs to the site, and is left to VitePress, when it resolves to one
// of the site's markdown pages or to a file under its `public/`. Every other
// relative link into the workspace is a source link, including one to a file
// inside the source directory, such as `.vitepress/config.mts`.

// What the link `href` in a document in `pageDir` points at when it is a source
// link: `{ path, range, fragment }`, with the workspace-relative `path` (`''`
// for the workspace root), the lines its fragment names as `[start, end]` or
// `null`, and the fragment as written, without its `#`.
//
// `null` for a link that is none: one naming a scheme, a path from the site's
// root, or only a fragment; one to a page or public file of the site; and one
// that climbs out of the workspace. `pageDir` is relative to the workspace
// root, as `settings.site` is.
export function sourceTarget(href, pageDir, settings, root = workspaceRoot(settings)) {
    if (!href || /^(?:[a-z][a-z0-9+.-]*:|\/\/|[#/?])/i.test(href)) return null

    const cut = href.search(/[?#]/)
    const linkPath = decode(cut < 0 ? href : href.slice(0, cut))
    const hash = href.indexOf('#')
    const fragment = hash < 0 ? '' : decode(href.slice(hash + 1))

    const resolved = posix.normalize(posix.join(pageDir, linkPath)).replace(/\/+$/, '')
    if (resolved === '..' || resolved.startsWith('../')) return null

    const path = resolved === '.' ? '' : resolved
    if (belongsToSite(path, settings.site, root)) return null

    return { path, range: fragment ? lineRange(fragment) : null, fragment }
}

// Whether the workspace-relative `path` is the site's own: one of its markdown
// pages, linked with or without its extension or as its directory, or a file
// under its `public/`.
function belongsToSite(path, site, root) {
    const below = belowSite(path, site)
    if (below === null) return false
    if (below === 'public' || below.startsWith('public/')) return true
    if (/\.(?:md|html)$/i.test(below)) return true

    return isFile(resolve(root, `${path}.md`)) || isFile(resolve(root, path, 'index.md'))
}

// `path` relative to the source directory `site`, `''` for the directory
// itself; `null` when it is outside it.
function belowSite(path, site) {
    if (site === '.') return path
    if (path === site) return ''

    return path.startsWith(`${site}/`) ? path.slice(site.length + 1) : null
}

function decode(text) {
    try {
        return decodeURIComponent(text)
    } catch {
        return text
    }
}

function isFile(path) {
    try {
        return statSync(path).isFile()
    } catch {
        return false
    }
}

// What the source link `target` leads to below `root`: `{ directory }`, saying
// whether it is a directory, or `{ problem }`, the end of a sentence about the
// link, when it leads nowhere or names lines that aren't there.
export function inspectTarget(target, root) {
    const shown = target.path || '.'
    let stat
    try {
        stat = statSync(resolve(root, target.path))
    } catch {
        return { problem: `points at \`${shown}\`, which doesn't exist.` }
    }

    const directory = stat.isDirectory()
    if (!target.range) return { directory }

    const [start, end] = target.range
    if (directory) {
        return { problem: `names lines ${start} to ${end} of \`${shown}\`, which is a directory.` }
    }

    const count = splitLines(readFileSync(resolve(root, target.path), 'utf-8')).length
    if (start < 1 || end < start || end > count) {
        return { problem: `names lines ${start} to ${end}, and the file has ${count}.` }
    }

    return { directory }
}

// What is at the workspace-relative `path`, `''` for the workspace root:
// `{ directory, lineCount, served }`, with a `lineCount` of 0 for a directory, and
// `served` saying whether the explorer shows it in this run. `null` when nothing
// is there.
//
// The renderer in `crates/internal/md-html-node` checks source links itself, and
// asks this because it can't read files. `context` is as `sourceLink` takes it, of
// which this reads `root`, `explorer`, and `eligible`.
export function workspaceEntry(path, { root, explorer, eligible }) {
    const file = resolve(root, path)
    let stat
    try {
        stat = statSync(file)
    } catch {
        return null
    }

    const directory = stat.isDirectory()
    const served = explorer && eligible()[directory ? 'dirs' : 'files'].has(path)
    const lineCount = directory ? 0 : splitLines(readFileSync(file, 'utf-8')).length

    return { directory, lineCount, served }
}

// Where the link `href` leads once the site renders it, or `null` to leave it
// as written.
//
// `context` holds the document, `page`, and its directory relative to the
// workspace root, `pageDir`; the `settings`; the workspace `root`; whether the
// explorer serves files in this run, `explorer`; the site's `cleanUrls`; and
// `eligible`, a function giving the files and directories the explorer has, as
// `eligibleOf` does.
//
// A source link the explorer has leads there, and any other to the repository,
// when the settings name one. Throws when a source link is broken, whichever
// way it would lead, so a file that moved fails the build.
export function sourceLink(href, context) {
    const { page, pageDir, settings, root } = context
    const target = sourceTarget(href, pageDir, settings, root)
    if (!target) return null

    const found = inspectTarget(target, root)
    if (found.problem) throw new Error(`${page}: the link \`${href}\` ${found.problem}`)

    if (context.explorer) {
        const { files, dirs } = context.eligible()
        const served = found.directory ? dirs.has(target.path) : files.has(target.path)
        if (served) {
            return explorerUrl(target.path, {
                directory: found.directory,
                range: target.range,
                cleanUrls: context.cleanUrls,
            })
        }
    }
    if (!settings.repository) return null

    // A fragment naming no lines is a forge's own anchor, kept as written.
    const anchor = !target.range && target.fragment ? `#${encodeURIComponent(target.fragment)}` : ''

    return repositoryUrl(settings.repository, target.path, found.directory, target.range) + anchor
}

// Point `token`, a markdown-it `link_open` token, at `url`, which `sourceLink`
// gave.
export function setSourceLink(token, url) {
    token.attrSet('href', url)
    if (url.startsWith(SOURCE_ROUTE)) token.meta = { ...token.meta, jpViteSource: true }
}

// The link rules `keepExplorerLinks` made.
const KEEPING = new WeakSet()

// Have `md`, VitePress's markdown-it, write a link to the explorer the way
// `setSourceLink` set it.
//
// VitePress's own rule takes any link on the site for one to a page it built: it
// drops an `.md` at the end, writes `#L12` as the anchor of a heading, and reports
// the page as missing. Here it is given the explorer's page instead, which it does
// know, so a site without one still fails the dead-link check, and the site's base
// is added as to any link. The rest of the address follows once it is done.
//
// Call it on every page: VitePress can set its rule again after the site's own
// markdown configuration ran, when it makes its renderer twice at once.
export function keepExplorerLinks(md) {
    const rule = md.renderer.rules.link_open
    if (KEEPING.has(rule)) return

    const keeping = (tokens, index, options, env, self) => {
        const token = tokens[index]
        if (!token.meta?.jpViteSource) return rule(tokens, index, options, env, self)

        const url = token.attrGet('href')
        token.attrSet('href', SOURCE_ROUTE)
        const html = rule(tokens, index, options, env, self)
        token.attrSet('href', url)

        const rest = md.utils.escapeHtml(url.slice(SOURCE_ROUTE.length))
        return html.replace(/( href="[^"]*\/source\/)(?:index\.html)?"/, (_, root) => `${root}${rest}"`)
    }
    KEEPING.add(keeping)
    md.renderer.rules.link_open = keeping
}
