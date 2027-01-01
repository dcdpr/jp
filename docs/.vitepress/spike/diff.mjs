// Spike for T-25sh4wz: render every site page with both markdown-it and
// `md-html`, then write reduced HTML snapshots and a diff summary.
//
// Run from `docs/` after `just spike-md-html-build`:
//
//     yarn node .vitepress/spike/diff.mjs
//
// Both outputs are reduced to one line per tag or text run under
// `tmp/spike-md-html/diff/` (`site/<page>.txt` and `md-html/<page>.txt`) so
// `diff -u` shows structural and text differences. `summary.txt` aggregates
// tag/word count differences and total render times.
//
// `crates/internal/md-html-node/tests/parity.rs` reads `site/` as a snapshot
// under `cargo test` without Node. Re-run this script after editing documents
// to refresh the snapshot.
//
// Reduction strips elements that differ intentionally between renderers: all
// `<span>` elements (byte-range and syntax spans), HTML comments, and every
// attribute except `class`, `href`, `id`, and `type`.

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'

import { createMarkdownRenderer, resolveConfig } from 'vitepress'

import { workspaceOf } from '../jp-vite/config.mjs'
import { readSettings } from '../jp-vite/settings.mjs'
import { kindOf, loadModule, renderPage } from './md-html.mjs'

// Ensure the baseline renderer uses markdown-it.
delete process.env.JP_MD_HTML

const DOCS = resolve(import.meta.dirname, '../..')
const OUT = resolve(DOCS, '../tmp/spike-md-html/diff')
const KEPT_ATTRIBUTES = ['class', 'href', 'id', 'type']
const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0' }

function decode(text) {
    return text.replace(/&(#x?[0-9a-f]+|[a-z]+);/gi, (whole, name) => {
        if (name[0] !== '#') return ENTITIES[name] ?? whole

        const hex = name[1] === 'x' || name[1] === 'X'
        return String.fromCodePoint(Number.parseInt(name.slice(hex ? 2 : 1), hex ? 16 : 10))
    })
}

// Format a tag with only the attributes relevant to parity comparison.
function tagLine(tag) {
    const closing = tag.startsWith('</')
    const name = tag.match(/^<\/?([A-Za-z][\w-]*)/)?.[1] ?? '?'
    if (closing) return `</${name}>`

    const kept = []
    for (const [, key, value] of tag.matchAll(/\s([\w:@-]+)="([^"]*)"/g)) {
        if (KEPT_ATTRIBUTES.includes(key)) kept.push(`${key}="${decode(value)}"`)
    }

    return `<${[name, ...kept.sort()].join(' ')}>`
}

// Reduce `html` to one line per retained tag or whitespace-collapsed text run.
function reduce(html) {
    const lines = []
    let text = ''
    const flush = () => {
        // Heading permalinks use a zero-width space as their link text.
        const run = decode(text).replaceAll('\u200b', '').replace(/\s+/g, ' ').trim()
        if (run) lines.push(run)
        text = ''
    }

    for (const token of html.match(/<!--[\s\S]*?-->|<[^>]*>|[^<]+/g) ?? []) {
        if (token.startsWith('<!--')) continue
        if (!token.startsWith('<')) {
            text += token
            continue
        }
        if (/^<\/?span[\s>]/.test(token)) continue

        flush()
        lines.push(tagLine(token))
    }
    flush()

    return lines
}

function count(keys) {
    const counts = new Map()
    for (const key of keys) counts.set(key, (counts.get(key) ?? 0) + 1)
    return counts
}

// Accumulate per-key count differences between `site` and `ours` into `totals`.
function tally(totals, site, ours) {
    for (const key of new Set([...site.keys(), ...ours.keys()])) {
        const [a, b] = [site.get(key) ?? 0, ours.get(key) ?? 0]
        if (a === b) continue

        const total = totals.get(key) ?? { site: 0, ours: 0, documents: 0 }
        total.site += a
        total.ours += b
        total.documents += 1
        totals.set(key, total)
    }
}

// Return opening tags with per-instance `href` and `id` attributes stripped.
function tags(lines) {
    return lines
        .filter(line => line.startsWith('<') && !line.startsWith('</'))
        .map(line => line.replace(/ (?:href|id)="[^"]*"/g, ''))
}

function words(lines) {
    return lines.filter(line => !line.startsWith('<')).flatMap(line => line.split(' '))
}

function table(title, totals, limit) {
    const rows = [...totals.entries()]
        .sort(([, a], [, b]) => Math.abs(b.site - b.ours) - Math.abs(a.site - a.ours))
        .slice(0, limit)
        .map(([key, { site, ours, documents }]) =>
            `${String(site).padStart(7)} ${String(ours).padStart(7)} ${String(documents).padStart(5)}  ${key}`)

    return [`${title} (${totals.size} in all)`, '   site md-html  docs', ...rows, ''].join('\n')
}

function write(file, content) {
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, content)
}

const config = await resolveConfig(DOCS, 'build', 'production')
const md = await createMarkdownRenderer(config.srcDir, config.markdown, config.site.base, config.logger)
const module = loadModule()
const settings = readSettings()

const tagTotals = new Map()
const wordTotals = new Map()
const time = { site: 0, ours: 0 }
const bytes = { source: 0, site: 0, ours: 0 }
let documents = 0
let same = 0

for (const page of [...config.pages].sort()) {
    const file = resolve(config.srcDir, page)
    const src = readFileSync(file, 'utf-8')
    const env = () => ({
        path: file,
        relativePath: page,
        cleanUrls: config.cleanUrls,
        includes: [],
        realPath: file,
        localeIndex: 'root',
    })

    let start = performance.now()
    const site = await md.renderAsync(src, env())
    time.site += performance.now() - start

    start = performance.now()
    // Join both HTML and template parts so mounted component tags match the
    // baseline markdown-it output.
    const ours = renderPage(module, src, env(), settings, kindOf(page, settings), workspaceOf(md)).parts
        .map(part => part.html ?? part.template)
        .join('\n')
    time.ours += performance.now() - start

    const [siteLines, ourLines] = [reduce(site), reduce(ours)]
    write(resolve(OUT, 'site', `${page}.txt`), `${siteLines.join('\n')}\n`)
    write(resolve(OUT, 'md-html', `${page}.txt`), `${ourLines.join('\n')}\n`)

    documents += 1
    bytes.source += Buffer.byteLength(src)
    bytes.site += Buffer.byteLength(site)
    bytes.ours += Buffer.byteLength(ours)
    if (siteLines.join('\n') === ourLines.join('\n')) same += 1
    tally(tagTotals, count(tags(siteLines)), count(tags(ourLines)))
    tally(wordTotals, count(words(siteLines)), count(words(ourLines)))
}

write(resolve(OUT, 'summary.txt'), [
    `documents: ${documents}, of which ${same} reduce to the same lines`,
    `source: ${bytes.source} bytes; HTML: site ${bytes.site} bytes, md-html ${bytes.ours} bytes`,
    `render time (single pass): site ${Math.round(time.site)} ms, md-html ${Math.round(time.ours)} ms`,
    '',
    table('Tags with count differences', tagTotals, 200),
    table('Words with count differences', wordTotals, 100),
].join('\n'))

console.log(`Wrote ${OUT}/summary.txt and reduced HTML for ${documents} documents.`)
// Exit immediately so idle worker handles from Shiki do not keep Node alive.
process.exit(0)
