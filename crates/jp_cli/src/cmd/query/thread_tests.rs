use jp_config::AppConfig;

use super::*;

/// Every section comes from `assistant.system_prompt_sections` or
/// `assistant.instructions`.
/// A section added on top of those, such as one that depends on whether a tool
/// is enabled, would change the system prompt of a running conversation without
/// a change to its config.
#[test]
fn build_sections_returns_only_the_configured_sections_by_position() {
    let mut assistant = AppConfig::new_test().assistant;
    assistant.system_prompt_sections = vec![SectionConfig {
        content: "second".to_owned(),
        tag: None,
        title: None,
        position: 1,
    }];
    assistant.instructions = vec![
        InstructionsConfig::default()
            .with_title("first")
            .with_item("item"),
    ];

    let sections = build_sections(&assistant);
    let rendered: Vec<_> = sections.iter().map(SectionConfig::render).collect();

    assert_eq!(rendered, [
        "<instruction title=\"first\">\n- item\n</instruction>",
        "second"
    ]);
}
