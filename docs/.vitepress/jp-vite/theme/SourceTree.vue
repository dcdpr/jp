<script setup>
import { withBase } from 'vitepress'

import { explorerUrl } from '../source-urls.mjs'

// One directory's entries in the source explorer's file tree, each a link to
// the explorer's view of it. A directory in `opened` shows its own entries
// below it, through this component again.

defineProps({
    // The entries, as `treeOf` in `./source-view.mjs` gives a directory's
    // children.
    nodes: { type: Array, required: true },
    // The paths of the directories shown open, a `Set`.
    opened: { type: Object, required: true },
    // The path the explorer shows.
    current: { type: String, required: true },
    // Whether the site's addresses leave out `.html`.
    cleanUrls: { type: Boolean, required: true },
})

defineEmits(['toggle'])
</script>

<template>
    <ul class="source-tree-list">
        <li v-for="node in nodes" :key="node.path">
            <div :class="['source-tree-row', { 'source-tree-row--current': node.path === current }]">
                <button
                    v-if="node.children"
                    type="button"
                    class="source-tree-toggle"
                    :aria-expanded="opened.has(node.path)"
                    :aria-label="`${opened.has(node.path) ? 'Close' : 'Open'} ${node.path}`"
                    @click="$emit('toggle', node.path)"
                >{{ opened.has(node.path) ? '▾' : '▸' }}</button>
                <span v-else class="source-tree-toggle" aria-hidden="true"></span>
                <a :href="withBase(explorerUrl(node.path, { directory: node.children !== null, cleanUrls }))">{{ node.name }}</a>
            </div>
            <SourceTree
                v-if="node.children && opened.has(node.path)"
                :nodes="node.children"
                :opened="opened"
                :current="current"
                :clean-urls="cleanUrls"
                @toggle="$emit('toggle', $event)"
            />
        </li>
    </ul>
</template>

<style>
.source-tree-list {
    list-style: none;
    margin: 0;
    padding: 0;
}
.source-tree-list .source-tree-list {
    padding-left: 0.9rem;
}
.source-tree-row {
    display: flex;
    align-items: baseline;
    gap: 0.15rem;
    border-radius: 4px;
    line-height: 1.6;
}
.source-tree-row a {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--vp-c-text-2);
    text-decoration: none;
}
.source-tree-row a:hover {
    color: var(--vp-c-brand-1);
}
.source-tree-row--current {
    background: var(--vp-c-default-soft);
}
.source-tree-row--current a {
    color: var(--vp-c-text-1);
    font-weight: 600;
}
.source-tree-toggle {
    flex: none;
    width: 1rem;
    padding: 0;
    border: 0;
    background: none;
    color: var(--vp-c-text-3);
    font: inherit;
    text-align: center;
}
button.source-tree-toggle {
    cursor: pointer;
}
button.source-tree-toggle:hover {
    color: var(--vp-c-text-1);
}
</style>
