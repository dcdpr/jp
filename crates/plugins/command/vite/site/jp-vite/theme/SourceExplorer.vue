<script setup>
import { useData, useRoute, useRouter, withBase } from 'vitepress'
import { computed, nextTick, onMounted, ref, watch } from 'vue'

import { lineFragment } from '../lines.mjs'
import settings from '../settings.json'
import {
    copyPath,
    encodePath,
    INDEX_FILE,
    SOURCE_ENDPOINT,
    SOURCE_ROUTE,
    sourcePath,
} from '../source-urls.mjs'
import SourceTree from './SourceTree.vue'
import { parentsOf, selectedLines, treeOf } from './source-view.mjs'

// The source explorer: the workspace's files as a tree, and the file or
// directory the address names beside it.
//
// The address is `/source/<workspace path>#L12-L24`; see `./source-route.mjs`.
// The fragment names the lines that are highlighted and scrolled to. Clicking a
// line number selects that line, and Shift-clicking another selects the lines
// between them; either writes the fragment into the address, to be copied into a
// document.
//
// What stands beside the tree is HTML made by `../source-html.mjs`. The dev
// server answers it from the working tree. In a static build it is in the page of
// each address, inside the `<noscript>` below, so the same page is read without
// JavaScript.

const DEV = import.meta.env.DEV
const source = settings.source ?? {}

// Why this site has no source to show, when it has none: the explorer is
// turned off, or this is a static build that doesn't publish its source.
const unavailable = source.enable === false
    ? 'The source explorer is turned off for this site.'
    : !DEV && !source.publish
        ? 'This site does not publish its source files.'
        : null

const route = useRoute()
const router = useRouter()
const { site } = useData()

// The files the explorer has, and why they couldn't be read.
const files = ref(null)
const problem = ref(null)
// The HTML for the address, and why it couldn't be read.
const html = ref(null)
const failure = ref(null)
const loading = ref(false)
// The paths of the directories the tree shows open.
const opened = ref(new Set())
const view = ref(null)
// The selected lines, `[start, end]`, and the line a Shift-click extends from.
let selection = null
let anchor = null

// The path the address names, `null` once the reader has left the explorer.
const path = computed(() => pathAt(route.path))
const tree = computed(() => treeOf(files.value ?? []))

function pathAt(pathname) {
    return sourcePath(pathname, withBase(SOURCE_ROUTE), site.value.cleanUrls)
}

// The text at `url`, or `null` when there is nothing there.
async function read(url) {
    const response = await fetch(url)
    if (response.status === 404) return null
    if (!response.ok) throw new Error(`This could not be read: ${await response.text()}`)

    return response.text()
}

// The HTML for `wanted`, the path at the address `address`.
async function readView(wanted, address) {
    let view = null
    if (DEV) {
        view = await read(`${SOURCE_ENDPOINT}?path=${encodeURIComponent(wanted)}`)
    } else {
        const page = new DOMParser().parseFromString(await read(address) ?? '', 'text/html')
        const found = page.querySelector('.source-static .source-view')
        // A host may refuse the address, or answer it with another path's page;
        // see `../source-urls.mjs`.
        view = found?.dataset.path === wanted
            ? found.innerHTML
            : await read(withBase(`/${encodePath(copyPath(wanted, address.endsWith('/')))}`))
    }
    if (view !== null) return view

    throw new Error(`The explorer has no file or directory “${wanted}”. It shows the files git ` +
        'tracks that the site\'s settings leave in.')
}

// Show what the address names, with the tree open down to it.
async function show() {
    const wanted = path.value
    if (wanted === null) return

    for (const directory of [...parentsOf(wanted), wanted]) opened.value.add(directory)

    loading.value = true
    let shown = null
    let failed = null
    try {
        shown = await readView(wanted, route.path)
    } catch (error) {
        failed = error.message
    }
    // The address moved on while this was read.
    if (path.value !== wanted) return

    html.value = shown
    failure.value = failed
    loading.value = false
    await nextTick()

    selectLines(route.hash)
    // VitePress keeps where the reader was in the history entry they left.
    const before = history.state?.scrollPosition
    if (before !== undefined) window.scrollTo(0, before)
    else if (!selection) window.scrollTo(0, 0)
}

function rows() {
    return view.value?.querySelectorAll('.source-code li') ?? []
}

// Mark the lines `range` names, `[start, end]`, or none.
//
// Done on the elements themselves: a file has thousands of lines, and all but a
// few stay as they are.
function mark(range) {
    selection = range
    rows().forEach((row, index) => {
        const selected = range !== null && index + 1 >= range[0] && index + 1 <= range[1]
        row.classList.toggle('source-line--selected', selected)
    })

    const forge = view.value?.querySelector('.source-forge')
    if (forge) forge.hash = range ? lineFragment(range[0], range[1]) : ''
}

// Select the lines the fragment `hash` names, and bring them into view.
function selectLines(hash) {
    const lines = rows()
    mark(selectedLines(hash, lines.length))
    anchor = selection?.[0] ?? null
    if (selection) lines[selection[0] - 1].scrollIntoView({ block: 'center' })
}

// Write the selection into the address, without adding a history entry and
// without the router scrolling to it.
function writeSelection() {
    const fragment = `#${lineFragment(selection[0], selection[1])}`
    history.replaceState(history.state, '', `${location.pathname}${location.search}${fragment}`)
    route.hash = fragment
}

// Select `line`, or with Shift held, the lines from the last one clicked to it.
function select(line, extend) {
    const from = extend && anchor ? anchor : line
    if (!extend) anchor = line

    mark([Math.min(from, line), Math.max(from, line)])
    writeSelection()
}

// Follow a click on a link in the explorer that VitePress's router left alone: a
// line number, the lines a document cites, and a file whose extension the router
// takes for a download, such as `.ts` or `.json`.
function follow(event) {
    const link = event.target.closest('a')
    const plain = event.button === 0 && !event.ctrlKey && !event.metaKey && !event.altKey
    if (!link || !plain || event.defaultPrevented || link.target) return

    if (link.closest('.source-code')) {
        event.preventDefault()
        select(Number(link.hash.slice(2)), event.shiftKey)
    } else if (event.shiftKey) {
        return
    } else if (link.classList.contains('source-reference-lines')) {
        event.preventDefault()
        selectLines(link.hash)
        if (selection) writeSelection()
    } else if (pathAt(link.pathname) !== null) {
        event.preventDefault()
        router.go(link.href)
    }
}

onMounted(async () => {
    if (unavailable) return

    show()
    try {
        const index = await fetch(DEV ? `${SOURCE_ENDPOINT}?tree=1` : withBase(`/${INDEX_FILE}`))
        if (!index.ok) throw new Error(index.statusText || `status ${index.status}`)
        files.value = (await index.json()).files
    } catch (error) {
        problem.value = error.message
    }
})

watch(path, show)
watch(() => route.hash, (hash) => {
    // Written by a click on a line, which is selected already.
    if (selection && hash === `#${lineFragment(selection[0], selection[1])}`) return
    // `show` selects the lines of a file that is still being read.
    if (!loading.value) selectLines(hash)
})
</script>

<template>
    <noscript class="source-static"></noscript>
    <ClientOnly>
        <div class="source-explorer" @click="follow">
            <p v-if="unavailable" class="source-notice">
                {{ unavailable }}
                <a v-if="settings.repository" :href="settings.repository" target="_blank" rel="noreferrer">Browse the repository ↗</a>
            </p>
            <template v-else>
                <nav class="source-tree" aria-label="Workspace files">
                    <p v-if="problem" class="source-notice">The list of files could not be read: {{ problem }}</p>
                    <p v-else-if="!files" class="source-notice">Loading…</p>
                    <SourceTree
                        v-else
                        :nodes="tree.children"
                        :opened="opened"
                        :current="path ?? ''"
                        :clean-urls="site.cleanUrls"
                        @toggle="directory => opened.delete(directory) || opened.add(directory)"
                    />
                </nav>
                <section class="source-main" :aria-busy="loading">
                    <p v-if="failure" class="source-notice">{{ failure }}</p>
                    <p v-else-if="html === null" class="source-notice">Loading…</p>
                    <div v-else ref="view" class="source-view" v-html="html"></div>
                </section>
            </template>
        </div>
    </ClientOnly>
</template>

<style>
.source-explorer {
    display: grid;
    grid-template-columns: minmax(12rem, 18rem) minmax(0, 1fr);
    gap: 1.5rem;
    padding: 1.5rem;
}
.source-explorer > .source-notice {
    grid-column: 1 / -1;
}
.source-notice {
    margin: 0;
    color: var(--vp-c-text-2);
}
.source-notice a,
.source-crumbs a,
.source-listing a {
    color: var(--vp-c-brand-1);
    text-decoration: none;
}
.source-notice a:hover,
.source-crumbs a:hover,
.source-listing a:hover {
    text-decoration: underline;
}

/* The tree stays in view while a long file scrolls past it. */
.source-tree {
    position: sticky;
    top: calc(var(--vp-nav-height) + 1.5rem);
    align-self: start;
    max-height: calc(100vh - var(--vp-nav-height) - 3rem);
    overflow: auto;
    font-size: 0.85rem;
}

.source-main {
    min-width: 0;
}
.source-view > * {
    margin: 1rem 0 0;
}
.source-view > .source-crumbs {
    margin: 0;
}
.source-view > .source-references {
    margin-top: 0.5rem;
}
.source-crumbs {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.3rem;
    font-family: var(--vp-font-family-mono);
    font-size: 0.9rem;
}
.source-crumbs-separator {
    color: var(--vp-c-text-3);
}
.source-crumbs .source-forge {
    margin-left: auto;
    font-family: var(--vp-font-family-base);
    font-size: 0.8rem;
}
.source-references {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.8rem;
}
.source-references-title {
    color: var(--vp-c-text-3);
}
.source-reference {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
}
.source-reference a {
    text-decoration: none;
}
/* A document with no status still reads as a badge. */
.source-reference .doc-badge {
    border: 1px solid var(--vp-c-divider);
}
.source-reference-lines {
    font-family: var(--vp-font-family-mono);
    font-size: 0.75rem;
    color: var(--vp-c-text-2);
}
.source-reference-lines:hover {
    color: var(--vp-c-brand-1);
}

.source-listing {
    list-style: none;
    padding: 0;
    font-family: var(--vp-font-family-mono);
    font-size: 0.9rem;
    line-height: 1.8;
}

.source-code {
    overflow-x: auto;
    border: 1px solid var(--vp-c-divider);
    border-radius: 8px;
    background: var(--vp-code-block-bg);
    color: var(--vp-code-block-color);
    font-family: var(--vp-font-family-mono);
    font-size: var(--vp-code-font-size);
    line-height: 1.5;
}
/* As wide as the longest line, so a selected line is marked over all of it. */
.source-code ol {
    width: max-content;
    min-width: 100%;
    margin: 0;
    padding: 0;
    list-style: none;
    counter-reset: line;
}
.source-code li {
    padding-right: 1rem;
    counter-increment: line;
    white-space: pre;
    tab-size: 4;
    /* Clear of the navigation bar when the address names the line. */
    scroll-margin-top: calc(var(--vp-nav-height) + 1.5rem);
}
.source-code li > span {
    scroll-margin-top: calc(var(--vp-nav-height) + 1.5rem);
}
/* The line number. As generated content, it isn't copied with the code. */
.source-code li > a {
    display: inline-block;
    width: calc(var(--digits) * 1ch + 1.5rem);
    margin-right: 0.75rem;
    padding-right: 0.75rem;
    color: var(--vp-code-line-number-color);
    text-align: right;
    text-decoration: none;
}
.source-code li > a::before {
    content: counter(line);
}
.source-code li > a:hover,
.source-line--selected > a {
    color: var(--vp-c-text-1);
}
.source-code li.source-line--selected {
    background: var(--vp-code-line-highlight-color);
}
/* The highlighter gives each piece of a line a color for either theme, and the
   lines the most common one. */
.source-code ol,
.source-code b {
    color: var(--shiki-light);
}
.dark .source-code ol,
.dark .source-code b {
    color: var(--shiki-dark);
}
.source-code b {
    font-weight: inherit;
}

@media (max-width: 768px) {
    .source-explorer {
        grid-template-columns: minmax(0, 1fr);
    }
    .source-tree {
        position: static;
        max-height: 40vh;
    }
}
</style>
