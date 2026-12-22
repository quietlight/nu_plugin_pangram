# nu_plugin_pangram

Is this text AI-written? [Pangram](https://docs.pangram.com)'s text detector
as a nushell command:

```nu
open message.txt | pangram check
#  → {verdict: AI, headline: 'AI Generated', confidence: High,
#     ai: 1.0, ai_assisted: 0.0, human: 0.0, humanized: false, words: 79}
$messages | insert pangram {|m| $m.body | pangram check }
```

| column | meaning |
|---|---|
| `verdict` | `AI`, `Mixed`, `Human`, or `Skipped` (under 50 words, nothing sent) |
| `headline` | Pangram's one-line description |
| `confidence` | `High`, `Medium` or `Low`: that of the least certain segment |
| `ai`, `ai_assisted`, `human` | fractions of the text, 0 to 1 |
| `humanized` | some of it looks reworded to evade detection |
| `words` | whitespace-separated words in the input |

A skipped check has the same columns, with nulls. `--raw` returns Pangram's
whole reply, including the per-segment windows.

Pipe in only what the sender wrote. Form labels, quoted replies and signatures
skew the result and are billed. The verdict is about the writing, not the
sender: people also send AI-written text, and `Skipped` says nothing either way.

## A narrow capability

The plugin exists so an agent's nu environment can check text without being
handed `http post`. It can only:

- reach `https://text.external-api.pangram.com/task` (compiled in, no URL
  argument); images, video, files, plagiarism and bulk are not exposed;
- send 50 to 2000 words (at most 64 KiB) per call; longer text is an error,
  not truncated;
- wait about a minute for a result (typically 3 to 5 s).

It never asks for a public dashboard link. Text costs $0.05 per 100 words
(December 2026), so one call is at most about $1. There is no cap across
calls.

The key is read from `~/.config/pangram/api_key`, falling back to
`$env.PANGRAM_API_KEY`. Prefer the file: an agent's script can read `$env`,
and the file can be kept off the agent's readable paths. What is piped in does
leave the machine, to Pangram.

## Install

Needs Rust and nushell 0.117.x. The plugin protocol is locked to nu's minor
version, so the plugin's `nu-plugin`/`nu-protocol` versions must match your nu.

```nu
cargo install --git https://github.com/quietlight/nu_plugin_pangram --locked
plugin add ~/.cargo/bin/nu_plugin_pangram
plugin use pangram
```

From a checkout, `cargo install --path . --locked` does the same. For op, list `pangram` in a profile's `plugins`: op finds `nu_plugin_pangram`
on `PATH` and registers it itself.

## License

MIT. See [LICENSE](LICENSE).
