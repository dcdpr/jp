import { withBase } from 'vitepress'
import { markRaw } from 'vue'

import { SOURCE_ROUTE, sourcePath } from '../source-urls.mjs'

// Every address below `/source/`, shown by the explorer's one page.
//
// VitePress loads a page by looking its address up in a table that every page
// of the site carries, and the thousands of files the explorer shows would make
// that table several times larger. So these addresses aren't in it, and this
// answers for them before VitePress looks.

// The explorer's page, `source/index.md`, or nothing in a project without it.
const PAGES = import.meta.glob('../../../source/index.md')

// Have `router`, VitePress's, show the explorer's page for its addresses.
// `siteData` is the site's data, as VitePress gives it to `enhanceApp`.
//
// A hook the theme set before runs first. One set afterwards has to call this
// one, which it replaces.
export function routeSource(router, siteData) {
    const load = Object.values(PAGES)[0]
    if (import.meta.env.SSR || !load) return

    const pathAt = pathname => sourcePath(pathname, withBase(SOURCE_ROUTE), siteData.value.cleanUrls)

    // Go to an address of the explorer.
    //
    // VitePress drops `index` and `.html` from the end of every address it goes
    // to, and takes two addresses that differ only in that for one page. Here
    // they are names of files, so this does what VitePress does otherwise, with
    // the address as it is.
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
    // Whether the first page of this visit was the explorer's.
    let startedHere = null

    router.onBeforePageLoad = async (to) => {
        if ((await previous?.(to)) === false) return false

        const here = pathAt(new URL(to, location.origin).pathname) !== null
        startedHere ??= here

        if (!here) {
            // VitePress takes the first page it loads itself for the one the
            // visit started on, whose text is in the HTML already, and loads it
            // without that text. After a start in the explorer, that page isn't
            // in the HTML, so the browser loads it whole. The router has put its
            // address in place by now.
            if (!startedHere || import.meta.env.DEV) return
            location.reload()
            return false
        }

        // `to` may have lost the end of its name on the way through the router.
        const { pathname } = location
        const page = await load()
        // The reader moved on while the page loaded.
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
