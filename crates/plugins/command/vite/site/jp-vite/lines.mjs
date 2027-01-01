// Line-range fragment parsing and formatting.
//
// Matches the four forms accepted by `jp wiki check` in Rust. Kept free of Node
// imports so browser code can reuse it.

// Parse a line-range fragment (`L12`, `L12-L24`, `L12-24`, or `12-24`) into a
// 1-based `[start, end]` pair, or `null` for any other fragment.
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

// Format a 1-based line range in forge format (`L12` or `L12-L24`).
export function lineFragment(start, end) {
    return start === end ? `L${start}` : `L${start}-L${end}`
}
