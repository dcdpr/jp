import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
    editableWorkflows,
    sourceServer,
    ticketCommands,
    wikiCommands,
    writeRefusal,
} from '../site/jp-vite/middleware.mjs'

const SERVED = { JP_VITE_SERVE: '/workspace' }

test('allows writes for all verified workflows under jp vite serve', () => {
    assert.equal(writeRefusal('ticket', SERVED), null)
    assert.deepEqual(editableWorkflows(SERVED), ['rfd', 'ticket', 'wiki'])
})

test('refuses writes for workflows in JP_VITE_UNCHECKED', () => {
    const env = { ...SERVED, JP_VITE_UNCHECKED: 'rfd,wiki' }

    assert.equal(writeRefusal('ticket', env), null)
    assert.equal(
        writeRefusal('wiki', env),
        '`jp wiki` is not installed, so wiki pages are read-only. ' +
            'Install it from the same JP revision as `jp-vite`, then restart `jp vite serve`.',
    )
    assert.deepEqual(editableWorkflows(env), ['ticket'])
})

test('refuses all writes when JP_VITE_PROBLEM is set or JP_VITE_SERVE is unset', () => {
    assert.equal(writeRefusal('ticket', { ...SERVED, JP_VITE_PROBLEM: 'skew' }), 'skew')
    assert.equal(
        writeRefusal('ticket', {}),
        'This dev server is read-only. Start the site with `jp vite serve` to edit it.',
    )
    assert.deepEqual(editableWorkflows({}), [])
})

// The address Vite is asked for when a browser opens `url` on a site with these
// explorer settings.
function opened(url, source, base = '/') {
    const handlers = []
    const use = (...args) => handlers.push(args)
    sourceServer({}, () => ({ source })).configureServer({ config: { base }, middlewares: { use } })

    const [rewrite] = handlers.find(args => args.length === 1)
    const req = { method: 'GET', url, headers: { accept: 'text/html' } }
    rewrite(req, {}, () => {})

    return req.url
}

test('every address below /source/ opens the explorer', () => {
    assert.equal(opened('/source/src/main.ts', { enable: true }), '/source/')
    assert.equal(opened('/docs/source/a.rs', { enable: true }, '/docs/'), '/docs/source/')
    assert.equal(opened('/sources/guide', { enable: true }), '/sources/guide')
})

// A project can have pages of its own there.
test('a disabled explorer leaves the addresses below /source/ alone', () => {
    assert.equal(opened('/source/guide', { enable: false }), '/source/guide')
})

const edit = (fields) => ticketCommands({ action: 'edit', id: 'T-02wt0kx', ...fields })

test('an edit that leaves the labels out leaves them alone', () => {
    assert.deepEqual(edit({ title: 'New title', status: 'Todo' }), {
        commands: [['ticket', 'edit', 'T-02wt0kx', '--title', 'New title', '--status', 'Todo']],
    })
})

test('an edit naming labels sets exactly those', () => {
    assert.deepEqual(edit({ status: 'Todo', labels: ['client=cli', 'type=bug'] }), {
        commands: [['ticket', 'edit', 'T-02wt0kx', '--status', 'Todo',
            '--label', 'client=cli', '--label', 'type=bug']],
    })
})

// `edit` without `--label` keeps the labels, so clearing them has to be a
// command of its own, and it runs before the rest of the edit.
test('an edit with an empty label list takes every label off first', () => {
    assert.deepEqual(edit({ title: 'New title', status: 'Done', labels: [] }), {
        commands: [
            ['ticket', 'label', 'rm', '--id', 'T-02wt0kx'],
            ['ticket', 'edit', 'T-02wt0kx', '--title', 'New title', '--status', 'Done'],
        ],
    })
})

test('an edit that only clears the labels runs nothing else', () => {
    assert.deepEqual(edit({ labels: [''] }), {
        commands: [['ticket', 'label', 'rm', '--id', 'T-02wt0kx']],
    })
})

// With nothing to change, `jp ticket edit` would open an editor nobody sees.
test('an edit that changes nothing runs nothing', () => {
    assert.deepEqual(edit({}), { commands: [] })
})

test('add needs a title, and an unknown action is refused', () => {
    assert.deepEqual(ticketCommands({ action: 'add', title: '' }), { refusal: 'add needs a title' })
    assert.deepEqual(ticketCommands({ action: 'frobnicate' }), {
        refusal: 'expected action: add, edit, delete, check, or uncheck',
    })
})

// Join the item text to the flag with `=` so leading dashes are not parsed as
// flags.
test('a checklist item is checked and unchecked by its text', () => {
    assert.deepEqual(ticketCommands({ action: 'check', id: 'T-02wt0kx', item: 'Cover a call' }), {
        commands: [['ticket', 'edit', 'T-02wt0kx', '--check=Cover a call']],
    })
    assert.deepEqual(ticketCommands({ action: 'uncheck', id: 'T-02wt0kx', item: '--body x' }), {
        commands: [['ticket', 'edit', 'T-02wt0kx', '--uncheck=--body x']],
    })
})

test('checking needs a ticket and an item', () => {
    assert.deepEqual(ticketCommands({ action: 'check', id: 'T-02wt0kx', item: '  ' }), {
        refusal: 'check needs a ticket id and an item',
    })
    assert.deepEqual(ticketCommands({ action: 'uncheck', item: 'Cover a call' }), {
        refusal: 'uncheck needs a ticket id and an item',
    })
})

test('a new wiki page names its title, and what else it was given', () => {
    assert.deepEqual(wikiCommands({
        action: 'add',
        title: 'Terms',
        status: '',
        summary: 'The words.',
        parent: 'W-0a1b2c3',
        body: '## Turn',
        labels: ['domain=llm'],
    }), {
        commands: [['wiki', 'add', 'Terms', '--summary=The words.', '--parent=W-0a1b2c3',
            '--body=## Turn', '--label=domain=llm']],
    })
    assert.deepEqual(wikiCommands({ action: 'add', title: '' }), {
        refusal: 'add needs a title',
    })
})

// An empty parent is the form's "top page", which `jp wiki edit` spells `none`.
test('a wiki edit moves a page under another, or to the top', () => {
    assert.deepEqual(wikiCommands({ action: 'edit', id: 'W-0a1b2c3', parent: 'W-0b42fs5' }), {
        commands: [['wiki', 'edit', 'W-0a1b2c3', '--parent=W-0b42fs5']],
    })
    assert.deepEqual(wikiCommands({ action: 'edit', id: 'W-0a1b2c3', parent: '' }), {
        commands: [['wiki', 'edit', 'W-0a1b2c3', '--parent=none']],
    })
})

// An edit adds and removes the difference, so a label nobody touched stays
// written as it was.
test('a wiki edit changes the labels by their difference', () => {
    assert.deepEqual(wikiCommands({
        action: 'edit',
        id: '0a1b2c3',
        summary: 'Fewer words.',
        labels: ['domain=llm', 'domain=storage'],
        labelsBefore: ['domain=llm', 'type=note'],
    }), {
        commands: [['wiki', 'edit', 'W-0a1b2c3', '--summary=Fewer words.',
            '--remove-label=type=note', '--add-label=domain=storage']],
    })
})

// A value joined to its flag can open with `-`: a section is often a list.
test('a wiki section edit replaces that section, whatever its text opens with', () => {
    assert.deepEqual(wikiCommands({
        action: 'edit',
        id: 'W-0a1b2c3',
        section: 'turn',
        body: '- one\n- two',
    }), {
        commands: [['wiki', 'edit', 'W-0a1b2c3', '--body=- one\n- two', '--section=turn']],
    })
    // An empty body empties the section rather than asking for an editor.
    assert.deepEqual(wikiCommands({ action: 'edit', id: 'W-0a1b2c3', section: 'turn', body: '' }), {
        commands: [['wiki', 'edit', 'W-0a1b2c3', '--body=', '--section=turn']],
    })
    assert.deepEqual(wikiCommands({ action: 'edit', id: 'W-0a1b2c3', section: 'turn' }), {
        refusal: 'a section edit needs a body',
    })
})

// With nothing to change, `jp wiki edit` would open an editor nobody sees.
test('a wiki edit that changes nothing runs nothing', () => {
    assert.deepEqual(wikiCommands({ action: 'edit', id: 'W-0a1b2c3' }), { commands: [] })
})

test('a wiki page is archived, never deleted', () => {
    assert.deepEqual(wikiCommands({ action: 'archive', id: 'w-0a1b2c3' }), {
        commands: [['wiki', 'archive', 'W-0a1b2c3']],
    })
    assert.deepEqual(wikiCommands({ action: 'delete', id: 'W-0a1b2c3' }), {
        refusal: 'expected action: add, edit, or archive',
    })
})
