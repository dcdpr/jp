import { explorerUrl, repositoryUrl } from './source-urls.mjs'
import { parentsOf } from './theme/source-view.mjs'

// HTML renderer for a single file or directory in the source explorer:
// breadcrumbs, referencing documents, and syntax-highlighted lines or listing.
//
// Shared by static builds (embedded in `<noscript>` for no-JS viewing), the dev
// server endpoint, and `theme/SourceExplorer.vue` (which owns its CSS). Kept
// free of Node imports for standalone testing.

// Escape HTML text content.
function escapeText(text) {
    return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
}

// Escape HTML attribute values and text content.
function escapeHtml(text) {
    return escapeText(text).replace(/"/g, '&quot;').replace(/'/g, '&#39;')
}

// Prefix a site-root path with `site.base` and escape for HTML attributes.
function siteUrl(path, site) {
    return escapeHtml(site.base.replace(/\/$/, '') + path)
}

function sourceUrl(path, directory, site) {
    return siteUrl(explorerUrl(path, { directory, cleanUrls: site.cleanUrls }), site)
}

// Render breadcrumb links from the workspace root to `path`, plus a forge link
// if configured.
function crumbsHtml(path, directory, site) {
    let html = `<a href="${sourceUrl('', true, site)}">Source</a>`
    for (const crumb of path === '' ? [] : [...parentsOf(path), path]) {
        const name = crumb.slice(crumb.lastIndexOf('/') + 1)
        html += '<span class="source-crumbs-separator">/</span>' +
            `<a href="${sourceUrl(crumb, directory || crumb !== path, site)}">${escapeHtml(name)}</a>`
    }
    if (site.repository) {
        const url = escapeHtml(repositoryUrl(site.repository, path, directory))
        html += `<a class="source-forge" href="${url}" target="_blank" rel="noreferrer">GitHub ↗</a>`
    }

    return `<p class="source-crumbs">${html}</p>`
}

// Collect unique documents referencing `path` or any ancestor directory, sorted
// by label. `lines` includes only line ranges cited directly on `path`.
//
// `references` is a `Map` from workspace path to referencing documents; see
// `sourceReferences` in `./source.mjs`.
export function referencesTo(references, path) {
    const documents = new Map()
    const add = (target, withLines) => {
        for (const { lines, ...reference } of references.get(target) ?? []) {
            const document = documents.get(reference.path) ?? { ...reference, lines: [] }
            if (withLines && lines && !document.lines.includes(lines)) document.lines.push(lines)
            documents.set(reference.path, document)
        }
    }

    add(path, true)
    if (path !== '') {
        for (const parent of ['', ...parentsOf(path)]) add(parent, false)
    }

    return [...documents.values()]
        .sort((a, b) => (a.label < b.label ? -1 : a.label > b.label ? 1 : 0))
}

// Render referencing document badges and line-range links. Line links carry
// `vp-raw` so clicks are handled by the explorer instead of VitePress's router.
function referencesHtml(references, site) {
    if (references.length === 0) return ''

    const html = references.map(({ label, title, status, path, lines }) => {
        const badge = status ? ` doc-badge--${status.toLowerCase().replace(/\s+/g, '-')}` : ''
        const url = siteUrl(`${path}${site.cleanUrls ? '' : '.html'}`, site)
        const cited = lines
            .map(range => `<a class="source-reference-lines vp-raw" href="#${range}">${range}</a>`)
            .join('')

        return '<span class="source-reference">' +
            `<a class="doc-badge${escapeHtml(badge)}" href="${url}" title="${escapeHtml(title)}">` +
            `${escapeHtml(label)}</a>${cited}</span>`
    }).join('')

    return `<p class="source-references"><span class="source-references-title">Referenced by</span>${html}</p>`
}

// Build a CSS rule for `selector` from a Shiki style string, expanding
// single-theme `color:` to both light and dark CSS variables.
function styleRule(selector, style) {
    const colors = style.replace(/^color:([^;]*)$/, '--shiki-light:$1;--shiki-dark:$1')

    return `.source-code ${selector}{${colors.replace(/[<{}]/g, '')}}`
}

// Choose the style index rendered directly on `<ol>` without a `<b>` wrapper:
// prefers the unstyled entry (since a child element cannot undo inherited
// color), otherwise picks the most frequent style in `lines`.
function bareStyle(styles, lines) {
    const unstyled = styles.indexOf('')
    if (unstyled >= 0) return unstyled

    const counts = styles.map(() => 0)
    for (const line of lines) {
        for (let at = 0; at < line.length; at += 2) counts[line[at]]++
    }

    return counts.indexOf(Math.max(...counts))
}

// Render one highlighted or plain line as HTML, omitting wrapper tags for
// `bare`.
function lineHtml(line, bare) {
    if (typeof line === 'string') return escapeText(line)

    let html = ''
    for (let at = 0; at < line.length; at += 2) {
        const text = escapeText(line[at + 1])
        html += line[at] === bare ? text : `<b class=s${line[at]}>${text}</b>`
    }

    return html
}

// Render file lines as an `<ol>` where each `<li id=L{n}>` has a line anchor
// and CSS-generated line number. Cited multi-line ranges get a `<span id=...>`
// on their start line for no-JS navigation. Optional attribute quotes and
// closing `</li>` tags are omitted, and `<b>` is used instead of `<span>` to
// reduce HTML size across large repositories.
function codeHtml({ styles, lines }, cited) {
    if (lines.length === 0) return '<p class="source-notice">Empty file.</p>'

    const anchors = new Map()
    for (const range of cited.filter(range => range.includes('-'))) {
        const start = Number(range.slice(1, range.indexOf('-')))
        anchors.set(start, `${anchors.get(start) ?? ''}<span id=${range}></span>`)
    }
    const bare = styles.length > 0 ? bareStyle(styles, lines) : null
    const rows = lines.map((line, at) => {
        const number = at + 1
        const anchor = anchors.get(number) ?? ''

        return `<li id=L${number}>${anchor}<a href=#L${number}></a>${lineHtml(line, bare)}`
    }).join('')
    const rules = styles.map((style, index) => styleRule(index === bare ? 'ol' : `.s${index}`, style))
    const css = rules.length > 0 ? `<style>${rules.join('')}</style>` : ''

    return `${css}<div class="source-code vp-raw" style="--digits:${String(lines.length).length}">` +
        `<ol>${rows}</ol></div>`
}

// Format a byte count as human-readable bytes, KiB, or MiB.
export function formatSize(size) {
    if (size < 1024) return `${size} ${size === 1 ? 'byte' : 'bytes'}`
    if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KiB`

    return `${(size / (1024 * 1024)).toFixed(1)} MiB`
}

function fileHtml(file, cited) {
    if (file.binary) return `<p class="source-notice">Binary file (${formatSize(file.size)}).</p>`
    if (file.large) {
        return `<p class="source-notice">File is too large to display (${formatSize(file.size)}).</p>`
    }

    return codeHtml(file, cited)
}

function listingHtml(entries, site) {
    const items = entries.map(({ name, path, children }) => {
        const directory = children !== null

        return `<li><a href="${sourceUrl(path, directory, site)}">${escapeHtml(name)}${directory ? '/' : ''}</a></li>`
    }).join('')

    return `<ul class="source-listing">${items}</ul>`
}

// Render the complete explorer HTML for `path` (breadcrumbs, references, and
// either directory listing or file contents).
export function viewHtml(path, { entries = null, file = null }, references, site) {
    const content = entries
        ? listingHtml(entries, site)
        : fileHtml(file, references.flatMap(({ lines }) => lines))

    return crumbsHtml(path, entries !== null, site) + referencesHtml(references, site) + content
}

// Placeholder rendered by `SourceExplorer.vue` for static page HTML.
const PLACE = '<noscript class="source-static"></noscript>'

// Return `true` if `html` is the explorer's own page or a source page made from it.
export function isExplorerPage(html) {
    return html.includes('<noscript class="source-static">')
}

// Fallback CSS applied when JavaScript is disabled; JS mode highlights selected
// lines directly.
const STATIC_STYLE = '<style>.source-static{display:block;padding:1.5rem}' +
    '.source-code li:target{background:var(--vp-code-line-highlight-color)}</style>'

// Inject static explorer HTML and title into the built `source/index.html`
// shell for `path`.
//
// Rewrites VitePress `.lean.js` modulepreload links to `.js` so client
// navigation works via `./theme/source-route.mjs`. Stores `data-path` so the
// client can detect when a static host served a colliding page instead. Throws
// if `shell` is missing the `<SourceExplorer />` placeholder.
export function pageHtml(shell, path, title, html) {
    if (!shell.includes(PLACE)) {
        throw new Error('Page `source/index.md` does not render `<SourceExplorer />`, which is ' +
            'required to generate published source pages. Delete `source/index.md` and run ' +
            '`jp vite sync` to regenerate it.')
    }

    return shell
        .replace(/(<link rel="modulepreload" href="[^"]*)\.lean\.js"/g, '$1.js"')
        .replace(/<title>[^<]*<\/title>/, () => `<title>${escapeHtml(title)}</title>`)
        .replace(PLACE, () => `<noscript class="source-static">${STATIC_STYLE}` +
            `<div class="source-view" data-path="${escapeHtml(path)}">${html}</div></noscript>`)
}
