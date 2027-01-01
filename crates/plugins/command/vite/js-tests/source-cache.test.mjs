import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

import { cacheStamp, openCache } from '../site/jp-vite/source-cache.mjs'

const scratch = () => mkdtempSync(join(tmpdir(), 'jp-vite-source-cache-'))

const HIGHLIGHTED = { styles: ['color:#c00'], lines: [[0, 'fn']] }

// A highlighter answering `result`, and how often it was asked.
function counted(result = HIGHLIGHTED) {
    const highlight = async () => {
        highlight.calls++
        return result
    }
    highlight.calls = 0

    return highlight
}

test('a text highlighted by an earlier build is not highlighted again', async () => {
    const dir = scratch()
    const highlight = counted()
    const first = openCache(dir, 'a')
    await first.lines('rust', 'fn', highlight)
    first.save()

    assert.deepEqual(await openCache(dir, 'a').lines('rust', 'fn', highlight), HIGHLIGHTED)
    assert.equal(highlight.calls, 1)
})

test('another text, language, or stamp is highlighted anew', async () => {
    const dir = scratch()
    const highlight = counted()
    const first = openCache(dir, 'a')
    await first.lines('rust', 'fn', highlight)
    first.save()

    await openCache(dir, 'a').lines('rust', 'fn ', highlight)
    await openCache(dir, 'a').lines('toml', 'fn', highlight)
    await openCache(dir, 'b').lines('rust', 'fn', highlight)
    assert.equal(highlight.calls, 4)
})

test('an entry the last build did not ask for is dropped', async () => {
    const dir = scratch()
    const highlight = counted()
    const first = openCache(dir, 'a')
    await first.lines('rust', 'fn', highlight)
    first.save()
    openCache(dir, 'a').save()

    await openCache(dir, 'a').lines('rust', 'fn', highlight)
    assert.equal(highlight.calls, 2)
})

test('lines that could not be highlighted are not kept', async () => {
    const dir = scratch()
    const highlight = counted({ styles: [], lines: ['fn'] })
    const first = openCache(dir, 'a')
    await first.lines('rust', 'fn', highlight)
    first.save()

    await openCache(dir, 'a').lines('rust', 'fn', highlight)
    assert.equal(highlight.calls, 2)
})

test('a cache file cut short is an empty cache', async () => {
    const dir = scratch()
    mkdirSync(join(dir, 'jp-vite'))
    writeFileSync(join(dir, 'jp-vite/source-highlight.json'), '{"stamp":"a","entr')
    const highlight = counted()

    assert.deepEqual(await openCache(dir, 'a').lines('rust', 'fn', highlight), HIGHLIGHTED)
    assert.equal(highlight.calls, 1)
})

// A source directory with VitePress `version` installed.
function site(version) {
    const dir = scratch()
    mkdirSync(join(dir, 'node_modules/vitepress'), { recursive: true })
    writeFileSync(join(dir, 'node_modules/vitepress/package.json'), JSON.stringify({ version }))

    return dir
}

test('the stamp follows VitePress, the site files, and the site\'s themes and grammars', () => {
    const explorer = { options: { theme: 'nord' }, languages: [] }
    const settings = { revision: 'r1' }
    const stamp = cacheStamp(site('2.0.0'), explorer, settings)

    assert.equal(cacheStamp(site('2.0.0'), { ...explorer }, { ...settings }), stamp)
    assert.notEqual(cacheStamp(site('2.0.1'), explorer, settings), stamp)
    assert.notEqual(cacheStamp(site('2.0.0'), explorer, { revision: 'r2' }), stamp)
    assert.notEqual(cacheStamp(site('2.0.0'), { ...explorer, options: { theme: 'x' } }, settings), stamp)
    assert.notEqual(
        cacheStamp(site('2.0.0'), { ...explorer, languages: [{ name: 'abnf' }] }, settings),
        stamp,
    )
    assert.equal(cacheStamp(scratch(), explorer, settings), null)
})
