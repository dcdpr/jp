import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { test } from 'node:test'

import {
    eligibleOf,
    excluder,
    MAX_SHOWN_SIZE,
    readSource,
    regularFiles,
    splitLines,
    workspaceRoot,
} from '../site/jp-vite/source-files.mjs'

test('the workspace root is as far above the source directory as the site is deep', () => {
    assert.equal(workspaceRoot({ site: '.' }, resolve('/repo')), resolve('/repo'))
    assert.equal(workspaceRoot({ site: 'docs' }, resolve('/repo/docs')), resolve('/repo'))
    assert.equal(workspaceRoot({ site: 'web/docs' }, resolve('/repo/web/docs')), resolve('/repo'))
})

test('a glob matches a whole path, `**` across directories and `*` within one', () => {
    const excluded = excluder(['crates/**/fixtures/**', '*.lock', 'docs/?.md'])

    assert.equal(excluded('crates/jp_llm/tests/fixtures/a/b.yml'), true)
    assert.equal(excluded('crates/fixtures/a.yml'), true)
    assert.equal(excluded('crates/jp_llm/src/fixtures.rs'), false)
    assert.equal(excluded('Cargo.lock'), true)
    assert.equal(excluded('docs/yarn.lock'), false)
    assert.equal(excluded('docs/a.md'), true)
    assert.equal(excluded('docs/ab.md'), false)
    assert.equal(excluder([])('Cargo.lock'), false)
})

test('every other character of a glob is read as written', () => {
    const excluded = excluder(['a+b/(c).txt'])

    assert.equal(excluded('a+b/(c).txt'), true)
    assert.equal(excluded('aab/(c)xtxt'), false)
})

// A symlink could lead out of the workspace, and a submodule is no file.
test('only the files git tracks as regular files are listed, each once', () => {
    const object = '0123456789abcdef0123456789abcdef01234567'
    const listing = [
        `100644 ${object} 0\tsrc/lib.rs`,
        `100755 ${object} 0\tscripts/run.sh`,
        `120000 ${object} 0\tlink.rs`,
        `160000 ${object} 0\tvendor/sub`,
        `100644 ${object} 1\tconflicted.rs`,
        `100644 ${object} 2\tconflicted.rs`,
        `100644 ${object} 0\ta\ttab.txt`,
        '',
    ].join('\0')

    assert.deepEqual(regularFiles(listing), [
        'src/lib.rs',
        'scripts/run.sh',
        'conflicted.rs',
        'a\ttab.txt',
    ])
})

test('a directory is eligible when it holds an eligible file', () => {
    const { files, dirs } = eligibleOf([
        'Cargo.toml',
        'crates/a/src/lib.rs',
        'crates/a/fixtures/x.yml',
        'tmp/fixtures/y.yml',
    ], ['**/fixtures/**'])

    assert.deepEqual([...files], ['Cargo.toml', 'crates/a/src/lib.rs'])
    assert.deepEqual([...dirs].sort(), ['', 'crates', 'crates/a', 'crates/a/src'])
})

test('a workspace without an eligible file has no eligible directory', () => {
    assert.deepEqual(eligibleOf(['a/x.yml'], ['a/**']), { files: new Set(), dirs: new Set() })
})

// A workspace with a text file and a binary one.
function workspace() {
    const root = mkdtempSync(join(tmpdir(), 'jp-vite-source-files-'))
    mkdirSync(join(root, 'src'))
    writeFileSync(join(root, 'src/lib.rs'), 'fn main() {}\n')
    writeFileSync(join(root, 'logo.bin'), Buffer.from([0x89, 0x50, 0x00, 0x01]))

    return root
}

test('a text file is read whole', () => {
    assert.deepEqual(readSource(workspace(), 'src/lib.rs'), { size: 13, text: 'fn main() {}\n' })
})

test('a file with a NUL near its start is binary, and only its size is given', () => {
    assert.deepEqual(readSource(workspace(), 'logo.bin'), { size: 4, binary: true })
})

test('skips reading files larger than MAX_SHOWN_SIZE', () => {
    const root = workspace()
    writeFileSync(join(root, 'recorded.yml'), 'a'.repeat(MAX_SHOWN_SIZE + 1))

    assert.deepEqual(readSource(root, 'recorded.yml'), { size: MAX_SHOWN_SIZE + 1, large: true })
})

// Git can track a path the working tree has since changed.
test('returns null for missing files, directories, symlinks, and paths outside the workspace', () => {
    const root = workspace()
    const outside = mkdtempSync(join(tmpdir(), 'jp-vite-source-outside-'))
    writeFileSync(join(outside, 'secret.txt'), 'secret\n')
    symlinkSync(join(root, 'src/lib.rs'), join(root, 'link.rs'))
    symlinkSync(outside, join(root, 'vendor'))

    assert.equal(readSource(root, 'src/gone.rs'), null)
    assert.equal(readSource(root, 'src'), null)
    assert.equal(readSource(root, 'link.rs'), null)
    assert.equal(readSource(root, 'vendor/secret.txt'), null)
})

// `tracked` was a directory when git listed `tracked/a.txt`. What is there now
// is another file of the workspace, which may be untracked or excluded.
test('returns null for a path below a symlink that stays inside the workspace', () => {
    const root = workspace()
    mkdirSync(join(root, 'private'))
    writeFileSync(join(root, 'private/a.txt'), 'secret\n')
    symlinkSync(join(root, 'private'), join(root, 'tracked'))

    assert.equal(readSource(root, 'tracked/a.txt'), null)
    assert.deepEqual(readSource(root, 'private/a.txt'), { size: 7, text: 'secret\n' })
})

// A checkout may itself be reached through a symlink, as `/tmp` is on macOS.
test('reads files of a workspace whose root is a symlink', () => {
    const link = join(mkdtempSync(join(tmpdir(), 'jp-vite-source-link-')), 'checkout')
    symlinkSync(workspace(), link)

    assert.deepEqual(readSource(link, 'src/lib.rs'), { size: 13, text: 'fn main() {}\n' })
})

test('a file ending in a newline has no line after it', () => {
    assert.deepEqual(splitLines('a\nb\n'), ['a', 'b'])
    assert.deepEqual(splitLines('a\r\nb'), ['a', 'b'])
    assert.deepEqual(splitLines('a\n\n'), ['a', ''])
    assert.deepEqual(splitLines(''), [])
})
