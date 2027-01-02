import assert from 'node:assert/strict'
import { test } from 'node:test'

import { explorerActive, sourceSettings } from '../site/jp-vite/source-settings.mjs'

test('a snapshot without explorer settings gets the defaults', () => {
    assert.deepEqual(sourceSettings({}), { enable: true, publish: false, exclude: [] })
    assert.deepEqual(
        sourceSettings({ source: { enable: false, publish: true, exclude: ['a/**'] } }),
        { enable: false, publish: true, exclude: ['a/**'] },
    )
})

test('the explorer is active in dev when enabled, and in a build when also published', () => {
    const active = (source, build) => explorerActive({ source }, build)

    assert.equal(active({ enable: true, publish: false }, false), true)
    assert.equal(active({ enable: true, publish: false }, true), false)
    assert.equal(active({ enable: true, publish: true }, true), true)
    assert.equal(active({ enable: false, publish: true }, false), false)
    assert.equal(active({ enable: false, publish: true }, true), false)
})
