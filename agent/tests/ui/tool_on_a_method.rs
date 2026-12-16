use agent::tool;

struct Fs;

impl Fs {
    /// Read a file
    #[tool]
    async fn read(&self, path: String) -> String {
        path
    }
}

fn main() {}
