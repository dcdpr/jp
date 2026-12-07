# Ollama keep_alive with a unit is parsed as its default

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=llm
- **Label**: llm-provider=ollama
- **Label**: package=jp_llm
- **Label**: type=bug

`assistant.model.parameters.keep_alive = "24h"` keeps the model loaded for 5
hours, not 24.

`create_request` (`crates/jp_llm/src/provider/ollama.rs:351`) takes the unit
from the last character, then collects the number with
`take_while(char::is_ascii_alphanumeric)`, which also takes the unit letter.
`"24h".parse::<u64>()` fails and `unwrap_or(5)` replaces it, so every value with
a unit becomes 5 of that unit.
A bare number (`"1440"`) works and is read as minutes.

Ollama itself accepts Go duration strings (`"24h"`, `"30m"`), a number of
seconds, `0` to unload, and a negative value to keep the model loaded
indefinitely.
None of the last three can be expressed today.

- [ ] Failing test: `"24h"` produces a 24-hour keep-alive
- [ ] Parse digits with `is_ascii_digit`, and reject a value that does not parse
      instead of falling back to 5
- [ ] Decide whether to forward the string to Ollama unchanged instead of
      re-encoding it

Related: T-0px2158 covers which `parameters.other` keys reach providers at all.
