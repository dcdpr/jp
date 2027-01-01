import { posix } from 'node:path'

import { embedSections } from './embed.mjs'
import { escapeHtml } from './escape-html.mjs'
import { joinInlineCode } from './join-inline-code.mjs'
import { metadataHeader } from './meta-header.mjs'
import { devServer, editableWorkflows, sourceServer } from './middleware.mjs'
import { redirectServer, writeRedirects } from './redirects.mjs'
import { knownDocuments, linkMentions, relativeHref } from './references.mjs'
import { readSettings } from './settings.mjs'
import { slugify } from './slugify.mjs'
import { eligibleFiles, sourceSettings, workspaceRoot } from './source-files.mjs'
import { highlightOptions } from './source-highlight.mjs'
import { keepExplorerLinks, setSourceLink, sourceLink, workspaceEntry } from './source-links.mjs'
import { writeSource } from './source.mjs'
import { renderTaskLists, ticketItemText } from './tasklist.mjs'
import { wikiSidebar } from './wiki.mjs'

// What the RFD, ticket, and wiki pages need from the VitePress configuration.
//
// A project's `.vitepress/config.mts` passes its own configuration through
// `withJpVite`, which adds this to it:
//
//     import { defineConfig } from 'vitepress'
//     import { withJpVite } from './jp-vite/config.mjs'
//
//     export default defineConfig(withJpVite({ title: 'My Project' }))
//
// Hooks the project sets as well (`markdown.preConfig`, `markdown.config`,
// `markdown.shikiSetup`, `transformPageData`, `buildEnd`) run after these, and
// lists are joined, so neither side has to know what the other adds. A slug
// function, a wiki sidebar, or an edit link the project sets itself is kept.

// The project's configuration, with the RFD, ticket, and wiki pages' needs
// added.
export function withJpVite(config = {}) {
    const settings = readSettings()
    const markdown = config.markdown ?? {}
    const vite = config.vite ?? {}
    const server = vite.server ?? {}
    const watch = server.watch ?? {}
    const optimizeDeps = vite.optimizeDeps ?? {}
    // What the source explorer needs from this run: whether Vite is building
    // the static site, and Shiki's highlighter, once VitePress has made it,
    // with the options that give the colors of the site's code blocks and the
    // languages the site adds; and whether its addresses leave out `.html`.
    const explorer = {
        build: false,
        cleanUrls: config.cleanUrls ?? false,
        highlighter: null,
        options: highlightOptions(markdown),
        languages: markdown.languages ?? [],
    }

    return {
        ...config,
        themeConfig: withSearch(
            withEditLink(withWikiSidebar(config.themeConfig ?? {}, settings), settings),
        ),
        markdown: {
            ...markdown,
            // The anchors `jp wiki check` computes, whatever VitePress's
            // default becomes. See `./slugify.mjs`.
            anchor: { slugify, ...markdown.anchor },
            shikiSetup: chain((highlighter) => {
                explorer.highlighter = highlighter
            }, markdown.shikiSetup),
            // VitePress initializes its markdown-it singleton from two
            // concurrent `configResolved` hooks (for page rendering and local
            // search), so `preConfig` and `config` can run twice on the same
            // renderer. Registering the rules twice would run a second
            // `escapeDocumentHtml` pass after `compactMetadata` has already
            // emitted the metadata header HTML, escaping the header into raw
            // text.
            preConfig: chain(oncePerRenderer((md) => {
                // Collapse newlines inside inline backtick spans before any
                // block parsing runs. See `./join-inline-code.mjs` for why.
                md.core.ruler.after('normalize', 'join_multiline_inline_code', joinInlineCode)
            }), markdown.preConfig),
            config: chain(oncePerRenderer((md) => {
                escapeInlineCodeInterpolation(md)
                // First, so the HTML the rules below add is left alone. See
                // `./escape-html.mjs`.
                escapeDocumentHtml(md)
                // Before the links are rewritten, so the links an embed adds
                // are rewritten like any other. See `./embed.mjs`.
                embedSections(md)
                EXPLORERS.set(md, explorer)
                rewriteSourceLinks(md, explorer)
                linkDocumentMentions(md)
                // After the embeds, so an embedded checklist renders too. See
                // `./tasklist.mjs`.
                md.core.ruler.push('jp_vite_task_lists', (state) => {
                    renderTaskLists(state.tokens, state.Token, ticketChecklistItems(state))
                })
                // Last, so the header keeps the links the rules above made.
                compactMetadata(md)
            }), markdown.config),
        },
        // RFDs and tickets aren't in the sidebar, so VitePress's prev/next links
        // would point at whatever page happens to sit next to them in the
        // config. They're indexed documents, not a reading order. Wiki pages
        // are: theirs follow the sidebar.
        transformPageData: chain((pageData) => {
            if (isDocumentPage(pageData.relativePath, readSettings(), ['rfd', 'ticket'])) {
                pageData.frontmatter.prev ??= false
                pageData.frontmatter.next ??= false
            }
        }, config.transformPageData),
        buildEnd: chain(
            chain(writeRedirects, siteConfig => writeSource(siteConfig, explorer)),
            config.buildEnd,
        ),
        vite: {
            ...vite,
            plugins: [
                {
                    name: 'jp-vite-source-mode',
                    config(_config, { command }) {
                        explorer.build = command === 'build'
                    },
                },
                redirectServer,
                ...devServer,
                sourceServer(explorer),
                ...(vite.plugins ?? []),
            ],
            // Preflight state from `jp vite serve`: which workflows accept
            // writes, and any blocking version-skew or stale-file error.
            // Static builds are always read-only with no error.
            define: {
                ...vite.define,
                __JP_VITE_EDITABLE__: JSON.stringify(editableWorkflows()),
                __JP_VITE_PROBLEM__: JSON.stringify(process.env.JP_VITE_PROBLEM || null),
            },
            server: {
                // The site is served wherever the user reaches it from (a
                // tailnet name, a LAN address), so any `Host` is accepted. A
                // project that wants Vite's check sets `allowedHosts` itself.
                allowedHosts: true,
                ...server,
                // The boards persist themselves through the dev server, and own
                // their in-memory state. Their files aren't part of the module
                // graph, so a write must not trigger a reload; a manual refresh
                // re-reads them.
                watch: {
                    ...watch,
                    ignored: [
                        '**/.priority.json',
                        '**/.board.json',
                        ...[watch.ignored ?? []].flat(),
                    ],
                },
            },
            // Both boards import SortableJS on demand, which Vite would
            // otherwise discover mid-session and answer with a full page
            // reload. Pre-bundling it means the first visit to a board is just
            // a board.
            optimizeDeps: {
                ...optimizeDeps,
                include: ['sortablejs', ...(optimizeDeps.include ?? [])],
            },
        },
    }
}

// Run `first`, then `second` when the project set one, passing both the same
// arguments. Waits for `first` when it returns a promise.
function chain(first, second) {
    if (!second) return first

    return function (...args) {
        const result = first.apply(this, args)
        if (result && typeof result.then === 'function') {
            return result.then(() => second.apply(this, args))
        }
        return second.apply(this, args)
    }
}

// Wrap a markdown-it configuration hook so it runs at most once per renderer
// instance.
export function oncePerRenderer(configure) {
    const configured = new WeakSet()

    return (md) => {
        if (configured.has(md)) return
        configured.add(md)
        return configure(md)
    }
}

// Whether a page is a document of one of `kinds`, or one of their index pages.
function isDocumentPage(relativePath, settings, kinds = ['rfd', 'ticket', 'wiki']) {
    return kinds.some((kind) => {
        const route = settings[kind]?.route
        return route && relativePath.startsWith(`${route}/`)
    })
}

// `themeConfig` with the wiki's sidebar for the wiki's pages, in reading order.
// See `./wiki.mjs`.
//
// A sidebar the project gives every page stays on every other page. The
// sidebar is read when the configuration loads, so a page added while the dev
// server runs shows in it once the server restarts.
function withWikiSidebar(themeConfig, settings) {
    const sidebar = wikiSidebar(settings)
    if (!sidebar) return themeConfig

    const key = `/${settings.wiki.route}/`
    const existing = themeConfig.sidebar
    if (existing && !Array.isArray(existing) && existing[key]) return themeConfig

    const others = !existing ? {} : Array.isArray(existing) ? { '/': existing } : existing

    return { ...themeConfig, sidebar: { ...others, [key]: sidebar } }
}

// `themeConfig` with a link from each page to the forge's editor for its file
// on the default branch, when the settings name a repository.
//
// Without a default branch, the link opens the file instead, one click from
// editing it: the forge's editor needs a branch's name. On a dev server `jp
// vite serve` started, wiki pages are edited in place as well.
function withEditLink(themeConfig, settings) {
    if (themeConfig.editLink || !settings.repository) return themeConfig

    const dir = settings.site === '.' ? '' : `${settings.site}/`
    const editLink = settings.branch
        ? { pattern: `${settings.repository}/edit/${settings.branch}/${dir}:path`, text: 'Edit this page on GitHub' }
        : { pattern: `${settings.repository}/blob/HEAD/${dir}:path`, text: 'View or edit this page on GitHub' }

    return { ...themeConfig, editLink }
}

// `themeConfig` with VitePress's built-in local search, so the RFDs, tickets,
// and wiki pages can be searched together from every page.
//
// A search the project configures itself, including `false`, is kept.
export function withSearch(themeConfig) {
    if (themeConfig.search !== undefined) return themeConfig

    return { ...themeConfig, search: { provider: 'local' } }
}

// On a ticket page, return a function that maps a task-list item's inline token
// to the lookup text for `jp ticket edit --check`. Return `undefined` on other
// pages. See `ticketItemText` in `./tasklist.mjs`.
function ticketChecklistItems(state) {
    const page = state.env?.relativePath
    if (!page || !isDocumentPage(page, readSettings(), ['ticket'])) return undefined

    return ticketItemText(state.env, state.src)
}

// Render the metadata block an RFD, ticket, or wiki page opens with as a
// compact header. See `./meta-header.mjs`.
function compactMetadata(md) {
    md.core.ruler.push('jp_vite_metadata_header', (state) => {
        const page = state.env?.relativePath
        const settings = readSettings()
        if (!page) return

        const kind = ['wiki', 'ticket', 'rfd']
            .find(kind => settings[kind] && page.startsWith(`${settings[kind].route}/`))
        if (!kind) return

        metadataHeader(state.tokens, state.Token, { kind })
    })
}

// Show raw HTML in an RFD, ticket, or wiki page as text, so a placeholder such
// as `<id>` written outside a code span can't fail the site build. See
// `./escape-html.mjs`.
//
// An embedded section is parsed as its own page, so this runs there too.
function escapeDocumentHtml(md) {
    md.core.ruler.push('jp_vite_escape_html', (state) => {
        const page = state.env?.relativePath
        if (!page || !isDocumentPage(page, readSettings())) return

        escapeHtml(state.tokens, state.Token, (content) => {
            const children = []
            state.md.inline.parse(content, state.md, state.env, children)
            return children
        })
    })
}

// Escape `{{ }}` inside inline code spans so Vue's template compiler doesn't
// try to evaluate them. Fenced code blocks are already safe (VitePress adds
// `v-pre` to `<pre>` tags), but inline code (backticks) is not.
function escapeInlineCodeInterpolation(md) {
    md.renderer.rules.code_inline = (tokens, idx) => {
        const escaped = md.utils.escapeHtml(tokens[idx].content)
            .replace(/\{\{/g, '&#123;&#123;')
            .replace(/\}\}/g, '&#125;&#125;')
        return `<code>${escaped}</code>`
    }
}

// Link the RFDs, tickets, and wiki pages an RFD, ticket, or wiki page names in
// its text, such as `RFD 042`, `T-005zd00`, or `W-0a1b2c3#turn`, to their
// pages. A name of a document that doesn't exist stays text. See
// `./references.mjs`.
//
// Runs at parse time, so VitePress's link render rule treats the links like
// ones written by hand. The documents are read on every page, so one created
// while the dev server runs is linked from the next page rendered.
function linkDocumentMentions(md) {
    md.core.ruler.push('link_document_mentions', (state) => {
        const page = state.env?.relativePath
        const settings = readSettings()
        if (!page || !isDocumentPage(page, settings)) return

        const known = knownDocuments(settings)
        linkMentions(state.tokens, state.Token, label => relativeHref(page, known.get(label)))
    })
}

// What `withJpVite` knows of the source explorer, by the markdown renderer it set
// up.
const EXPLORERS = new WeakMap()

// What a source link needs besides the page it is on, as `sourceLink` in
// `./source-links.mjs` takes it. Read anew for each page, so a changed setting or
// a file staged while the dev server runs counts from the next one.
function sourceContext(explorer) {
    const settings = readSettings()
    const { enable, publish } = sourceSettings(settings)
    const root = workspaceRoot(settings)

    return {
        settings,
        root,
        // The dev server serves the files itself. A static build has them only
        // when it publishes them.
        explorer: enable && (publish || !explorer.build),
        cleanUrls: explorer.cleanUrls,
        eligible: () => eligibleFiles(settings, root),
    }
}

// The workspace as `md-html-node` asks for it while it renders a page in place of
// `md`, a renderer `withJpVite` set up.
export function workspaceOf(md) {
    const context = sourceContext(EXPLORERS.get(md))

    return { entry: path => workspaceEntry(path, context) }
}

// Check each source link of a page, a relative link to a workspace file or
// directory that is no page of the site, and point it at the source explorer
// or at the repository. The markdown keeps a plain relative link, which stays
// clickable in a checkout and on the forge. See `./source-links.mjs`.
//
// A link to a file or to lines that aren't there throws, which fails a build
// and shows on the page in the dev server. VitePress's dead-link check can't
// say so itself: it knows the site's pages, not the workspace's files.
//
// Runs at parse time, before VitePress's link render rule, which then reads a
// link to the repository as an external one, and leaves one to the explorer as
// it is; see `keepExplorerLinks`.
function rewriteSourceLinks(md, explorer) {
    md.core.ruler.push('jp_vite_source_links', (state) => {
        const page = state.env?.relativePath
        if (!page) return

        const shared = sourceContext(explorer)
        const pageDir = posix.dirname(posix.join(shared.settings.site, page))
        const context = { ...shared, page, pageDir }
        keepExplorerLinks(state.md)

        for (const token of state.tokens) {
            if (token.type !== 'inline' || !token.children) continue
            for (const child of token.children) {
                if (child.type !== 'link_open') continue
                const url = sourceLink(child.attrGet('href'), context)
                if (url) setSourceLink(child, url)
            }
        }
    })
}
