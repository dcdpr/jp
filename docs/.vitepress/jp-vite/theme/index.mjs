import { defineAsyncComponent, h } from 'vue'

import DocLabels from './DocLabels.vue'
import DocBreadcrumb from './DocBreadcrumb.vue'
import DocCrumbs from './DocCrumbs.vue'
import DocLinkColors from './DocLinkColors.vue'
import DocReferences from './DocReferences.vue'
import SiteProblem from './SiteProblem.vue'
import TicketChecklist from './TicketChecklist.vue'
import WikiEditor from './WikiEditor.vue'
import { routeSource } from './source-route.mjs'
import './style.css'

// What the RFD, ticket, and wiki pages need from the project's theme entry: the
// components the pages render their lists with, and what the default layout
// shows above and below a document.
//
//     import DefaultTheme from 'vitepress/theme'
//     import { h } from 'vue'
//     import { docAfter, docBefore, enhanceApp } from '../jp-vite/theme/index.mjs'
//
//     export default {
//         extends: DefaultTheme,
//         enhanceApp,
//         Layout: () => h(DefaultTheme.Layout, null, {
//             'doc-before': docBefore,
//             'doc-after': docAfter,
//         }),
//     }

// Register the components a page renders a list with, by tag:
//
// - `<RfdIndex />`: the published RFDs.
// - `<RfdDraftIndex />`: the draft RFDs.
// - `<RfdBoard />`: the RFD priority board.
// - `<TicketIndex />`: every ticket.
// - `<TicketBoard />`: the ticket board.
// - `<TicketChildren />`: the tickets filed under the ticket it is on, which
//   every ticket page's header shows.
// - `<WikiIndex />`: every wiki page.
// - `<WikiChildren />`: the wiki pages under the page it is on, or with no page
//   around it, the top pages.
// - `<SourceExplorer />`: the workspace's files, and the one the address names.
// - `<DocLabels />`: a document's labels, which every RFD, ticket, and wiki
//   page's header shows.
//
// Each but `<DocLabels />` is loaded when a page first renders it, rather than
// with every page; that one is on most of them. The router is taught the source
// explorer's addresses as well. A theme entry with an `enhanceApp` of its own
// calls this from it, with what VitePress gave it.
export function enhanceApp({ app, router, siteData }) {
    app.component('DocLabels', DocLabels)
    app.component('RfdIndex', defineAsyncComponent(() => import('./RfdIndex.vue')))
    app.component('RfdDraftIndex', defineAsyncComponent(() => import('./RfdDraftIndex.vue')))
    app.component('RfdBoard', defineAsyncComponent(() => import('./RfdBoard.vue')))
    app.component('TicketIndex', defineAsyncComponent(() => import('./TicketIndex.vue')))
    app.component('TicketBoard', defineAsyncComponent(() => import('./TicketBoard.vue')))
    app.component('TicketChildren', defineAsyncComponent(() => import('./TicketChildren.vue')))
    app.component('WikiIndex', defineAsyncComponent(() => import('./WikiIndex.vue')))
    app.component('WikiChildren', defineAsyncComponent(() => import('./WikiChildren.vue')))
    app.component('SourceExplorer', defineAsyncComponent(() => import('./SourceExplorer.vue')))
    routeSource(router, siteData)
}

// Render the components for the default layout's `doc-before` slot: any startup
// problem reported by `jp vite serve`, the breadcrumb back to the index, parent
// links for child tickets, document link colors, checklist toggling on ticket
// pages, and hierarchy breadcrumbs and inline editing on wiki pages.
//
// Each component renders only on the pages it applies to, so all of them can be
// mounted in the slot unconditionally.
export function docBefore() {
    return [
        h(SiteProblem),
        h(DocBreadcrumb),
        h(DocCrumbs, { kind: 'ticket' }),
        h(DocLinkColors),
        h(TicketChecklist),
        h(WikiEditor),
    ]
}

// What the RFD, ticket, and wiki pages add below a document, for the default
// layout's `doc-after` slot: what the document references, and what references
// it.
export function docAfter() {
    return [h(DocReferences)]
}
