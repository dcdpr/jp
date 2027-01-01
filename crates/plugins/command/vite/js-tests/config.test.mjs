import assert from 'node:assert/strict'
import { test } from 'node:test'

import { oncePerRenderer, withSearch } from '../site/jp-vite/config.mjs'

test('a site without a search gets the local one', () => {
    assert.deepEqual(
        withSearch({ outline: { level: [2, 3] } }),
        { outline: { level: [2, 3] }, search: { provider: 'local' } },
    )
})

test('a renderer hook runs once for each renderer', () => {
    const calls = []
    const configure = oncePerRenderer(md => calls.push(md.name))
    const first = { name: 'first' }
    const second = { name: 'second' }

    configure(first)
    configure(first)
    configure(second)

    assert.deepEqual(calls, ['first', 'second'])
})

test('a search the project configures is kept', () => {
    const algolia = { provider: 'algolia', options: { appId: 'a', apiKey: 'k', indexName: 'i' } }

    assert.deepEqual(withSearch({ search: algolia }), { search: algolia })
    assert.deepEqual(withSearch({ search: false }), { search: false })
})
