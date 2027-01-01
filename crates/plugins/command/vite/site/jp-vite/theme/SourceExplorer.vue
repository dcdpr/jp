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

// Interactive source explorer displaying the workspace file tree alongside
// syntax-highlighted files or directory listings for `/source/<path>`.
//
// Clicking a line number selects it and Shift-clicking selects a range,
// updating the `#L` URL fragment. Content HTML is produced by
// `../source-html.mjs` (from `/__source` in dev mode, or from the static page's
// `<noscript>` block in production builds).

const DEV = import.meta.env.DEV
const source = settings.source ?? {}

// Message shown when the source explorer is disabled or unpublished.
const unavailable = source.enable === false
    ? 'The source explorer is disabled for this site.'
    : !DEV && !source.publish
        ? 'This site does not publish its source files.'
        : null

const route = useRoute()
const router = useRouter()
const { site } = useData()

// File tree paths and load error.
const files = ref(null)
const problem = ref(null)
// Rendered view HTML and load error.
const html = ref(null)
const failure = ref(null)
const loading = ref(false)
// Expanded directory paths in the file tree.
const opened = ref(new Set())
const view = ref(null)
// Workspace path the rendered view belongs to. Differs from the address while the
// next file loads.
let displayed = null
// Selected 1-based `[start, end]` line range and Shift-click anchor line.
let selection = null
let anchor = null

// Workspace-relative path for the current route, or `null` outside `/source/`.
const path = computed(() => pathAt(route.path))
const tree = computed(() => treeOf(files.value ?? []))

function pathAt(pathname) {
    return sourcePath(pathname, withBase(SOURCE_ROUTE), site.value.cleanUrls)
}

// Fetch text from `url`, returning `null` on 404.
async function read(url) {
    const response = await fetch(url)
    if (response.status === 404) return null
    if (!response.ok) throw new Error(`Failed to load ${url}: ${await response.text()}`)

    return response.text()
}

// Load rendered HTML for workspace path `wanted` from dev server or static page.
async function readView(wanted, address) {
    let view = null
    if (DEV) {
        view = await read(`${SOURCE_ENDPOINT}?path=${encodeURIComponent(wanted)}`)
    } else {
        const page = new DOMParser().parseFromString(await read(address) ?? '', 'text/html')
        const found = page.querySelector('.source-static .source-view')
        // Fall back to `source-copies/` if the static host returned a 404 or a
        // colliding page; see `../source-urls.mjs`.
        view = found?.dataset.path === wanted
            ? found.innerHTML
            : await read(withBase(`/${encodePath(copyPath(wanted, address.endsWith('/')))}`))
    }
    if (view !== null) return view

    throw new Error(`File or directory "${wanted}" is not available in the source explorer. ` +
        'Only git-tracked files not excluded by site settings are shown.')
}

// Load and display the current route's file or directory, expanding its
// ancestor folders.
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
    // Discard stale response if navigation changed the route.
    if (path.value !== wanted) return

    html.value = shown
    displayed = wanted
    failure.value = failed
    loading.value = false
    await nextTick()

    selectLines(route.hash)
    // Restore VitePress's saved scroll position on history navigation.
    const before = history.state?.scrollPosition
    if (before !== undefined) window.scrollTo(0, before)
    else if (!selection) window.scrollTo(0, 0)
}

function rows() {
    return view.value?.querySelectorAll('.source-code li') ?? []
}

// Toggle selection classes directly on line elements to avoid re-rendering
// large files.
function mark(range) {
    selection = range
    rows().forEach((row, index) => {
        const selected = range !== null && index + 1 >= range[0] && index + 1 <= range[1]
        row.classList.toggle('source-line--selected', selected)
    })

    const forge = view.value?.querySelector('.source-forge')
    if (forge) forge.hash = range ? lineFragment(range[0], range[1]) : ''
}

// Highlight and scroll to the line range in `hash`.
function selectLines(hash) {
    const lines = rows()
    mark(selectedLines(hash, lines.length))
    anchor = selection?.[0] ?? null
    if (selection) lines[selection[0] - 1].scrollIntoView({ block: 'center' })
}

// Update the URL hash in place without pushing a history entry or triggering
// router scroll.
function writeSelection() {
    const fragment = `#${lineFragment(selection[0], selection[1])}`
    history.replaceState(history.state, '', `${location.pathname}${location.search}${fragment}`)
    route.hash = fragment
}

// Select `line`, or extend the selection from `anchor` when Shift is held.
function select(line, extend) {
    const from = extend && anchor ? anchor : line
    if (!extend) anchor = line

    mark([Math.min(from, line), Math.max(from, line)])
    writeSelection()
}

// Intercept clicks on line numbers, cited line ranges, and explorer file links
// that VitePress's router would treat as downloads (such as `.ts` or `.json`).
function follow(event) {
    const link = event.target.closest('a')
    if (!link || event.defaultPrevented || link.target) return

    // Line links are fragments of the address. While the next file loads, they
    // would combine its path with a line of the file still on screen.
    const line = link.closest('.source-code') || link.classList.contains('source-reference-lines')
    if (line && displayed !== pathAt(location.pathname)) {
        event.preventDefault()
        return
    }

    const plain = event.button === 0 && !event.ctrlKey && !event.metaKey && !event.altKey
    if (!plain) return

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
    // Ignore hash updates produced by clicking a line number.
    if (selection && hash === `#${lineFragment(selection[0], selection[1])}`) return
    // `show()` applies the hash once loading finishes.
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
                    <p v-if="problem" class="source-notice">Failed to load file list: {{ problem }}</p>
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

/* Keep the file tree visible while scrolling long files. */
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
/* Ensure documents without a status still render with a badge border. */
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
/* Span the longest line so line selection highlights across horizontal overflow. */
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
    /* Offset anchored lines below the fixed navigation bar. */
    scroll-margin-top: calc(var(--vp-nav-height) + 1.5rem);
}
.source-code li > span {
    scroll-margin-top: calc(var(--vp-nav-height) + 1.5rem);
}
/* Render line numbers via CSS counter so they are excluded from text selection. */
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
/* Apply per-theme Shiki CSS variables to default lines and highlighted tokens. */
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
