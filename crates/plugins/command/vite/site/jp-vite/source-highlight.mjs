import { posix } from 'node:path'

// Syntax highlighting for the source explorer, by the Shiki highlighter
// VitePress makes for the site's code blocks. `withJpVite` takes it from
// VitePress's `markdown.shikiSetup` hook.
//
// A file's lines are kept as text and the number of a style, with each style
// written once per file. Shiki's own HTML writes the style out on every token,
// which makes a published file about eight times the size of its source.

// The language the highlighter reads a file as, by its extension.
const LANGUAGES = {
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
}

// The language of a file whose name says more than its extension does.
const NAMED = {
    'Cargo.lock': 'toml',
    Dockerfile: 'docker',
    Makefile: 'make',
    justfile: 'just',
}

// The language shown without highlighting.
export const PLAIN = 'txt'

// The themes VitePress highlights with when the site sets none.
const THEMES = { light: 'github-light', dark: 'github-dark' }

// The replacements VitePress makes in those themes for contrast. It keeps them
// to itself, so they are copied from its `highlight.ts`: a file then has the
// colors a code block on the site has.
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

// The highlighter's name for the language of the file at `path`, `txt` for one
// it isn't asked to highlight.
export function languageOf(path) {
    const name = posix.basename(path)
    const extension = posix.extname(name).slice(1).toLowerCase()

    return NAMED[name] ?? LANGUAGES[extension] ?? PLAIN
}

// The options for Shiki's `codeToTokens` that give the colors of the site's
// code blocks. `markdown` is the site's VitePress `markdown` configuration.
export function highlightOptions(markdown = {}) {
    const theme = markdown.theme ?? THEMES
    const colorReplacements = { ...COLOR_REPLACEMENTS, ...markdown.colorReplacements }

    // With two themes, each token carries both colors as CSS variables, and
    // the page picks one.
    return theme.light && theme.dark
        ? { themes: theme, defaultColor: false, colorReplacements }
        : { theme, colorReplacements }
}

// The CSS declarations that color `token`.
function styleOf(token) {
    const style = token.htmlStyle ?? (token.color ? { color: token.color } : {})

    return Object.entries(style).map(([name, value]) => `${name}:${value}`).join(';')
}

// `lines`, the lines of a file, highlighted as `language`: `{ styles, lines }`.
//
// `styles` holds CSS declarations. Each line is a list alternating the index of
// a style and the text it applies to, or a string for a line that isn't
// highlighted. Without a highlighter, or for a language it doesn't have, that
// is every line.
//
// `explorer` holds Shiki's `highlighter`, and the `options` for it from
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
        console.warn(`[jp-vite] can't highlight ${language}: ${error.message}`)
        return plain
    }

    const indices = new Map()
    const highlighted = tokenized.map((tokens) => {
        const line = []
        for (const token of tokens) {
            const style = styleOf(token)
            if (!indices.has(style)) indices.set(style, indices.size)
            const index = indices.get(style)

            // Whitespace has no color to show, so it joins the text before it.
            const joins = line.length > 0 && (line.at(-2) === index || token.content.trim() === '')
            if (joins) line[line.length - 1] += token.content
            else line.push(index, token.content)
        }

        return line
    })

    return { styles: [...indices.keys()], lines: highlighted }
}
