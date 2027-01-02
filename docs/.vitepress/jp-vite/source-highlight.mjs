import { posix } from 'node:path'

// Syntax highlighting for the source explorer using VitePress's Shiki instance
// (captured via the `markdown.shikiSetup` hook in `withJpVite`).
//
// Lines are stored as `[styleIndex, text, ...]` pairs with a per-file style
// table instead of Shiki's inline-styled HTML, avoiding roughly 8x size bloat
// in published pages.

// File extension to Shiki language ID map. A `Map` because file names such as
// `constructor` would match properties every plain object inherits.
const LANGUAGES = new Map(Object.entries({
    bash: 'bash',
    c: 'c',
    cjs: 'javascript',
    cpp: 'cpp',
    css: 'css',
    cts: 'typescript',
    diff: 'diff',
    fish: 'fish',
    go: 'go',
    h: 'c',
    hpp: 'cpp',
    html: 'html',
    ini: 'ini',
    java: 'java',
    js: 'javascript',
    json: 'json',
    json5: 'json5',
    jsonc: 'jsonc',
    jsx: 'jsx',
    kt: 'kotlin',
    lua: 'lua',
    md: 'markdown',
    mjs: 'javascript',
    mts: 'typescript',
    nix: 'nix',
    patch: 'diff',
    py: 'python',
    rb: 'ruby',
    rs: 'rust',
    scss: 'scss',
    sh: 'bash',
    sql: 'sql',
    svg: 'xml',
    swift: 'swift',
    toml: 'toml',
    ts: 'typescript',
    tsx: 'tsx',
    vue: 'vue',
    xml: 'xml',
    yaml: 'yaml',
    yml: 'yaml',
    zig: 'zig',
    zsh: 'bash',
}))

// Exact filenames mapped to Shiki language IDs.
const NAMED = new Map(Object.entries({
    'Cargo.lock': 'toml',
    Dockerfile: 'docker',
    Makefile: 'make',
    justfile: 'just',
}))

// Language ID used when syntax highlighting is skipped.
export const PLAIN = 'txt'

// Default Shiki light/dark themes matching VitePress.
const THEMES = { light: 'github-light', dark: 'github-dark' }

// Contrast adjustments copied from VitePress's `highlight.ts` so explorer code
// matches site code blocks.
const COLOR_REPLACEMENTS = {
    'github-light': {
        '#959da5': '#6c676f',
        '#28a745': '#0e790b',
        '#b08800': '#846312',
        '#e36209': '#c13617',
        '#3192aa': '#05728b',
        '#d73a49': '#c62739',
        '#22863a': '#11782a',
        '#6a737d': '#62687b',
        '#1b7c83': '#06747a',
        '#0366d6': '#0663d0',
        '#cb2431': '#c82430',
    },
    'github-dark': {
        '#586069': '#5b93a3',
        '#6a737d': '#818e99',
        '#ea4a5a': '#ef5564',
        '#2188ff': '#268bf9',
    },
}

// Resolve the Shiki language ID for `path`, falling back to `txt`.
export function languageOf(path) {
    const name = posix.basename(path)
    const extension = posix.extname(name).slice(1).toLowerCase()

    return NAMED.get(name) ?? LANGUAGES.get(extension) ?? PLAIN
}

// Build Shiki `codeToTokens` options matching the site's VitePress `markdown`
// configuration.
export function highlightOptions(markdown = {}) {
    const theme = markdown.theme ?? THEMES
    const colorReplacements = { ...COLOR_REPLACEMENTS, ...markdown.colorReplacements }

    // Dual-theme mode emits CSS variables per token so the page switches
    // light/dark via CSS.
    return theme.light && theme.dark
        ? { themes: theme, defaultColor: false, colorReplacements }
        : { theme, colorReplacements }
}

// Serialize a Shiki token's inline CSS declarations.
function styleOf(token) {
    const style = token.htmlStyle ?? (token.color ? { color: token.color } : {})

    return Object.entries(style).map(([name, value]) => `${name}:${value}`).join(';')
}

// Highlight `lines` as `language` and return `{ styles, lines }`.
//
// `styles` is a deduplicated table of CSS declaration strings. Each entry in
// `lines` alternates `[styleIndex, text, ...]`, or remains a plain string when
// highlighting is unavailable or skipped.
//
// `explorer` holds Shiki's `highlighter` and the `options` from
// `highlightOptions`.
export async function highlightedLines(explorer, lines, language) {
    const plain = { styles: [], lines }
    const { highlighter, options } = explorer
    if (!highlighter || language === PLAIN || lines.length === 0) return plain

    let tokenized
    try {
        if (!highlighter.getLoadedLanguages().includes(language)) {
            await highlighter.loadLanguage(language)
        }
        tokenized = highlighter.codeToTokens(lines.join('\n'), { ...options, lang: language }).tokens
    } catch (error) {
        console.warn(`[jp-vite] failed to highlight ${language}: ${error.message}`)
        return plain
    }

    const indices = new Map()
    const highlighted = tokenized.map((tokens) => {
        const line = []
        for (const token of tokens) {
            const style = styleOf(token)
            if (!indices.has(style)) indices.set(style, indices.size)
            const index = indices.get(style)

            // Merge adjacent tokens sharing a style, and attach whitespace to
            // the preceding token.
            const joins = line.length > 0 && (line.at(-2) === index || token.content.trim() === '')
            if (joins) line[line.length - 1] += token.content
            else line.push(index, token.content)
        }

        return line
    })

    return { styles: [...indices.keys()], lines: highlighted }
}
