use indexmap::IndexMap;
use jp_config::conversation::tool::{
    PartialEnableConfig, PartialOneOrManyTypes, PartialToolConfig, PartialToolParameterConfig,
    RunMode, ToolSource,
    style::{
        InlineResults, LinkStyle, ParametersStyle, PartialDisplayStyleConfig,
        PartialErrorStyleConfig,
    },
};
use jp_tool::DESCRIBE_TOOLS;

pub fn all() -> IndexMap<String, PartialToolConfig> {
    IndexMap::from([(DESCRIBE_TOOLS.to_owned(), describe_tools())])
}

/// Returns the built-in `describe_tools` tool configuration.
#[must_use]
pub fn describe_tools() -> PartialToolConfig {
    PartialToolConfig {
        source: Some(ToolSource::Builtin { tool: None }),
        enable: Some(PartialEnableConfig::LOCKED_ON),
        description: Some(
            "Get detailed descriptions, usage examples, and the full parameters schema for one or \
             more tools, including the constraints a parameter's description names without their \
             values."
                .to_owned(),
        ),
        parameters: IndexMap::from([("tools".to_owned(), PartialToolParameterConfig {
            kind: Some(PartialOneOrManyTypes::One("array".to_owned())),
            required: Some(true),
            description: Some("Array of tool names to describe".to_owned()),
            items: Some(Box::new(PartialToolParameterConfig {
                kind: Some(PartialOneOrManyTypes::One("string".to_owned())),
                ..Default::default()
            })),
            ..Default::default()
        })])
        .into(),
        run: Some(RunMode::Allow),
        style: Some(PartialDisplayStyleConfig {
            hidden: Some(true),
            joins_reasoning: None,
            inline_results: Some(InlineResults::Off),
            results_file_link: Some(LinkStyle::Off),
            parameters: Some(ParametersStyle::Off),
            // A built-in runs in-process and writes no stderr.
            print_stderr: Some(false),
            error: PartialErrorStyleConfig::default(),
        }),
        ..Default::default()
    }
}
