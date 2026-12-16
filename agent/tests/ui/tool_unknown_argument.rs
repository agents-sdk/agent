use agent::tool;

/// Echo a value
#[tool(title = "Echo")]
fn echo(value: String) -> String {
    value
}

fn main() {}
