use agent::Schema;

#[derive(Schema)]
enum Shape {
    Circle { radius: f64 },
    Square(f64),
}

fn main() {}
