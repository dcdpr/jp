import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'

import { knownDocuments } from './references.mjs'
import { readSettings } from './settings.mjs'

// Short links, and routes for pages that moved.
//
// An RFD, ticket, or wiki page is reached by its id as well as by its full
// path. The slug in the full path changes when a title is reworded and the id
// doesn't, so the short link is the one worth pasting into a commit message or
// an issue:
//
// - RFDs: `/rfd/101`, `/rfd-101`, and `/RFD-101` land on
//   `/rfd/101-conversation-labels`.
// - Tickets: `/ticket/005zd00`, `/ticket/T-005zd00`, and `/T-005zd00` land on
//   `/ticket/005zd00-slug`, as do `/ticket/t-005zd00` and `/t-005zd00`.
// - Wiki pages: `/wiki/0a1b2c3`, `/wiki/W-0a1b2c3`, and `/W-0a1b2c3` land on
//   `/wiki/0a1b2c3-slug`, as do `/wiki/w-0a1b2c3` and `/w-0a1b2c3`.
// - Moved pages: each route in `plugins.command.vite.options.redirects` lands
//   where it maps to, a route or a wiki page id, so a page renamed later
//   doesn't break the redirect.
//
// The prefix of a short link (`rfd-`, `T-`, `W-`) is accepted in lower and in
// upper case, since prose spells an RFD `RFD 101` and a link typed from it
// follows. The static host matches paths case-sensitively, so those two
// spellings are the ones that resolve: `/Rfd-101` does not.
//
// Uses the same document set returned by `knownDocuments` for inline prose
// links.
//
// Drafts get no short link: draft numbers are recycled once a draft is promoted
// or dropped, so `/rfd/drafts/D38` would resolve to a different document
// depending on when it is opened. Their full paths carry the title slug, which
// makes a stale link obvious rather than silently wrong.
//
// GitHub Pages has no redirect table, so each redirect is a stub page that
// bounces the browser, carrying the query string and `#fragment` across.
// `cleanUrls` means a request for `/rfd/101` is answered with `rfd/101.html`,
// the same way every other page on the site is served.
//
// A link preview (a chat app's card for a pasted link) reads the stub without
// following its refresh, so the stub carries the target page's `<title>` and
// description tags, and the card shows the page rather than the redirect.

// Return all site redirects as a map from source route to target route.
// `srcDir` is the VitePress source directory.
//
// Throws if a configured redirect points to a non-existent wiki page ID.
export function siteRedirects(srcDir, settings = readSettings()) {
    const redirects = new Map()
    const known = knownDocuments(settings, srcDir)

    for (const [label, file] of known) {
        for (const from of shortLinks(label, settings)) redirects.set(from, routeOf(file))
    }

    for (const [from, to] of Object.entries(settings.redirects ?? {})) {
        if (!to.startsWith('W-')) {
            redirects.set(from, to)
            continue
        }
        const file = known.get(to)
        if (!file) {
            throw new Error(
                `\`plugins.command.vite.options.redirects\` sends \`${from}\` to ${to}, and no ` +
                    `wiki page has that id.`,
            )
        }
        redirects.set(from, routeOf(file))
    }

    return redirects
}

// Return the short-link routes for a document label from `knownDocuments`
// (`042`, `T-005zd00`, or `W-0a1b2c3`). Drafts (such as `D12`) have no short
// links.
function shortLinks(label, settings) {
    const [, prefix, id] = label.match(/^([TW])-(.+)$/) ?? []
    if (prefix === 'T') {
        const tickets = settings.ticket.route
        return [
            `/${tickets}/${id}`,
            ...cases('T-').flatMap(p => [`/${tickets}/${p}${id}`, `/${p}${id}`]),
        ]
    }
    if (prefix === 'W') {
        const wiki = settings.wiki.route
        return [
            `/${wiki}/${id}`,
            ...cases('W-').flatMap(p => [`/${wiki}/${p}${id}`, `/${p}${id}`]),
        ]
    }
    if (/^\d{3}$/.test(label)) {
        const rfds = settings.rfd.route
        return [`/${rfds}/${label}`, ...cases(`${rfds}-`).map(p => `/${p}${label}`)]
    }

    return []
}

// `prefix` as written, in lower case, and in upper case, without repeats.
function cases(prefix) {
    return [...new Set([prefix, prefix.toLowerCase(), prefix.toUpperCase()])]
}

// The site route of a document file below the source directory:
// `/rfd/101-conversation-labels` for `rfd/101-conversation-labels.md`.
function routeOf(file) {
    return `/${file.replace(/\.md$/, '')}`
}

// Where the stub for a redirect from `route` goes in the build output:
// `rfd/101.html` for `/rfd/101`, `old/index.html` for `/old/`.
function stubPath(outDir, route) {
    const path = route.endsWith('/') ? `${route}index` : route

    return resolve(outDir, `${path.slice(1)}.html`)
}

// Emit the redirect stubs into the build output. Call from `buildEnd`.
//
// A stub never replaces a page the build wrote: a redirect from a route that
// still has a page is a mistake, and the build stops on it.
export function writeRedirects(siteConfig, settings = readSettings()) {
    const base = siteConfig.site.base.replace(/\/$/, '')
    const written = new Map()
    for (const [from, to] of siteRedirects(siteConfig.srcDir, settings)) {
        const dest = stubPath(siteConfig.outDir, from)
        if (existsSync(dest)) {
            // On a case-insensitive filesystem `/rfd-101` and `/RFD-101` are one
            // file, already written as the stub for the same page.
            if (written.get(dest.toLowerCase()) === to) continue
            throw new Error(
                `The redirect from \`${from}\` would replace the page the site has there; drop ` +
                    `it from \`plugins.command.vite.options.redirects\`.`,
            )
        }
        mkdirSync(dirname(dest), { recursive: true })
        writeFileSync(dest, redirectPage(base + to, previewTags(siteConfig.outDir, to)))
        written.set(dest.toLowerCase(), to)
    }
}

// The `<title>`, description, and Open Graph tags of the built page at
// `route`, verbatim, or `null` when the build wrote no page there.
function previewTags(outDir, route) {
    const path = route.replace(/[?#].*$/, '')
    if (!path.startsWith('/')) return null
    const file = stubPath(outDir, path)
    if (!existsSync(file)) return null

    const head = readFileSync(file, 'utf-8').match(/<head>([\s\S]*?)<\/head>/)?.[1] ?? ''
    const tags = head.match(
        /<title>[\s\S]*?<\/title>|<meta (?:name="description"|property="og:[^"]*"|name="twitter:[^"]*")[^>]*>/g,
    )

    return tags ? tags.join('\n') : null
}

// The script carries the query string and fragment across, which the meta
// refresh drops; the meta refresh is the fallback when scripts are off.
//
// `preview` holds the target page's title and description tags; without them
// the stub is titled as a redirect.
function redirectPage(url, preview) {
    return `<!doctype html>
<html lang="en-US">
<head>
<meta charset="utf-8">
${preview ?? `<title>Redirecting to ${url}</title>`}
<link rel="canonical" href="${url}">
<meta name="robots" content="noindex">
<meta http-equiv="refresh" content="0; url=${url}">
<script>location.replace(${JSON.stringify(url)} + location.search + location.hash)</script>
</head>
<body><a href="${url}">Redirecting to ${url}</a></body>
</html>
`
}

// Strip trailing slashes from `route`, preserving `/` for the root.
function trimmed(route) {
    return route.replace(/\/+$/, '') || '/'
}

// Resolve `path` against `redirects` for the dev server, preferring an exact
// match before falling back to a trailing-slash-insensitive match.
export function redirectFor(redirects, path) {
    if (redirects.has(path)) return redirects.get(path)

    const wanted = trimmed(path)
    return [...redirects].find(([from]) => trimmed(from) === wanted)?.[1]
}

// Dev-server counterpart of the stub pages, so a redirect behaves the same
// locally as it does on the deployed site. The map is rebuilt per request:
// it's a few directory scans, and a page added since then works without a
// restart. A browser keeps the `#fragment` across a redirect on its own.
//
// A redirect to a missing wiki page fails the production build. In the dev
// server, log the error once and skip redirecting until the configuration is
// fixed so the rest of the site remains usable.
export const redirectServer = {
    name: 'jp-vite-redirects',
    configureServer(server) {
        let complaint = null
        server.middlewares.use((req, res, next) => {
            const [path, query] = (req.url || '').split('?')
            let redirects
            try {
                redirects = siteRedirects(server.config.root)
                complaint = null
            } catch (error) {
                if (error.message !== complaint) {
                    complaint = error.message
                    server.config.logger.error(`[jp-vite] ${error.message}`)
                }
                return next()
            }

            const target = redirectFor(redirects, path)
            if (!target) return next()

            res.statusCode = 302
            res.setHeader('Location', query ? `${target}?${query}` : target)
            res.end()
        })
    },
}
