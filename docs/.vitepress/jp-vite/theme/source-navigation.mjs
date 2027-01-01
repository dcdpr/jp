// Router hooks that show the source explorer for every route under `/source/`.
//
// Dependencies on VitePress, Vue, and the browser are passed in so the hooks can
// be tested in Node; `./source-route.mjs` supplies them.

// Install the hooks on VitePress's `router`, running after any previously
// installed `onBeforePageLoad` and `onAfterPageLoad` hooks.
//
// - `pathAt(pathname)` returns the workspace path of an explorer route, or
//   `null` for any other route.
// - `load()` resolves to the page module of `source/index.md`.
// - `dev` is `true` on the dev server.
export function hookNavigation(router, { window, dev, pathAt, load, markRaw }) {
    const inExplorer = () => pathAt(window.location.pathname) !== null

    // Bypass VitePress's default URL normalization (which strips trailing
    // `index` and `.html`) so source filenames stay intact.
    const go = router.go
    router.go = async (href, options = {}) => {
        const { history, location } = window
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
        router.route.query = window.location.search
        router.route.hash = decodeURIComponent(window.location.hash)
        await router.onAfterRouteChange?.(url.href)
    }

    const beforePageLoad = router.onBeforePageLoad
    // Tracks whether the initial page load of this session was under `/source/`.
    let startedHere = null

    router.onBeforePageLoad = async (to) => {
        if ((await beforePageLoad?.(to)) === false) return false

        const here = pathAt(new URL(to, window.location.origin).pathname) !== null
        startedHere ??= here

        if (!here) {
            // VitePress retries a page that failed to load, even after the
            // reader moved on to the explorer.
            if (inExplorer()) return false

            // When leaving the explorer after landing on a static source page,
            // VitePress expects SSR markup for the first non-explorer route in
            // the DOM; reload so the browser fetches the full page.
            if (!startedHere || dev) return
            window.location.reload()
            return false
        }

        // Read `location.pathname` directly because VitePress may strip `.html`
        // or `index` from `to`.
        const { pathname } = window.location
        const page = await load()
        // Abort if navigation moved on while the page chunk was loading.
        if (window.location.pathname !== pathname) return false

        const { route } = router
        route.path = pathname
        route.component = markRaw(page.default)
        route.data = markRaw({
            ...page.__pageData,
            title: pathAt(pathname) || page.__pageData.title,
        })

        return false
    }

    // VitePress awaits this hook right before it shows a loaded page, unless
    // another load started since. It doesn't know about explorer routes, which
    // never reach its loader, so a page that was still loading when the reader
    // opened the explorer would replace it. VitePress offers no way to cancel a
    // load, so the hook of such a page never settles.
    const afterPageLoad = router.onAfterPageLoad
    router.onAfterPageLoad = async (to) => {
        await afterPageLoad?.(to)
        if (inExplorer()) await new Promise(() => {})
    }
}
