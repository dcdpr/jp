import { explorerUrl, repositoryUrl } from './source-urls.mjs'
import { parentsOf } from './theme/source-view.mjs'

// What the source explorer shows for one file or directory, as HTML: the way to
// it, the documents that link to it, and its lines or entries.
//
// This is the one place that HTML is made. A static build puts it in the page it
// writes for each file, where it is read without JavaScript too, the dev server
// answers it on request, and `theme/SourceExplorer.vue` shows it beside the file
// tree. Its styles are in that component.
//
// No Node imports, so it can be tested on its own.

// `text` as the content of an element.
function escapeText(text) {
    return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
}

// `text` as an attribute's value, or as the content of an element.
function escapeHtml(text) {
    return escapeText(text).replace(/"/g, '&quot;').replace(/'/g, '&#39;')
}

// The path `path` on the site as a link to it reads, below the site's base.
function siteUrl(path, site) {
    return escapeHtml(site.base.replace(/\/$/, '') + path)
}

function sourceUrl(path, directory, site) {
    return siteUrl(explorerUrl(path, { directory, cleanUrls: site.cleanUrls }), site)
}

// The way from the workspace root to `path`, a link for each of its parts, and
// the link to it on the forge.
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

// The documents that link to `path` or to a directory above it, each once, sorted
// by label. `lines` holds the line ranges the document's links to `path` itself
// name, such as `L88-L125`.
//
// `references` maps a workspace path to the documents linking to it; see
// `sourceReferences` in `./source.mjs`.
export function referencesTo(references, path) {
    const documents = new Map()
    const add = (target, withLines) => {
        for (const { lines, ...reference } of references[target] ?? []) {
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

// `references`, as `referencesTo` gives them, each a badge in the color of the
// document's status and a link for each range of lines it cites.
//
// A link to lines has the class `vp-raw`, which leaves the click to the explorer
// instead of VitePress's router.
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

// The rule giving `selector` the colors of `style`. A file highlighted with one
// theme has a `color`, which stands for both.
function styleRule(selector, style) {
    const colors = style.replace(/^color:([^;]*)$/, '--shiki-light:$1;--shiki-dark:$1')

    return `.source-code ${selector}{${colors.replace(/[<{}]/g, '')}}`
}

// The index of the style whose text is written without a tag, in the color of
// the lines themselves: the one most pieces of `lines` have. Text without a
// style is written that way whenever there is any, since a tag can't undo the
// color around it.
function bareStyle(styles, lines) {
    const unstyled = styles.indexOf('')
    if (unstyled >= 0) return unstyled

    const counts = styles.map(() => 0)
    for (const line of lines) {
        for (let at = 0; at < line.length; at += 2) counts[line[at]]++
    }

    return counts.indexOf(Math.max(...counts))
}

// One line of a file. `line` is a string for a line that isn't highlighted, or a
// list alternating the index of a style and the text it applies to; see
// `highlightedLines` in `./source-highlight.mjs`. Text in the style `bare` gets
// no tag.
function lineHtml(line, bare) {
    if (typeof line === 'string') return escapeText(line)

    let html = ''
    for (let at = 0; at < line.length; at += 2) {
        const text = escapeText(line[at + 1])
        html += line[at] === bare ? text : `<b class=s${line[at]}>${text}</b>`
    }

    return html
}

// The lines of a file, as `highlightedLines` gives them, each an `<li>` with the
// line's anchor, `L12`, and a link to it, which CSS shows as the line number.
//
// `cited` holds the ranges documents link to. Each gets an anchor on its first
// line, so such a link finds its lines without JavaScript as well.
//
// A repository has hundreds of thousands of lines, so what each one adds is kept
// short: HTML needs neither the quotes nor the closing `</li>`, and a `<b>`
// stands in for a `<span>`.
function codeHtml({ styles, lines }, cited) {
    if (lines.length === 0) return '<p class="source-notice">An empty file.</p>'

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

// `size`, a count of bytes, as a reader takes it in: `812 bytes`, `1.4 KiB`,
// `2.0 MiB`.
export function formatSize(size) {
    if (size < 1024) return `${size} ${size === 1 ? 'byte' : 'bytes'}`
    if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KiB`

    return `${(size / (1024 * 1024)).toFixed(1)} MiB`
}

function fileHtml(file, cited) {
    if (file.binary) return `<p class="source-notice">A binary file of ${formatSize(file.size)}.</p>`
    if (file.large) {
        return `<p class="source-notice">A file of ${formatSize(file.size)}, which is too large to show here.</p>`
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

// What the explorer shows for `path`, as HTML.
//
// `content` is `{ entries }` for a directory, its entries as `treeOf` in
// `./theme/source-view.mjs` gives a directory's children, or `{ file }`, as
// `sourceFile` in `./source.mjs` gives one. `references` are the documents
// `referencesTo` gives. `site` holds the site's `base`, its `cleanUrls`, and the
// address of the `repository`, or `null`.
export function viewHtml(path, { entries = null, file = null }, references, site) {
    const content = entries
        ? listingHtml(entries, site)
        : fileHtml(file, references.flatMap(({ lines }) => lines))

    return crumbsHtml(path, entries !== null, site) + referencesHtml(references, site) + content
}

// Where `SourceExplorer.vue` leaves room for a page's content.
const PLACE = '<noscript class="source-static"></noscript>'

// The styles only a page read without JavaScript needs. With it, the explorer
// marks the selected lines itself.
const STATIC_STYLE = '<style>.source-static{display:block;padding:1.5rem}' +
    '.source-code li:target{background:var(--vp-code-line-highlight-color)}</style>'

// The page of the file or directory at `path`, titled `title`, whose content is
// `html`. It names the path, because a host can answer an address with the page
// of another one.
//
// `shell` is the explorer's own page as VitePress built it. The content goes in
// a `<noscript>`: a browser without JavaScript shows it under the site's
// navigation, and in any other the explorer starts and reads it from the page.
//
// VitePress has the browser fetch a page's script ahead of time, in the variant
// for a page VitePress opens itself (`.lean.js`). `./theme/source-route.mjs` opens
// this one, with the other variant.
//
// Throws when the shell has no explorer on it.
export function pageHtml(shell, path, title, html) {
    if (!shell.includes(PLACE)) {
        throw new Error('The page `source/index.md` doesn\'t show `<SourceExplorer />`, which the ' +
            'pages of the published source files are made from. Delete it and run `jp vite sync` ' +
            'to write it again.')
    }

    return shell
        .replace(/(<link rel="modulepreload" href="[^"]*)\.lean\.js"/g, '$1.js"')
        .replace(/<title>[^<]*<\/title>/, () => `<title>${escapeHtml(title)}</title>`)
        .replace(PLACE, () => `<noscript class="source-static">${STATIC_STYLE}` +
            `<div class="source-view" data-path="${escapeHtml(path)}">${html}</div></noscript>`)
}
