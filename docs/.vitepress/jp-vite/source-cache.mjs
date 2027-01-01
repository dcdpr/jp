import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'

// Content-addressed cache of syntax-highlighted source files stored under
// VitePress's cache directory across static builds.
//
// Highlighting dominates static-build time when publishing source files. Keying
// entries by language and file text preserves cache hits across renames and
// reverts. The cache is invalidated as a whole when VitePress, site files, or
// Shiki options change; see `cacheStamp`.

// Relative path of the highlight cache under VitePress's cache directory.
const CACHE_FILE = 'jp-vite/source-highlight.json'

function digest(...parts) {
    const hash = createHash('sha256')
    for (const part of parts) hash.update(part).update('\0')

    return hash.digest('hex')
}

// Compute the cache invalidation stamp from VitePress version, site-file
// revision, and Shiki themes and grammars. Returns `null` if the VitePress
// package version cannot be resolved (disabling caching).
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

// Open the highlight cache in `cacheDir` for `stamp`.
//
// `lines()` returns cached highlighted lines or invokes `highlight()` on a
// miss. `save()` persists only entries requested during this build, evicting
// unused files. Missing or corrupt cache files start empty.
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
            // Do not cache unhighlighted fallback output in case highlighting
            // succeeds on a later build.
            if (found.styles.length > 0) entries[key] = found

            return found
        },
        save() {
            mkdirSync(dirname(file), { recursive: true })
            writeFileSync(file, JSON.stringify({ stamp, entries }))
        },
    }
}
