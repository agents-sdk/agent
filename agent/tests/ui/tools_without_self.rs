use agent::tools;

struct Fs;

#[tools]
impl Fs {
    /// Make a file system
    fn open(root: String) -> String {
        root
    }
}

fn main() {}
