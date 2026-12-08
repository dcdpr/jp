# Text attachments are XML-escaped for non-Anthropic models

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-25
- **Label**: domain=llm
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=143
- **Label**: type=bug

`text_attachments_to_xml` (`crates/jp_conversation/src/thread.rs`) wraps
attached text in an XML `<documents>` block.
`Documents::try_to_xml` switches the serializer to CDATA only when some
document's content contains `<` or `>`.
In every other case the content is written as XML text, and quick-xml escapes
`&` there, at every quote level it offers.

So an attached file that holds `&` and no angle bracket, such as a shell script
with `a && b`, would reach the model as `a &amp;&amp; b`.

Seven provider adapters call the function: cerebras, google, llamacpp, ollama,
openai, openrouter, and vllm.
Anthropic sends `document` blocks and is not affected.

Read from the source and the quick-xml documentation on 2026-11-25.
Not reproduced, and no test pins the output for content with `&`.

- [ ] Add a test with a text attachment containing `&` and no `<` or `>`, and
      one mixing documents with and without angle brackets
- [ ] If the content is altered, write every document's content as CDATA, and
      handle content that contains `]]>`

RFD 143 Phase 5 removes this function: the adapters deliver the text layout in
its place.
RFD 065 Phase 3 keeps it, and calls it once for each request that has text
resources, so this ticket stays open through that phase.
