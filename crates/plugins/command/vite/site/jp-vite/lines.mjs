// Line ranges, as a link's fragment names them and as the site writes them.
//
// `jp wiki check` reads the same four forms in Rust. No Node imports, so the
// browser can use it too.

// A line range a fragment names: `L12`, `L12-L24`, `L12-24`, or `12-24`, as
// `[start, end]` 1-based lines; `null` for any other fragment.
export function lineRange(fragment) {
    const number = text => (/^\d+$/.test(text) ? Number(text) : null)
    const pair = (start, end) => (start === null || end === null ? null : [start, end])

    if (fragment.startsWith('L')) {
        const rest = fragment.slice(1)
        const dash = rest.indexOf('-')
        if (dash < 0) {
            const line = number(rest)
            return line === null ? null : [line, line]
        }
        const end = rest.slice(dash + 1)
        return pair(number(rest.slice(0, dash)), number(end.startsWith('L') ? end.slice(1) : end))
    }

    const dash = fragment.indexOf('-')
    if (dash < 0) return null

    return pair(number(fragment.slice(0, dash)), number(fragment.slice(dash + 1)))
}

// The fragment naming lines `start` to `end`, written the way a forge reads
// it: `L12`, or `L12-L24`.
export function lineFragment(start, end) {
    return start === end ? `L${start}` : `L${start}-L${end}`
}
