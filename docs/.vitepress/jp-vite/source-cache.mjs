import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'

// The highlighted lines of the files a static build published, kept in
// VitePress's cache directory for the next build.
//
// Highlighting is most of the work of publishing a repository's source, and few
// files change between two builds. An entry is found by the file's language and
// text, so a file that moved or was reverted is found too. The whole cache is
// dropped when something else that decides the result changed; see `cacheStamp`.

// The cache's file, below VitePress's cache directory.
const CACHE_FILE = 'jp-vite/source-highlight.json'

function digest(...parts) {
    const hash = createHash('sha256')
    for (const part of parts) hash.update(part).update('\0')

    return hash.digest('hex')
}

// What the highlighted lines depend on besides a file's text and language: the
// VitePress release, which brings Shiki with its grammars and themes; the
// revision of these site files; and the site's own themes and grammars.
//
// `null` when the VitePress release can't be told, and nothing is cached.
export function cacheStamp(srcDir, explorer, settings) {
    let version
    try {
        version = createRequire(resolve(srcDir, 'package.json'))('vitepress/package.json').version
    } catch {
        return null
    }

    return digest(
        version,
        settings.revision ?? '',
        JSON.stringify([explorer.options, explorer.languages ?? []]),
    )
}

// The cache in `cacheDir`, holding what an earlier build with the same `stamp`
// saved.
//
// `lines` answers the highlighted lines of `text`, calling `highlight` for them
// when the cache has none. `save` writes the entries asked for since the cache
// was opened, so those of files that are gone are dropped. A cache file that is
// missing or can't be read is an empty cache.
export function openCache(cacheDir, stamp) {
    const file = resolve(cacheDir, CACHE_FILE)
    let stored = {}
    try {
        const read = JSON.parse(readFileSync(file, 'utf-8'))
        if (read.stamp === stamp) stored = read.entries
    } catch { /* nothing cached yet */ }

    const entries = {}

    return {
        async lines(language, text, highlight) {
            const key = digest(language, text)
            const found = entries[key] ?? stored[key] ?? await highlight()
            // Lines without styles weren't highlighted, which may be a failure
            // that the next build doesn't have.
            if (found.styles.length > 0) entries[key] = found

            return found
        },
        save() {
            mkdirSync(dirname(file), { recursive: true })
            writeFileSync(file, JSON.stringify({ stamp, entries }))
        },
    }
}
