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
use nu_protocol::{Category, Example, LabeledError, Signature, Type, Value};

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
        "Detect AI-written text (Pangram text API)."
    }

    fn extra_description(&self) -> &str {
        "One command: `pangram check`. The plugin talks only to \
         text.external-api.pangram.com and sends text only. What is piped in leaves \
         the machine. The key is read from ~/.config/pangram/api_key, else \
         $env.PANGRAM_API_KEY."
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

// ── pangram check ───────────────────────────────────────────────────────────

pub struct Check;

impl SimplePluginCommand for Check {
    type Plugin = PangramPlugin;

    fn name(&self) -> &str {
        "pangram check"
    }

    fn description(&self) -> &str {
        "Is piped-in text AI-written? {verdict: AI|Mixed|Human|Skipped, headline, confidence, ai, ai_assisted, human, humanized, words}."
    }

    fn extra_description(&self) -> &str {
        "Pipe in only the words the sender wrote: strip form labels, quoted replies \
         and signatures first, since they skew the result and are billed ($0.05 per \
         100 words). Under 50 words nothing is sent and the verdict is Skipped, which \
         says nothing about the author. Over 2000 words is an error. \
         ai, ai_assisted and human are fractions of the text (0-1); confidence \
         (High, Medium, Low) is that of the least certain segment; humanized means \
         some of it looks reworded to evade detection. The verdict is about the \
         writing, not the sender: people also send AI-written text."
    }

    fn signature(&self) -> Signature {
        Signature::build(self.name())
            .input_output_type(Type::String, Type::record())
            .switch(
                "raw",
                "Return Pangram's whole reply, with per-segment windows (Skipped is unchanged).",
                None,
            )
            .category(category())
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![
            Example {
                example: "open message.txt | pangram check",
                description: "Check one message",
                result: None,
            },
            Example {
                example: "$messages | insert pangram {|m| $m.body | pangram check }",
                description: "Check the body of each row in a table",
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
