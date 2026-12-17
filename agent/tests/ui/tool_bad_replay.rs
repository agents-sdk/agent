use agent::tool;

/// Echo a value
#[tool(replay = "sometimes")]
fn echo(value: String) -> String {
    value
}

fn main() {}
