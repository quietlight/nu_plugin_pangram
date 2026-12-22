use nu_plugin::{MsgPackSerializer, serve_plugin};
use nu_plugin_pangram::PangramPlugin;

fn main() {
    serve_plugin(&PangramPlugin, MsgPackSerializer);
}
