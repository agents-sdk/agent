use agent::tool;
use serde::Deserialize;

#[derive(Deserialize)]
struct Point {
    x: f64,
    y: f64,
}

/// Distance from the origin
#[tool]
fn distance(point: Point) -> f64 {
    point.x.hypot(point.y)
}

fn main() {}
