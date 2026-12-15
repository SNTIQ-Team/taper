use clap::{Parser, Subcommand};
use std::{
    io::{Read, Write},
    path::PathBuf,
};
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Serve {
        #[arg(long, default_value_t = 8463)]
        port: u16,
    },
    Render {
        #[arg(long)]
        output: PathBuf,
    },
}
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match Cli::parse().command {
        Command::Serve { port } => sntiq_chamfer_export::service::serve(port),
        Command::Render { output } => {
            let mut data = vec![];
            std::io::stdin()
                .take(512 * 1024 + 1)
                .read_to_end(&mut data)?;
            let out = sntiq_chamfer_export::service::post(&data);
            if out.status != 200 {
                return Err(format!("export status {}", out.status).into());
            }
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?;
            file.write_all(&out.bytes)?;
            Ok(())
        }
    }
}
