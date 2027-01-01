import assert from 'node:assert/strict'
import { setImmediate } from 'node:timers/promises'
import { test } from 'node:test'

import { hookNavigation } from '../site/jp-vite/theme/source-navigation.mjs'

const ORIGIN = 'https://example.com'

// A `window` with the parts navigation uses.
function browser(path) {
    const window = {
        scrollY: 0,
        reloads: 0,
        location: new URL(path, ORIGIN),
        history: {
            pushState: (_state, _title, url) => { window.location = new URL(url, ORIGIN) },
            replaceState: (_state, _title, url) => {
                if (url) window.location = new URL(url, ORIGIN)
            },
        },
    }
    window.location.reload = () => { window.reloads++ }

    return window
}

// A promise settled from outside.
function deferred() {
    const made = {}
    made.promise = new Promise((resolve, reject) => Object.assign(made, { resolve, reject }))

    return made
}

// A router following the page lifecycle of VitePress 2.0.0-alpha.21: a load
// commits when no other load started since, and a failed one is retried once
// before the router shows its 404 page. `pages` gives the pending page of each
// path.
function vitepress(window, pages) {
    let latest = null
    const route = { path: null, component: null }
    const router = {
        route,
        async go(href) {
            const url = new URL(href, ORIGIN)
            window.history.pushState({}, '', url)
            await router.loadPage(url.pathname)
        },
        async loadPage(path, retry = false) {
            if ((await router.onBeforePageLoad?.(path)) === false) return
            latest = path
            try {
                const component = await pages[path].promise
                if (latest !== path) return
                latest = null
                await router.onAfterPageLoad?.(path)
                Object.assign(route, { path, component })
            } catch {
                if (!retry) return router.loadPage(path, true)
                if (latest === path) Object.assign(route, { path, component: '404' })
            }
        },
    }

    return router
}

// A site opened on `/`, with a docs page at `/guide` that is still loading.
function site() {
    const window = browser('/')
    const guide = deferred()
    const router = vitepress(window, { '/guide': guide })
    hookNavigation(router, {
        window,
        dev: false,
        pathAt: path => (path.startsWith('/source/') ? path.slice('/source/'.length) : null),
        load: async () => ({ default: 'explorer', __pageData: { title: 'Source' } }),
        markRaw: value => value,
    })

    return { window, guide, router }
}

test('an explorer address is shown by the explorer, titled by its path', async () => {
    const { window, router } = site()

    await router.go('/source/a/index.html#L3')

    assert.equal(window.location.pathname, '/source/a/index.html')
    assert.equal(router.route.path, '/source/a/index.html')
    assert.equal(router.route.component, 'explorer')
    assert.equal(router.route.data.title, 'a/index.html')
    assert.equal(router.route.hash, '#L3')
})

test('a docs page still loading when the explorer opens does not replace it', async () => {
    const { window, guide, router } = site()

    router.go('/guide')
    await setImmediate()
    await router.go('/source/a.rs')
    guide.resolve('guide')
    await setImmediate()

    assert.equal(window.location.pathname, '/source/a.rs')
    assert.equal(router.route.path, '/source/a.rs')
    assert.equal(router.route.component, 'explorer')
})

// The Back button loads a page without going through `router.go`.
test('a docs page still loading does not replace an explorer reached by history', async () => {
    const { window, guide, router } = site()

    router.go('/guide')
    await setImmediate()
    window.location = new URL('/source/a.rs', ORIGIN)
    await router.loadPage('/source/a.rs')
    guide.resolve('guide')
    await setImmediate()

    assert.equal(router.route.component, 'explorer')
})

test('a docs page that fails to load after the explorer opened shows no 404', async () => {
    const { guide, router } = site()

    router.go('/guide')
    await setImmediate()
    await router.go('/source/a.rs')
    guide.reject(new Error('fetch'))
    await setImmediate()

    assert.equal(router.route.path, '/source/a.rs')
    assert.equal(router.route.component, 'explorer')
})

test('a docs page the reader is still waiting for is shown', async () => {
    const { guide, router } = site()
    const loaded = []
    const { onAfterPageLoad } = router
    router.onAfterPageLoad = async (to) => {
        await onAfterPageLoad(to)
        loaded.push(to)
    }

    const going = router.go('/guide')
    guide.resolve('guide')
    await going

    assert.equal(router.route.component, 'guide')
    assert.deepEqual(loaded, ['/guide'])
})
