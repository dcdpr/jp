import { lineFragment } from './lines.mjs'

// URL and output-path mapping for the source explorer.
//
// Each workspace file or directory maps to `/source/<path>` (with a trailing
// `/` for directories). Static builds emit one HTML page per path, while client
// navigation renders everything through `/source/` (`./theme/source-route.mjs`).
//
// Paths that static hosts may reject or collide on (dotfiles, `index.html`, or
// `foo` vs `foo.html`) also write a bare HTML copy at `copyPath()` as a client
// fallback. Kept free of Node imports for browser reuse.

// Base route for the source explorer.
export const SOURCE_ROUTE = '/source/'

// Dev-server endpoint serving `?tree=1` (file list) and `?path=` (rendered HTML).
export const SOURCE_ENDPOINT = '/__source'

// Static build manifest listing all eligible source file paths.
export const INDEX_FILE = 'source-index.json'

// Percent-encode each segment of a workspace-relative path, preserving `/`
// separators.
export function encodePath(path) {
    return path.split('/').map(encodeURIComponent).join('/')
}

// Build the source explorer URL for `path` (workspace root when empty).
// Appends `.html` for files when `cleanUrls` is false.
export function explorerUrl(path, { directory = false, range = null, cleanUrls = true } = {}) {
    if (path === '') return SOURCE_ROUTE

    const end = directory ? '/' : cleanUrls ? '' : '.html'
    const lines = range ? `#${lineFragment(range[0], range[1])}` : ''

    return `${SOURCE_ROUTE}${encodePath(path)}${end}${lines}`
}

// Extract the workspace-relative path from a browser `pathname` under `route`,
// returning `''` for the root or `null` if outside `route`.
export function sourcePath(pathname, route = SOURCE_ROUTE, cleanUrls = true) {
    if (`${pathname}/` === route) return ''
    if (!pathname.startsWith(route)) return null

    const rest = pathname.slice(route.length)
    try {
        return decodeURIComponent(cleanUrls ? rest : rest.replace(/\.html$/, ''))
            .split('/')
            .filter(Boolean)
            .join('/')
    } catch {
        return null
    }
}

// Output file path under `outDir` for a static source explorer page. Colliding
// paths (such as directory `a` and file `a/index.html`) map to the same path.
export function pagePath(path, directory, cleanUrls = true) {
    if (path === '') return 'source/index.html'
    if (directory) return `source/${path}/index.html`

    return `source/${path}${cleanUrls && path.endsWith('.html') ? '' : '.html'}`
}

// Return `true` if any path segment starts with a dot (often blocked or omitted
// by static hosts and upload actions).
export function isHidden(path) {
    return /(^|\/)\./.test(path)
}

// Fallback HTML copy path under `outDir` with leading dots and underscores
// escaped via a `_` prefix so no segments are hidden or collide with `_index.html`.
export function copyPath(path, directory) {
    const safe = path.replace(/(^|\/)(?=[._])/g, '$1_')

    return `source-copies/${safe}${directory ? '/_index' : ''}.html`
}

// Build the forge URL for `path` on the repository's default branch (`HEAD`).
export function repositoryUrl(repository, path, directory, range = null) {
    const lines = range ? `#${lineFragment(range[0], range[1])}` : ''

    return `${repository}/${directory ? 'tree' : 'blob'}/HEAD/${encodePath(path)}${lines}`
}
