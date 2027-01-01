import assert from 'node:assert/strict'
import { test } from 'node:test'

import { lineFragment, lineRange } from '../site/jp-vite/lines.mjs'

test('a line range reads the way jp wiki reads one', () => {
    assert.deepEqual(lineRange('L12'), [12, 12])
    assert.deepEqual(lineRange('L12-L24'), [12, 24])
    assert.deepEqual(lineRange('L12-24'), [12, 24])
    assert.deepEqual(lineRange('12-24'), [12, 24])
    assert.equal(lineRange('turn'), null)
    assert.equal(lineRange('L12-'), null)
    assert.equal(lineRange('12'), null)
})

// `jp wiki check` reads four forms of line range; a forge reads two.
test('lines are written the way a forge reads them', () => {
    assert.equal(lineFragment(12, 12), 'L12')
    assert.equal(lineFragment(12, 24), 'L12-L24')
})
