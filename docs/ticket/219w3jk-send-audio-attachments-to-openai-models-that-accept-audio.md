# Send audio attachments to OpenAI models that accept audio

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-11
- **Label**: domain=llm
- **Label**: llm-provider=openai
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: type=feature

GPT-6.3 Astra accepts audio in the Responses API as an `input_audio` content
item, and is currently the only OpenAI model that supports it.
JP already reads audio files as binary attachments (`jp_attachment_file_content`
detects them with `infer`), but the OpenAI provider sends only `image/*` and
`application/pdf`, and skips every other media type with a warning.

An inline item is `{"type": "input_audio", "audio_url": "data:<media
type>;base64,..."}`.
OpenAI accepts `audio/wav`, `audio/mpeg`, `audio/mp4`, `audio/webm`,
`audio/ogg`, and `audio/pcm` (which also needs a `format` with a sample rate,
and which `infer` never detects).

`infer` 0.19 reports some of these under other names, so the provider has to map
them:

| File    | `infer` reports | OpenAI expects |
| ------- | --------------- | -------------- |
| `.wav`  | `audio/x-wav`   | `audio/wav`    |
| `.m4a`  | `audio/m4a`     | `audio/mp4`    |
| `.opus` | `audio/opus`    | `audio/ogg`    |

WebM is out of scope.
`infer` reports both audio-only `.webm` files and screen recordings as
`video/webm`, so mapping by media type would send a video as `input_audio`.
Telling them apart needs track inspection, so `video/webm` stays on the skip
path.

OpenAI enforces three limits
(<https://developers.openai.com/api/docs/guides/audio-understanding>): 20
minutes per recording, 50 MiB per inline data URL, and 64 MiB of decoded audio
per request (including audio from earlier turns).
A request over the decoded limit fails with `audio_too_large`.
The 10 MiB binary attachment cap in `jp_attachment_file_content` keeps each file
under the inline limit, but does not keep a conversation under the decoded
limit.

- [ ] Add an `input_audio` variant to `ContentItem` in the `openai-responses-rs`
      fork, and bump the pinned revision.
- [ ] Add a catalog feature flag for audio input, set on `gpt-6.3-astra`.
- [ ] Send mapped audio attachments as `input_audio` on flagged models; keep the
      skip warning for other models and unmapped types.
- [ ] Report `audio_too_large` as an error that names the cause.
- [ ] Test the request body for each mapped type and for an unflagged model, and
      verify that `video/webm` attachments are still skipped.
