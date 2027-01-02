import { spawn } from 'node:child_process'
import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { readMetadata } from './loaders/metadata.mjs'
import { rfdTickets } from './loaders/rfd-shared.mjs'
import { assembleBoard, COLUMNS, loadTickets } from './loaders/ticket-shared.mjs'
import { readSettings, SRC_DIR, workflowDir } from './settings.mjs'
import { sourceSettings } from './source-settings.mjs'
import { SOURCE_ENDPOINT, SOURCE_ROUTE } from './source-urls.mjs'
import { openSource } from './source.mjs'
import { pageId, parsePage } from './wiki.mjs'

// The dev server's endpoints for the boards, the ticket index, the wiki index,
// and the source explorer.
//
// Reads are answered on any dev server. Writes are accepted only under
// `jp vite serve`, which names the workspace root in `JP_VITE_SERVE`, and only
// when the checks it ran before starting the site passed: a failure is in
// `JP_VITE_PROBLEM`, and a site that may misread its documents must not write
// them either. Workflows listed in `JP_VITE_UNCHECKED` have no installed
// plugin verified by `jp vite serve`, so they are rendered read-only.
//
// Every write but the priority board's goes through `jp`, the one
// implementation of the document formats, with the directories the site shows
// pinned by `--cfg`: a configuration changed since the settings were written
// can't move a write away from what the site displays. The priority board
// writes its file itself, because it posts the whole layout, milestones
// included, which no `jp rfd` command takes.

// Plural display names for the documents managed by each workflow.
const DOCUMENTS = { rfd: 'RFDs', ticket: 'tickets', wiki: 'wiki pages' }

// Return the reason the dev server refuses writes for workflow `kind`
// (`rfd`, `ticket`, or `wiki`), or `null` when writes are allowed.
export function writeRefusal(kind, env = process.env) {
    if (env.JP_VITE_PROBLEM) return env.JP_VITE_PROBLEM
    if (!env.JP_VITE_SERVE) {
        return 'This dev server is read-only. Start the site with `jp vite serve` to edit it.'
    }
    if ((env.JP_VITE_UNCHECKED ?? '').split(',').includes(kind)) {
        return `\`jp ${kind}\` is not installed, so ${DOCUMENTS[kind]} are read-only. ` +
            'Install it from the same JP revision as `jp-vite`, then restart `jp vite serve`.'
    }
    return null
}

// Return the workflows that accept writes on this dev server.
export function editableWorkflows(env = process.env) {
    return Object.keys(DOCUMENTS).filter(kind => writeRefusal(kind, env) === null)
}

// How long a `jp` command a request waits on may run. None of them waits on a
// model, and each takes well under a second, so one still running after this
// is stuck.
const COMMAND_TIMEOUT = 15 * 1000

// Run `jp` with `args`, the site's directories pinned with `--cfg`.
//
// It runs in the workspace root `jp vite serve` named, or in the VitePress
// source directory on a dev server started another way, which only reads.
//
// Plugin downloads are disabled so a missing plugin fails the command rather
// than being downloaded without a revision check.
//
// It runs in a session of its own, with no terminal. `jp vite serve` runs in a
// background process group of the user's terminal, so a `jp` that kept that
// terminal would be stopped by the first read or mode change it made there, and
// nothing would resume it. There is nobody to answer a prompt either, hence
// `--no-interactive` and no stdin.
//
// A command still running after `COMMAND_TIMEOUT` is killed with its whole
// process group.
function jp(args) {
    const settings = readSettings()
    const pinned = ['--no-interactive']
    if (settings.rfd) pinned.push('--cfg', `plugins.command.rfd.options.dir=${settings.rfd.dir}`)
    if (settings.ticket) {
        pinned.push('--cfg', `plugins.command.ticket.options.dir=${settings.ticket.dir}`)
    }
    if (settings.wiki) {
        pinned.push('--cfg', `plugins.command.wiki.options.dir=${settings.wiki.dir}`)
    }

    return new Promise((done) => {
        const command = `jp ${args.join(' ')}`
        let stdout = ''
        let stderr = ''
        let timedOut = false
        let settled = false
        let timer = null

        // A child that fails to start reports `error` and may report `close`
        // after it, so whichever comes first answers.
        const finish = (ok, output) => {
            if (settled) return
            settled = true
            clearTimeout(timer)
            if (!ok) console.warn(`[jp-vite] ${command} failed:\n${output}`)
            done({ ok, output: output.trim() })
        }

        const child = spawn('jp', [...pinned, ...args], {
            cwd: process.env.JP_VITE_SERVE || SRC_DIR,
            env: { ...process.env, JP_NO_PLUGIN_DOWNLOAD: '1' },
            detached: true,
            stdio: ['ignore', 'pipe', 'pipe'],
            windowsHide: true,
        })
        child.stdout.setEncoding('utf-8').on('data', (chunk) => { stdout += chunk })
        child.stderr.setEncoding('utf-8').on('data', (chunk) => { stderr += chunk })

        timer = setTimeout(() => {
            timedOut = true
            killGroup(child)
        }, COMMAND_TIMEOUT)

        child.on('error', (err) => finish(false, `${command}: ${err.message ?? err}`))
        child.on('close', (code) => {
            if (timedOut) {
                // Its stderr names the trace log, which says where it stopped.
                return finish(false, `${command} gave no answer within ` +
                    `${Math.round(COMMAND_TIMEOUT / 1000)} seconds and was stopped.\n${stderr}`)
            }
            finish(code === 0, stdout || stderr || `${command} exited with ${code}`)
        })
    })
}

// Kill a detached child and everything else in the process group it leads.
//
// `SIGKILL` rather than `SIGTERM`: `jp` takes `SIGTERM` as a request to shut
// down gracefully, which it acts on only where it checks for one, and a process
// its terminal has stopped doesn't act on `SIGTERM` at all.
function killGroup(child) {
    try {
        process.kill(process.platform === 'win32' ? child.pid : -child.pid, 'SIGKILL')
    } catch {
        child.kill('SIGKILL')
    }
}

// Read a JSON request body of at most `limit` bytes.
//
// Resolves to `undefined` once it has answered the request itself, because the
// body was too large or not JSON.
function readJson(req, res, limit) {
    return new Promise((done) => {
        let body = ''
        let tooBig = false
        req.on('data', (chunk) => {
            if (tooBig) return
            body += chunk
            if (body.length > limit) {
                tooBig = true
                res.statusCode = 413
                res.end('payload too large')
                req.destroy()
                done(undefined)
            }
        })
        req.on('end', () => {
            if (tooBig) return
            try {
                done(JSON.parse(body))
            } catch {
                res.statusCode = 400
                res.end('invalid JSON')
                done(undefined)
            }
        })
    })
}

// `handler` as connect middleware.
//
// The handlers are async, and connect only catches what a handler throws
// synchronously: a rejection would leave the request open. Passing it to `next`
// answers it with a 500 instead.
function endpoint(handler) {
    return (req, res, next) => {
        handler(req, res, next).catch(next)
    }
}

function reply(res, code, payload) {
    res.statusCode = code
    res.setHeader('Content-Type', 'application/json')
    res.end(JSON.stringify(payload))
}

// Answer in plain text, which is how the boards read a rejected request.
function refuse(res, code, message) {
    res.statusCode = code
    res.end(message)
}

// The RFD priority board (`/rfd/priority`).
//
// The board POSTs the reordered layout here, and this persists it to
// `.priority.json` in the RFD directory the settings name.
const rfdPriorityWriter = {
    name: 'rfd-priority-writer',
    configureServer(server) {
        server.middlewares.use('/__rfd-priority', endpoint(async (req, res, next) => {
            const dir = workflowDir(readSettings(), 'rfd')
            if (!dir) return refuse(res, 404, 'This project has no RFDs.')

            // Dotted, and deliberately not `priority.json`: a page lives at
            // `/rfd/priority`, and Vite's module resolver would answer a cold
            // document request for it with the JSON transformed into an ES
            // module.
            const file = resolve(dir, '.priority.json')

            // The board fetches this on mount to bypass the data loader's
            // dev-lifetime cache, so a refresh reflects the saved file.
            if (req.method === 'GET') {
                res.setHeader('Content-Type', 'application/json')
                try {
                    res.end(readFileSync(file))
                } catch {
                    res.end('{"planned":[],"backlog":[]}')
                }
                return
            }

            if (req.method !== 'POST') return next()

            const refusal = writeRefusal('rfd')
            if (refusal) return refuse(res, 403, refusal)

            const parsed = await readJson(req, res, 256 * 1024)
            if (parsed === undefined) return

            const isStrArray = (v) =>
                Array.isArray(v) && v.every((x) => typeof x === 'string')
            const isGroup = (g) =>
                g !== null &&
                typeof g === 'object' &&
                (g.milestone === null || typeof g.milestone === 'string') &&
                isStrArray(g.ids)
            if (
                !Array.isArray(parsed.planned) ||
                !parsed.planned.every(isGroup) ||
                !isStrArray(parsed.backlog)
            ) {
                return refuse(res, 400, 'expected { planned: [{ milestone, ids }], backlog }')
            }

            const out = {
                planned: parsed.planned.map((g) => ({
                    milestone: g.milestone,
                    ids: g.ids,
                })),
                backlog: parsed.backlog,
            }
            try {
                writeFileSync(file, JSON.stringify(out, null, 2) + '\n')
            } catch (err) {
                return refuse(res, 500, String(err))
            }

            reply(res, 200, { ok: true })
        }))
    },
}

// The ticket board (`/ticket/board`).
//
// Two pieces of state, kept apart (see RFD 100): the order within a column
// lives in the board file, `.board.json`, and a ticket's status lives in the
// ticket file. A drag posts one move — the ticket, the column it landed in, and
// its neighbours there — which becomes one `jp ticket status` naming the
// neighbour it landed next to. That neighbour is checked before anything
// changes, so a refused drop leaves the board as it was.
const ticketBoardWriter = {
    name: 'ticket-board-writer',
    configureServer(server) {
        server.middlewares.use('/__ticket-board', endpoint(async (req, res, next) => {
            if (req.method === 'GET') {
                try {
                    const { columns, doneLimit } = assembleBoard()
                    return reply(res, 200, { columns, doneLimit })
                } catch (err) {
                    return refuse(res, 500, String(err?.message ?? err))
                }
            }

            if (req.method !== 'POST') return next()

            const refusal = writeRefusal('ticket')
            if (refusal) return refuse(res, 403, refusal)

            const parsed = await readJson(req, res, 4 * 1024)
            if (parsed === undefined) return

            // Arguments are built here rather than taken from the request, so
            // a request can only ask for what the CLI already offers.
            const ticketId = (v) => (typeof v === 'string' && /^T-[0-9a-z]{7}$/.test(v) ? v : null)
            const id = ticketId(parsed.id)
            const column = COLUMNS.find((c) => c.status === parsed.status)
            const after = ticketId(parsed.after)
            const before = ticketId(parsed.before)
            if (!id || !column) {
                return refuse(res, 400, 'expected { id, status, moved, after, before }')
            }

            // Placed below the ticket above it, or above the one below when it
            // landed at the top. Alone in its column, it needs no place.
            const place = after ? ['--after', after] : before ? ['--before', before] : []
            if (parsed.moved !== true && place.length === 0) {
                return reply(res, 200, { ok: true, output: '' })
            }

            const moved = await jp(['ticket', 'status', id, column.status, ...place])
            if (!moved.ok) return reply(res, 500, moved)

            reply(res, 200, { ok: true, output: moved.output })
        }))
    },
}

// Ticket management on the ticket index and the ticket pages: add, edit,
// delete, and check or uncheck a checklist item.
//
// Every write shells out to `jp ticket`, which is the one implementation of the
// ticket format. Reimplementing id allocation, slugs, and the file template
// here would be a second writer to keep in step, and they would drift.
const ticketWriter = {
    name: 'ticket-writer',
    configureServer(server) {
        server.middlewares.use('/__ticket', endpoint(async (req, res, next) => {
            // A GET reads one ticket back, which is how the edit form gets the
            // current description: the index loader doesn't carry it.
            if (req.method === 'GET') {
                const id = new URL(req.url, 'http://localhost').searchParams.get('id')
                if (!id) return reply(res, 400, { ok: false, output: 'missing id' })

                const { ok, output } = await jp(['-F', 'json', 'ticket', 'show', id])
                if (!ok) return reply(res, 500, { ok, output })

                try {
                    return reply(res, 200, { ok: true, ...JSON.parse(output) })
                } catch {
                    return reply(res, 500, { ok: false, output: 'unreadable ticket JSON' })
                }
            }

            if (req.method !== 'POST') return next()

            const refusal = writeRefusal('ticket')
            if (refusal) return reply(res, 403, { ok: false, output: refusal })

            const parsed = await readJson(req, res, 256 * 1024)
            if (parsed === undefined) return

            const { commands, refusal: invalid } = ticketCommands(parsed)
            if (invalid) return refuse(res, 400, invalid)

            // In order, stopping at the first that fails.
            const outputs = []
            for (const args of commands) {
                const { ok, output } = await jp(args)
                if (output) outputs.push(output)
                if (!ok) return reply(res, 500, { ok, output: outputs.join('\n') })
            }
            reply(res, 200, { ok: true, output: outputs.join('\n') })
        }))
    },
}

// The `jp` commands a ticket-index request runs, in order, as `{ commands }`,
// or why it is refused, as `{ refusal }`.
//
// Flags are built here rather than taken from the client, so a request can only
// ask for what the CLI already offers.
export function ticketCommands(parsed) {
    const text = (value) => (typeof value === 'string' ? value : '')
    const flag = (name, value) => (text(value) ? [name, text(value)] : [])
    // `labels` left out leaves the labels alone; an empty list clears them.
    const named = Array.isArray(parsed.labels)
        ? parsed.labels.map(text).filter(Boolean)
        : null
    // One `--label` per label. `edit` replaces the whole set with them, so the
    // index sends labels only when they changed.
    const labels = (named ?? []).flatMap(label => ['--label', label])

    switch (parsed.action) {
        case 'add':
            if (!text(parsed.title)) return { refusal: 'add needs a title' }
            return {
                commands: [['ticket', 'add', text(parsed.title),
                    ...flag('--body', parsed.body),
                    ...labels]],
            }
        case 'edit': {
            const id = text(parsed.id)
            // `edit` takes no `--label` to mean none, so an empty list is a
            // `label rm` naming nothing, which takes every label off.
            const clear = named !== null && named.length === 0
                ? [['ticket', 'label', 'rm', '--id', id]]
                : []
            // One `edit`; a new title also moves the file to its slug.
            const edit = ['ticket', 'edit', id,
                ...flag('--title', parsed.title),
                ...flag('--body', parsed.body),
                ...flag('--status', parsed.status),
                ...labels]
            // With nothing to change, `jp ticket edit` opens an editor, which a
            // dev-server request has no terminal for.
            return { commands: [...clear, ...(edit.length > 3 ? [edit] : [])] }
        }
        case 'delete':
            return { commands: [['ticket', 'delete', text(parsed.id)]] }
        case 'check':
        case 'uncheck': {
            // Pass the item text with `=` so a leading `-` is not parsed as a
            // flag.
            const item = text(parsed.item).trim()
            if (!text(parsed.id) || !item) {
                return { refusal: `${parsed.action} needs a ticket id and an item` }
            }
            return {
                commands: [['ticket', 'edit', text(parsed.id), `--${parsed.action}=${item}`]],
            }
        }
        default:
            return { refusal: 'expected action: add, edit, delete, check, or uncheck' }
    }
}

// Page management on the wiki index and the wiki pages: add, edit a page or one
// of its sections, archive.
//
// Every write shells out to `jp wiki`, which is the one implementation of the
// page format; a page is archived rather than deleted, so links to it still
// resolve. A read returns a page's own text, or one section's, embeds
// unexpanded, which is what an edit replaces.
const wikiWriter = {
    name: 'wiki-writer',
    configureServer(server) {
        server.middlewares.use('/__wiki', endpoint(async (req, res, next) => {
            if (req.method === 'GET') {
                const params = new URL(req.url, 'http://localhost').searchParams
                const id = pageId(params.get('id'))
                if (!id) return reply(res, 400, { ok: false, output: 'missing id' })

                const section = params.get('section')
                if (section) {
                    // Sections are found the way `jp wiki edit` finds them.
                    const { ok, output } = await jp(
                        ['-F', 'json', 'wiki', 'show', id, `--section=${section}`, '--raw'],
                    )
                    if (!ok) return reply(res, 500, { ok, output })

                    try {
                        return reply(res, 200, { ok: true, ...JSON.parse(output) })
                    } catch {
                        return reply(res, 500, { ok: false, output: 'unreadable section JSON' })
                    }
                }

                const page = readPage(id)
                if (!page) return reply(res, 404, { ok: false, output: `No wiki page ${id}.` })

                return reply(res, 200, { ok: true, ...page })
            }

            if (req.method !== 'POST') return next()

            const refusal = writeRefusal('wiki')
            if (refusal) return reply(res, 403, { ok: false, output: refusal })

            const parsed = await readJson(req, res, 256 * 1024)
            if (parsed === undefined) return

            const { commands, refusal: invalid } = wikiCommands(parsed)
            if (invalid) return refuse(res, 400, invalid)

            const outputs = []
            for (const args of commands) {
                const { ok, output } = await jp(args)
                if (output) outputs.push(output)
                if (!ok) return reply(res, 500, { ok, output: outputs.join('\n') })
            }
            reply(res, 200, { ok: true, output: outputs.join('\n') })
        }))
    },
}

// The page `id` names, as the edit form reads it: its metadata and its own
// text below them; `null` when there is no such page.
function readPage(id) {
    const dir = workflowDir(readSettings(), 'wiki')
    if (!dir) return null

    let names
    try {
        names = readdirSync(dir)
    } catch {
        return null
    }
    const name = names.find(file => file.startsWith(`${id.slice(2)}-`) && file.endsWith('.md'))
    if (!name) return null

    const content = readFileSync(resolve(dir, name), 'utf-8')
    return { ...parsePage(content, name), body: readMetadata(content).body }
}

// The `jp` commands a wiki-index request runs, in order, as `{ commands }`, or
// why it is refused, as `{ refusal }`.
//
// Flags are built here rather than taken from the client, so a request can only
// ask for what the CLI already offers. Each value is joined to its flag with
// `=`, so text opening with `-`, such as a list, isn't read as another flag.
// Labels are sent as the whole set, and `labelsBefore` as the set the form
// opened with: an edit adds and removes the difference, so a label nobody
// touched stays as written. An edit naming a `section` replaces only that
// section with `body`, and an empty `parent` makes the page a top page.
export function wikiCommands(parsed) {
    const text = (value) => (typeof value === 'string' ? value : '')
    const flag = (name, value) => (text(value) ? [`${name}=${text(value)}`] : [])
    const list = (value) => (Array.isArray(value) ? value.map(text).filter(Boolean) : null)

    switch (parsed.action) {
        case 'add': {
            if (!text(parsed.title)) return { refusal: 'add needs a title' }
            const labels = (list(parsed.labels) ?? []).map(label => `--label=${label}`)
            return {
                commands: [['wiki', 'add', text(parsed.title),
                    ...flag('--status', parsed.status),
                    ...flag('--summary', parsed.summary),
                    ...flag('--parent', parsed.parent),
                    ...flag('--body', parsed.body),
                    ...labels]],
            }
        }
        case 'edit': {
            const id = pageId(text(parsed.id))
            if (!id) return { refusal: 'edit needs a page id' }

            const labels = list(parsed.labels)
            const before = list(parsed.labelsBefore) ?? []
            const removed = labels ? before.filter(label => !labels.includes(label)) : []
            const added = labels ? labels.filter(label => !before.includes(label)) : []
            if (text(parsed.section) && typeof parsed.body !== 'string') {
                return { refusal: 'a section edit needs a body' }
            }
            // A body may be empty when it replaces a section, which empties it.
            const body = text(parsed.section) || text(parsed.body)
                ? [`--body=${text(parsed.body)}`]
                : []
            const parent = typeof parsed.parent === 'string'
                ? [`--parent=${text(parsed.parent) || 'none'}`]
                : []
            const edit = ['wiki', 'edit', id,
                ...flag('--title', parsed.title),
                ...flag('--summary', parsed.summary),
                ...flag('--status', parsed.status),
                ...parent,
                ...body,
                ...flag('--section', parsed.section),
                ...removed.map(label => `--remove-label=${label}`),
                ...added.map(label => `--add-label=${label}`)]
            // With nothing to change, `jp wiki edit` opens an editor, which a
            // dev-server request has no terminal for.
            return { commands: edit.length > 3 ? [edit] : [] }
        }
        case 'archive': {
            const id = pageId(text(parsed.id))
            if (!id) return { refusal: 'archive needs a page id' }
            return { commands: [['wiki', 'archive', id]] }
        }
        default:
            return { refusal: 'expected action: add, edit, or archive' }
    }
}

// What the tickets say about each RFD (`/rfd/priority`): which are in
// development, and how many tickets name each.
//
// The board reads this on mount. The tickets change on the ticket board, and
// the data loader caches for the server's lifetime, so without this the board
// shows the state it was built with. Read through the site's own rule.
const rfdTicketsReader = {
    name: 'rfd-tickets-reader',
    configureServer(server) {
        server.middlewares.use('/__rfd-tickets', endpoint(async (req, res, next) => {
            if (req.method !== 'GET') return next()

            try {
                const inDevelopment = []
                const ticketCounts = {}
                for (const [num, linked] of rfdTickets(loadTickets())) {
                    if (linked.inDevelopment) inDevelopment.push(num)
                    ticketCounts[num] = linked.tickets.size
                }

                return reply(res, 200, { inDevelopment, ticketCounts })
            } catch (err) {
                return refuse(res, 500, String(err?.message ?? err))
            }
        }))
    },
}

// Read-only Vite middleware for the source explorer (`/source/`).
//
// `GET /__source?tree=1` returns the eligible file list. `GET /__source?path=`
// renders a file or directory directly from the working tree as HTML so edits
// appear on refresh. Only eligible paths are served, blocking untracked,
// excluded, and out-of-workspace files.
//
// Browser HTML navigations under `/source/` are rewritten to `/source/` so Vite
// does not try to serve paths such as `/source/src/main.ts` as site modules.
// When disabled, `/source/` paths are left untouched so projects can host their
// own pages there.
//
// `explorer` holds the Shiki highlighter once VitePress initializes it; see
// `openSource` in `./source.mjs`. `read` returns the current site settings.
export function sourceServer(explorer, read = readSettings) {
    return {
        name: 'source-explorer',
        configureServer(server) {
            const base = server.config.base
            const page = base.replace(/\/$/, '') + SOURCE_ROUTE
            server.middlewares.use((req, _res, next) => {
                // Rewrite browser HTML navigations, not script or stylesheet
                // requests.
                const opened = req.method === 'GET' && req.headers.accept?.includes('text/html')
                if (opened && req.url.startsWith(page) && sourceSettings(read()).enable) {
                    req.url = page
                }
                next()
            })

            server.middlewares.use(SOURCE_ENDPOINT, endpoint(async (req, res, next) => {
                if (req.method !== 'GET') return next()

                const settings = read()
                if (!sourceSettings(settings).enable) {
                    return refuse(res, 404, 'The source explorer is disabled ' +
                        '(`plugins.command.vite.options.source.enable = false`).')
                }

                const params = new URL(req.url, 'http://localhost').searchParams
                const source = openSource(explorer, { settings, base })
                if (params.has('tree')) return reply(res, 200, { files: source.files })
                if (!params.has('path')) {
                    return refuse(res, 400, 'Expected `?tree=1` or `?path=<path>` query parameter.')
                }

                const path = params.get('path')
                const html = await source.view(path)
                if (html === null) {
                    return refuse(res, 404, `Path \`${path}\` is not available in the source ` +
                        'explorer. Only git-tracked files not matched by `source.exclude` are served.')
                }

                res.setHeader('Content-Type', 'text/html; charset=utf-8')
                res.end(html)
            }))
        },
    }
}

// Vite plugins for endpoints that require no configuration arguments.
export const devServer = [
    rfdPriorityWriter,
    rfdTicketsReader,
    ticketBoardWriter,
    ticketWriter,
    wikiWriter,
]
