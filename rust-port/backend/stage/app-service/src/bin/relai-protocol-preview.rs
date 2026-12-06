use std::io::{self, BufRead, Write};
fn main() -> io::Result<()> {
    let input = io::stdin().lock();
    let mut output = io::stdout().lock();
    for line in input.lines() {
        let value = match serde_json::from_str(&line?) {
            Ok(message) => relai_rust::protocol::verdict(&message),
            Err(_) => serde_json::json!({"parseError": true}),
        };
        writeln!(output, "{value}")?;
        output.flush()?;
    }
    Ok(())
}
