import { readFileSync, statSync } from 'node:fs'
import { posix, resolve } from 'node:path'

import { lineFragment, lineRange } from './lines.mjs'
import { splitLines, workspaceRoot } from './source-files.mjs'
import { explorerUrl, repositoryUrl, SOURCE_ROUTE } from './source-urls.mjs'

// Classification, validation, and rewriting of relative links from documents to
// non-page workspace files and directories:
//
//     [`Links::by_rfd`](../../crates/plugins/command/rfd/src/links.rs#L88-L125)
//
// Markdown keeps plain relative paths for editors and forges. During site
// builds, targets and line ranges are validated on disk and rewritten to the
// source explorer (when served) or to the forge repository URL. Links to site
// Markdown pages or `public/` assets are left to VitePress.

// Parse a relative `href` from `pageDir` into `{ path, query, range, fragment }`
// if it targets a non-page workspace path, or return `null` for external URLs,
// site-absolute or fragment-only links, site pages, `public/` files, or paths
// escaping the workspace root. `query` keeps its `?` and is empty if absent.
// `pageDir` is relative to the workspace root. `servesPage` comes from
// `servedPages`.
export function sourceTarget(
    href,
    pageDir,
    settings,
    root = workspaceRoot(settings),
    servesPage = servedPages(),
) {
    if (!href || /^(?:[a-z][a-z0-9+.-]*:|\/\/|[#/?])/i.test(href)) return null

    const [, rawPath, query, rawFragment] = href.match(/^([^?#]*)(\?[^#]*)?(?:#(.*))?$/s)
    const linkPath = decode(rawPath)
    const fragment = decode(rawFragment ?? '')

    const resolved = posix.normalize(posix.join(pageDir, linkPath)).replace(/\/+$/, '')
    if (resolved === '..' || resolved.startsWith('../')) return null

    const path = resolved === '.' ? '' : resolved
    if (belongsToSite(path, settings.site, root, servesPage)) return null

    return { path, query: query ?? '', range: fragment ? lineRange(fragment) : null, fragment }
}

// Return a predicate testing whether VitePress serves a page at a Markdown path
// relative to the source directory, such as `handbook/index.md`. Rewritten pages and
// dynamic routes have no file at that path.
//
// `siteConfig` is VitePress's resolved configuration. Without it, no page is known
// to be served.
export function servedPages(siteConfig) {
    if (!siteConfig) return () => false

    return file => siteConfig.rewrites.inv[file] !== undefined || siteConfig.pages.includes(file)
}

// Return `true` if workspace-relative `path` is a site page (`.md`/`.html`,
// extensionless page, or directory index) or a file under `public/`.
function belongsToSite(path, site, root, servesPage) {
    const below = belowSite(path, site)
    if (below === null) return false
    if (below === 'public' || below.startsWith('public/')) return true
    if (/\.(?:md|html)$/i.test(below)) return true

    return isFile(resolve(root, `${path}.md`))
        || isFile(resolve(root, path, 'index.md'))
        || servesPage(`${below}.md`)
        || servesPage(posix.join(below, 'index.md'))
}

// Strip the `site` directory prefix from `path`, returning `''` for the site
// root or `null` if outside it.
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

// Validate `target` on disk under `root`, returning `{ directory }` or
// `{ problem }` (a clause completing `"the link `<href>` ..."`).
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

// Return `{ directory, lineCount, served }` for workspace-relative `path`
// (`''` for the workspace root), or `null` if it does not exist. Passed as the
// filesystem lookup callback to `crates/internal/md-html-node`, which also uses it
// to recognize site pages. A page VitePress serves without a file at `path` is
// described as an empty file.
export function workspaceEntry(path, { settings, root, explorer, eligible, servesPage }) {
    const file = resolve(root, path)
    let stat
    try {
        stat = statSync(file)
    } catch {
        const below = belowSite(path, settings.site)
        return below !== null && servesPage(below)
            ? { directory: false, lineCount: 0, served: false }
            : null
    }

    const directory = stat.isDirectory()
    const served = explorer && eligible()[directory ? 'dirs' : 'files'].has(path)
    const lineCount = directory ? 0 : splitLines(readFileSync(file, 'utf-8')).length

    return { directory, lineCount, served }
}

// Validate and rewrite `href` to a source explorer URL or forge repository URL,
// or return `null` to leave it unchanged. Throws on missing targets or
// out-of-range line numbers regardless of explorer or repository settings.
export function sourceLink(href, context) {
    const { page, pageDir, settings, root, servesPage } = context
    const target = sourceTarget(href, pageDir, settings, root, servesPage)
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

    // Preserve the query and non-line-range fragments because the forge may
    // define a meaning for them, such as `?plain=1`.
    const fragment = target.range ? lineFragment(...target.range) : encodeURIComponent(target.fragment)
    const url = repositoryUrl(settings.repository, target.path, found.directory)

    return `${url}${target.query}${fragment ? `#${fragment}` : ''}`
}

// Set `href` on a markdown-it `link_open` token and tag explorer URLs for
// `keepExplorerLinks`.
export function setSourceLink(token, url) {
    token.attrSet('href', url)
    if (url.startsWith(SOURCE_ROUTE)) token.meta = { ...token.meta, jpViteSource: true }
}

// Tracks wrapped `link_open` render rules installed by `keepExplorerLinks`.
const KEEPING = new WeakSet()

// Wrap VitePress's `link_open` render rule so source explorer URLs are not
// stripped of `.md`, lowercased in `#L` fragments, or flagged as dead links.
//
// Passes `/source/` to the original rule so VitePress applies `site.base` and
// still checks that `/source/` exists, then appends the remaining file path.
// Called per page because VitePress may re-register its default rule when
// initializing concurrent renderers.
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
