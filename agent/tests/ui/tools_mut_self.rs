use agent::tools;

struct Counter(u64);

#[tools]
impl Counter {
    /// Count one more
    fn bump(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
}

fn main() {}
