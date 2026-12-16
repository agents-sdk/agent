use agent::Schema;

#[derive(Schema)]
struct Inner {
    a: String,
}

#[derive(Schema)]
struct Outer {
    #[serde(flatten)]
    inner: Inner,
}

fn main() {}
