import { withBase } from 'vitepress'
import { markRaw } from 'vue'

import { SOURCE_ROUTE, sourcePath } from '../source-urls.mjs'

// Client-side routing for all `/source/<path>` URLs via the single
// `source/index.md` VitePress page, avoiding per-file entries in VitePress's
// global page-data table.

// Lazy loader for `source/index.md`, or empty if the site has no explorer page.
const PAGES = import.meta.glob('../../../source/index.md')

// Register client routing for `/source/` URLs on VitePress's router. Runs after
// any previously installed `onBeforePageLoad` hook.
export function routeSource(router, siteData) {
    const load = Object.values(PAGES)[0]
    if (import.meta.env.SSR || !load) return

    const pathAt = pathname => sourcePath(pathname, withBase(SOURCE_ROUTE), siteData.value.cleanUrls)

    // Bypass VitePress's default URL normalization (which strips trailing
    // `index` and `.html`) so source filenames stay intact.
    const go = router.go
    router.go = async (href, options = {}) => {
        const url = new URL(href, location.href)
        if (options.initialLoad || pathAt(url.pathname) === null) return go(href, options)
        if ((await router.onBeforeRouteChange?.(url.href)) === false) return

        if (options.replace) {
            history.replaceState({}, '', url)
        } else if (url.href !== location.href) {
            history.replaceState({ scrollPosition: window.scrollY }, '')
            history.pushState({}, '', url)
        }
        await router.onBeforePageLoad(url.href)
        router.route.query = location.search
        router.route.hash = decodeURIComponent(location.hash)
        await router.onAfterRouteChange?.(url.href)
    }

    const previous = router.onBeforePageLoad
    // Tracks whether the initial page load of this session was under `/source/`.
    let startedHere = null

    router.onBeforePageLoad = async (to) => {
        if ((await previous?.(to)) === false) return false

        const here = pathAt(new URL(to, location.origin).pathname) !== null
        startedHere ??= here

        if (!here) {
            // When leaving the explorer after landing on a static source page,
            // VitePress expects SSR markup for the first non-explorer route in
            // the DOM; reload so the browser fetches the full page.
            if (!startedHere || import.meta.env.DEV) return
            location.reload()
            return false
        }

        // Read `location.pathname` directly because VitePress may strip `.html`
        // or `index` from `to`.
        const { pathname } = location
        const page = await load()
        // Abort if navigation moved on while the page chunk was loading.
        if (location.pathname !== pathname) return false

        const { route } = router
        route.path = pathname
        route.component = markRaw(page.default)
        route.data = markRaw({
            ...page.__pageData,
            title: pathAt(pathname) || page.__pageData.title,
        })

        return false
    }
}
