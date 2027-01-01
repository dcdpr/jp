import assert from 'node:assert/strict'
import { test } from 'node:test'

import { highlightedLines, highlightOptions, languageOf } from '../site/jp-vite/source-highlight.mjs'

test('a file is highlighted by its extension, or by its name', () => {
    assert.equal(languageOf('crates/x/src/lib.rs'), 'rust')
    assert.equal(languageOf('docs/.vitepress/config.MTS'), 'typescript')
    assert.equal(languageOf('Cargo.lock'), 'toml')
    assert.equal(languageOf('tools/Dockerfile'), 'docker')
    assert.equal(languageOf('justfile'), 'just')
    assert.equal(languageOf('LICENSE'), 'txt')
    assert.equal(languageOf('notes.unknown'), 'txt')
    assert.equal(languageOf('src/constructor'), 'txt')
    assert.equal(languageOf('src/a.constructor'), 'txt')
})

const KEYWORD = { '--shiki-light': '#c00', '--shiki-dark': '#f00' }
const TEXT = { '--shiki-light': '#000', '--shiki-dark': '#fff' }

// An explorer whose highlighter knows `rust`, and colors `fn` as a keyword and
// everything else as text, a token for each word and each run of whitespace.
// `loaded` names the languages it was asked to load.
function explorer(options = {}) {
    const loaded = []

    return {
        loaded,
        options,
        highlighter: {
            getLoadedLanguages: () => loaded,
            async loadLanguage(language) {
                if (language !== 'rust') throw new Error('no such language')
                loaded.push(language)
            },
            codeToTokens(code, given) {
                assert.deepEqual(given, { ...options, lang: 'rust' })
                return {
                    tokens: code.split('\n').map(line => (line.match(/\s+|\S+/g) ?? []).map(content => ({
                        content,
                        htmlStyle: content === 'fn' ? KEYWORD : TEXT,
                    }))),
                }
            },
        },
    }
}

// Merge adjacent tokens with the same style, attach whitespace to the preceding
// token, and preserve empty lines.
test('a line is its text in pieces, each with the index of a style', async () => {
    const given = explorer({ defaultColor: false })

    assert.deepEqual(await highlightedLines(given, ['fn a b', '', '  fn', ''], 'rust'), {
        styles: ['--shiki-light:#c00;--shiki-dark:#f00', '--shiki-light:#000;--shiki-dark:#fff'],
        lines: [[0, 'fn ', 1, 'a b'], [], [1, '  ', 0, 'fn'], []],
    })
})

test('a language is loaded once', async () => {
    const given = explorer()

    await highlightedLines(given, ['fn'], 'rust')
    await highlightedLines(given, ['fn'], 'rust')

    assert.deepEqual(given.loaded, ['rust'])
})

test('a token of a single theme is styled by its color', async () => {
    const highlighter = {
        getLoadedLanguages: () => ['rust'],
        codeToTokens: () => ({ tokens: [[{ content: 'fn', color: '#c00' }, { content: 'a' }]] }),
    }

    assert.deepEqual(await highlightedLines({ highlighter, options: {} }, ['fna'], 'rust'), {
        styles: ['color:#c00', ''],
        lines: [[0, 'fn', 1, 'a']],
    })
})

test('a file that cannot be highlighted keeps its lines as text', async (t) => {
    const warn = t.mock.method(console, 'warn', () => {})
    const lines = ['if a < b {', '}']
    const plain = { styles: [], lines }

    assert.deepEqual(await highlightedLines({ highlighter: null, options: {} }, lines, 'rust'), plain)
    assert.deepEqual(await highlightedLines(explorer(), lines, 'txt'), plain)
    assert.equal(warn.mock.callCount(), 0)

    assert.deepEqual(await highlightedLines(explorer(), lines, 'cobol'), plain)
    assert.deepEqual(warn.mock.calls[0].arguments, [
        '[jp-vite] failed to highlight cobol: no such language',
    ])
})

// The colors are the site's: its own themes and replacements, or VitePress's.
test('the options follow the site\'s markdown configuration', () => {
    const defaults = highlightOptions()
    assert.deepEqual(defaults.themes, { light: 'github-light', dark: 'github-dark' })
    assert.equal(defaults.defaultColor, false)
    assert.equal(defaults.colorReplacements['github-light']['#6a737d'], '#62687b')

    const single = highlightOptions({ theme: 'nord', colorReplacements: { nord: { '#fff': '#eee' } } })
    assert.equal(single.theme, 'nord')
    assert.equal(single.themes, undefined)
    assert.deepEqual(single.colorReplacements.nord, { '#fff': '#eee' })
})
