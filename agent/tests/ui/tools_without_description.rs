use agent::tools;

struct Fs;

#[tools]
impl Fs {
    /// Read a file
    async fn read(&self, path: String) -> String {
        path
    }

    async fn write(&self, path: String, content: String) -> usize {
        path.len() + content.len()
    }
}

fn main() {}
