# Test that Google and OpenRouter send resources before text

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: domain=llm
- **Label**: llm-provider=google
- **Label**: llm-provider=openrouter
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: type=follow-up

Every provider sends the resources attached to a chat request ahead of that
request's text (T-24t2b2p).
A test pins that order for three of the code paths:

- Anthropic: `a_changed_attachment_extends_the_previous_request`
- OpenAI: `resources_precede_the_message_text`
- The shared helper `text_with_documents`, which Cerebras, Ollama, and the
  OpenAI-compatible providers use:
  `text_resources_precede_the_message_as_xml_documents`

Google (`google.rs`) and OpenRouter (`openrouter/messages.rs`) build the message
themselves: the XML `<documents>` block, then the binary resources, then the
text.
Read from the code on 2026-12-21, no unit test asserts that order for a text
resource in either one.
Their recorded `test_image_attachment` fixtures cover an image only.

- [ ] Add a unit test to each: a request with a text resource, a binary
      resource, and text sends them in that order

It does not conflict with RFD 105 phase 1 (T-1zgv8km) if it lands first; after
it, the test goes where that phase leaves the request building.
