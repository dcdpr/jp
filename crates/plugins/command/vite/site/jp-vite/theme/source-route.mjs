import { withBase } from 'vitepress'
import { markRaw } from 'vue'

import settings from '../settings.json'
import { explorerActive } from '../source-settings.mjs'
import { SOURCE_ROUTE, sourcePath } from '../source-urls.mjs'
import { hookNavigation } from './source-navigation.mjs'

// Client-side routing for all `/source/<path>` URLs via the single
// `source/index.md` VitePress page, avoiding per-file entries in VitePress's
// global page-data table.

// Lazy loader for `source/index.md`, or empty if the site has no explorer page.
const PAGES = import.meta.glob('../../../source/index.md')

// Register client routing for `/source/` URLs on VitePress's router.
//
// Does nothing when the explorer serves no files, so a project's own pages under
// `/source/` keep their routes. Without `router` and `siteData`, logs a warning
// and leaves routing alone: an error here would stop every page from mounting.
export function routeSource(router, siteData) {
    const { DEV, SSR } = import.meta.env
    const load = Object.values(PAGES)[0]
    if (SSR || !load || !explorerActive(settings, !DEV)) return
    if (!router || !siteData) {
        console.warn('[jp-vite] Files below `/source/` show a 404 page, because the theme calls ' +
            'jp-vite\'s `enhanceApp` without `router` and `siteData`. Pass it the whole context ' +
            'VitePress gives the theme: `enhanceApp(ctx) { jpEnhanceApp(ctx) }`.')
        return
    }

    hookNavigation(router, {
        window,
        dev: DEV,
        pathAt: pathname => sourcePath(pathname, withBase(SOURCE_ROUTE), siteData.value.cleanUrls),
        load,
        markRaw,
    })
}
