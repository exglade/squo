//! `cargo run -p squo-core --example export_schema -- path/to/schema.json`
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let json = serde_json::to_string_pretty(&squo_core::processing_request_schema())? + "\n";
    if let Some(path) = std::env::args_os().nth(1) {
        std::fs::write(path, json)?;
    } else {
        print!("{json}");
    }
    Ok(())
}
