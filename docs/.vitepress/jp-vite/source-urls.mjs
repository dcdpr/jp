import { lineFragment } from './lines.mjs'

// Where the source explorer and its pages are on the site.
//
// Every file and directory has an address of its own, its workspace path below
// `/source/`: `/source/crates/jp_llm/src/lib.rs`, and `/source/crates/jp_llm/`
// with a `/` for a directory. A static build writes a page for each, and in the
// browser one VitePress page, `/source/`, shows them all; see
// `./theme/source-route.mjs`.
//
// A static host can't answer every such address: it may refuse a dotfile, and it
// takes `a/index.html` for the directory `a/`. What the explorer shows there is
// written a second time, where any host finds it (`copyPath`), and the explorer
// reads that when the address itself has no page for the path. No Node imports,
// so the browser can use it too.

// The explorer's page, which shows the workspace root.
export const SOURCE_ROUTE = '/source/'

// The dev server's endpoint: `?tree=1` answers the index, and `?path=` what the
// explorer shows for one file or directory.
export const SOURCE_ENDPOINT = '/__source'

// The index a static build writes: the files the explorer has.
export const INDEX_FILE = 'source-index.json'

// The workspace-relative `path` as a URL writes it: each component encoded,
// the `/` between them kept.
export function encodePath(path) {
    return path.split('/').map(encodeURIComponent).join('/')
}

// The explorer's address for the file at `path`, or for the directory when
// `directory` is set, the workspace root when `path` is empty. `range` names the
// lines, `[start, end]`, if any. Without `cleanUrls`, a file's address ends in
// `.html`, as every page's does on such a site.
export function explorerUrl(path, { directory = false, range = null, cleanUrls = true } = {}) {
    if (path === '') return SOURCE_ROUTE

    const end = directory ? '/' : cleanUrls ? '' : '.html'
    const lines = range ? `#${lineFragment(range[0], range[1])}` : ''

    return `${SOURCE_ROUTE}${encodePath(path)}${end}${lines}`
}

// The workspace-relative path the explorer shows at the address `pathname`, `''`
// for the workspace root, or `null` for an address that isn't the explorer's.
// `route` is the explorer's page, with the site's base in front, and `cleanUrls`
// is as `explorerUrl` takes it.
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

// Where a static build writes the page of the file or directory at `path`, below
// its output directory: where a host looks for its address.
//
// Two paths can have the same page, such as the file `a/index.html` and the
// directory `a`.
export function pagePath(path, directory, cleanUrls = true) {
    if (path === '') return 'source/index.html'
    if (directory) return `source/${path}/index.html`

    return `source/${path}${cleanUrls && path.endsWith('.html') ? '' : '.html'}`
}

// Whether a host may refuse the address of `path`, because a part of it starts
// with a `.`. VitePress's preview server does, and GitHub's action for uploading
// a site leaves `.github` out of it.
export function isHidden(path) {
    return /(^|\/)\./.test(path)
}

// Where a static build writes the copy of what the explorer shows for `path`,
// below its output directory. No name in it starts with a `.`, and no two paths
// share one: a name that starts with a `.` or a `_` gets a `_` in front, which
// leaves `_index` for directories.
export function copyPath(path, directory) {
    const safe = path.replace(/(^|\/)(?=[._])/g, '$1_')

    return `source-copies/${safe}${directory ? '/_index' : ''}.html`
}

// The forge's address for `path` in the repository at `repository`: a
// directory when `directory` is set, a file otherwise, at the default branch.
export function repositoryUrl(repository, path, directory, range = null) {
    const lines = range ? `#${lineFragment(range[0], range[1])}` : ''

    return `${repository}/${directory ? 'tree' : 'blob'}/HEAD/${encodePath(path)}${lines}`
}
