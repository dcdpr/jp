// Source explorer settings. Kept free of Node imports so browser code can reuse
// them.

// Extract source explorer settings with defaults applied.
export function sourceSettings(settings) {
    const source = settings.source ?? {}

    return {
        enable: source.enable ?? true,
        publish: source.publish ?? false,
        exclude: source.exclude ?? [],
    }
}

// Return `true` if the explorer serves files in this run. The dev server serves
// them directly, while a static build (`build`) has them only when
// `source.publish` is set.
//
// When `false`, routes under `/source/` belong to the project.
export function explorerActive(settings, build) {
    const { enable, publish } = sourceSettings(settings)

    return enable && (publish || !build)
}
