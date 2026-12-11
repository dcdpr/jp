# Let GPT-6.3 Astra read video through `video_read`

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-11
- **Label**: domain=llm
- **Label**: llm-provider=openai
- **Label**: package=jp_llm
- **Label**: relevant-rfd=118
- **Label**: relevant-rfd=119
- **Label**: type=pre-rfd

GPT-6.3 Astra understands video through a `video_read` tool: the model asks for
segments of a video (time range, frame rate, crop and size, with or without
audio) and reads the returned frames and audio.
No other OpenAI model supports `video_read`.
JP skips `video/*` attachments with a warning.

Source:
<https://developers.openai.com/api/docs/guides/tools-video-understanding>.

The API offers two execution modes, and they need different things from JP:

- **Server.** The video is uploaded with the Files API and referenced by
  `file_id` in an `input_video_reference`.
  OpenAI runs the reads and returns `video_read_call` items with their results
  in the same response.
  JP does not upload files to the Files API or clean up uploaded files
  afterwards.
- **Client.** The tool and the reference carry `execution: "client"` and a
  JP-chosen `video_id`.
  The model emits `video_metadata` and `video_read_call` items, and JP returns
  metadata and the requested frames (JPEG or PNG) and audio (WAV or M4A).
  JP has no video decoder, so this means a new dependency or an external tool
  such as `ffmpeg`.

## To settle

- Which mode to build first.
  Server mode uploads the user's video to OpenAI; client mode keeps it local but
  adds a decoder.
- How the reads are recorded.
  Server reads are provider-executed activity, which RFD 118 and RFD 119 cover.
  Client reads are provider-defined tool calls executed by JP, the category RFD
  119 leaves open.
- How a client read result is replayed.
  Results must be resent with the `compression` value returned by the call.
  Every inline image and audio data URL in a request shares one 512 MiB budget,
  counting attachments, replayed frames, and soundtrack clips, including their
  `data:` prefixes.
  Soundtrack clips, including those in earlier read results, also count toward
  the 64 MiB limit on decoded audio per request shared with audio attachments
  (T-219w3jk), and a request exceeding this limit fails with `audio_too_large`.
- How a video reaches the conversation, since attachments are capped at 10 MiB
  and inlined whole, whereas a video is referenced and read in segments.
