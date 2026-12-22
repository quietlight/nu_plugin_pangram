//! `nu_plugin_pangram`: is this text AI-written? Pangram's text detector as a
//! nu command.
//!
//! ```nu
//! open message.txt | pangram check
//! ```
//!
//! The plugin is a narrow capability: one endpoint on one host, text only,
//! capped sizes. The rest of Pangram (images, video, files, plagiarism, bulk)
//! is deliberately absent. See `api.rs` for the limits.

use nu_plugin::{EngineInterface, EvaluatedCall, Plugin, SimplePluginCommand};
use nu_protocol::{Category, Example, LabeledError, Signature, Type, Value, record};

mod api;

pub struct PangramPlugin;

impl Plugin for PangramPlugin {
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }

    fn commands(&self) -> Vec<Box<dyn nu_plugin::PluginCommand<Plugin = Self>>> {
        vec![Box::new(Pangram), Box::new(Check)]
    }
}

fn category() -> Category {
    Category::Custom("pangram".into())
}

// ── pangram ─────────────────────────────────────────────────────────────────

pub struct Pangram;

impl SimplePluginCommand for Pangram {
    type Plugin = PangramPlugin;

    fn name(&self) -> &str {
        "pangram"
    }

    fn description(&self) -> &str {
        "Check whether text was written by AI, using the Pangram detection service."
    }

    fn extra_description(&self) -> &str {
        r#"Pangram (https://www.pangram.com) is a paid service that estimates whether text
was written by a person or by an AI such as ChatGPT. This plugin sends it text
and returns the verdict. There is one command:

  "some text" | pangram check

Run `help pangram check` for what the result means, costs and limits.

Setup: put a Pangram API key in the file ~/.config/pangram/api_key. If there is
no file, $env.PANGRAM_API_KEY is used.

Privacy: the text you pipe in is sent to Pangram's servers. Nothing else is,
and no public result page is created."#
    }

    fn signature(&self) -> Signature {
        Signature::build(self.name()).category(category())
    }

    fn run(
        &self,
        _plugin: &PangramPlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        Ok(Value::string(engine.get_help()?, call.head))
    }
}

/// The record shown in `help pangram check`.
fn sample() -> Value {
    Value::test_record(record! {
        "verdict" => Value::test_string("AI"),
        "headline" => Value::test_string("AI Generated"),
        "confidence" => Value::test_string("High"),
        "ai" => Value::test_float(1.0),
        "ai_assisted" => Value::test_float(0.0),
        "human" => Value::test_float(0.0),
        "humanized" => Value::test_bool(false),
        "words" => Value::test_int(79),
    })
}

// ── pangram check ───────────────────────────────────────────────────────────

pub struct Check;

impl SimplePluginCommand for Check {
    type Plugin = PangramPlugin;

    fn name(&self) -> &str {
        "pangram check"
    }

    fn description(&self) -> &str {
        "Check whether piped-in text (50 to 2000 words) was written by AI. Returns a record; `verdict` is AI, Mixed, Human or Skipped (too short)."
    }

    fn extra_description(&self) -> &str {
        r#"Pipe in a string. It is sent to Pangram (https://www.pangram.com), a paid
AI-text detector, and the answer comes back in about 3 to 5 seconds.

RESULT: a record with these columns
  verdict      AI       written by AI
               Mixed    part AI or AI-assisted, part human
               Human    written by a person
               Skipped  under 50 words, so not checked: author unknown
  headline     the verdict in Pangram's own words
  confidence   High, Medium or Low. Pangram judges long text in segments; this
               is its LEAST certain segment, so Low can sit beside a clear
               verdict. Use --raw to see each segment
  ai           share of the text that is AI-written, 0.0 to 1.0
  ai_assisted  share written by a person with AI help, 0.0 to 1.0
  human        share written by a person, 0.0 to 1.0
  humanized    true if part of it seems reworded to hide that AI wrote it
  words        number of words you piped in
When the verdict is Skipped, the columns from confidence to humanized are empty.

READING IT WELL
  - The verdict is about the writing, not the sender. Real people use AI to
    polish or translate messages, so AI does not mean spam or a bot.
  - Detectors make mistakes. Treat the verdict as one signal among several.
  - Check only the words the person wrote. Remove form labels, quoted replies
    and signatures first: they distort the result, and you pay for them.

COST AND LIMITS
  - About US$0.05 per 100 words (December 2026). Assume every call is charged,
    so do not check the same text twice. Skipped text is free.
  - Over 2000 words (or 64 KiB) is an error and is not sent. To check the start:
      $text | split row -r '\s+' | first 500 | str join ' ' | pangram check
  - Text only: no images, files or web addresses.

ERRORS
  401  the API key is wrong          402  the Pangram account is out of credit
  429  too many requests, wait and try again"#
    }

    fn signature(&self) -> Signature {
        Signature::build(self.name())
            .input_output_type(Type::String, Type::record())
            .switch(
                "raw",
                "Return Pangram's full reply instead, including `windows`: the label and confidence of each segment.",
                None,
            )
            .category(category())
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![
            Example {
                example: "open message.txt | pangram check",
                description: "Check a message saved in a file",
                result: Some(sample()),
            },
            Example {
                example: "(open message.txt | pangram check).verdict == 'AI'",
                description: "Get a plain true or false",
                result: None,
            },
            Example {
                example: "$messages | insert check {|row| $row.body | pangram check }",
                description: "Check the `body` column of every row in a table",
                result: None,
            },
            Example {
                example: "open message.txt | pangram check --raw | get windows | select label confidence word_count",
                description: "See which parts of a long text look AI-written",
                result: None,
            },
        ]
    }

    fn run(
        &self,
        _plugin: &PangramPlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        input: &Value,
    ) -> Result<Value, LabeledError> {
        let span = call.head;
        let text = input.as_str().map_err(|_| {
            api::err(
                format!("cannot check a {}, only a string", input.get_type()),
                span,
            )
            .with_help("e.g. open message.txt | pangram check")
        })?;
        let words = api::count_words(text);
        if words < api::MIN_WORDS {
            return Ok(api::skipped(words, span));
        }
        api::check_size(text, words, span)?;
        let key = api::api_key(engine.get_env_var(api::KEY_ENV)?, span)?;
        let task = api::detect(&key, text, || engine.signals().interrupted(), span)?;
        if call.has_flag("raw")? {
            Ok(api::from_json(&task, span))
        } else {
            api::summary(&task, words, span)
        }
    }
}
