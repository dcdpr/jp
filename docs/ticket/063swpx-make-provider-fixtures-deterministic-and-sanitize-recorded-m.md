# Make provider fixtures deterministic and sanitize recorded machine data

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-08-21
- **Label**: domain=llm
- **Label**: package=jp_llm
- **Label**: type=task

Several fixtures contain avoidable nondeterminism or local machine data:

- The common tool prompt asks the model to provide arbitrary arguments.
- `banana.jpg` depicts an apple and the test uses a substring assertion.
- Every generic OpenAI fixture uses the same conversation timestamp and
  prompt-cache key.
- Other recorded fixtures contain host names, UUIDs, process IDs, and absolute
  paths.

Acceptance criteria:

- Replace the arbitrary tool prompt with separate deterministic scalar, array,
  default, and nested-value cases.
- Rename the image fixture to match its content and compare the normalized
  answer exactly.
- Give each cassette a fixed distinct conversation identity while keeping all
  turns in one cassette on the same identity.
- Extend fixture post-processing to normalize user paths, host names, device
  UUIDs, process IDs, and timestamps when those values are not under test.
- Add a fixture lint test that rejects common absolute home-directory patterns
  and known secret header/query fields.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-27T15:30:14Z

T-1sb5a1g took the home-path part: `Vcr` redacts the home and per-user temp
directories from recorded responses, the three llama.cpp cassettes are clean,
and `assert_no_private_paths` fails a recording that still names either.
Host names, UUIDs, process IDs, and timestamps remain.
Conventions for fictional data are on the development wiki page about personal
data in tests.
