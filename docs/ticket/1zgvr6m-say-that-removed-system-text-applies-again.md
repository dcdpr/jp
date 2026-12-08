# Say that removed system text applies again

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D71
- **Label**: type=enhancement

RFD D71 keeps removed system text in the request, followed by a sentence that
says it was removed.
When a later change adds the same text back, the text is sent a second time in
full.

A sentence that the earlier text applies again would save those tokens.
It only works while the text is still in the request: after a compaction that
summarized it, the text has to be sent in full.
