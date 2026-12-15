#[path = "../acquire/mod.rs"]
mod acquire;
fn main() -> anyhow::Result<()> {
    acquire::run()
}
