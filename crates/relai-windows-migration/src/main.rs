#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use relai_windows_migration::{read_stock_inventory, verify_tree};
    use std::path::PathBuf;

    let mut arguments = std::env::args_os().skip(1);
    let Some(inventory_path) = arguments.next().map(PathBuf::from) else {
        eprintln!("Usage: relai-windows-migration <verified-stock-inventory-json>");
        return std::process::ExitCode::from(2);
    };
    if arguments.next().is_some() || !inventory_path.is_absolute() {
        eprintln!("An absolute verified inventory file path is required.");
        return std::process::ExitCode::from(2);
    }
    let stock = match relai_windows_migration::registration::check_current_user() {
        Ok(programs) => programs.join(relai_windows_migration::activate::DEFAULT_FOLDER),
        Err(error) => {
            eprintln!("The stock registration was not admitted for migration: {error:?}");
            return std::process::ExitCode::from(3);
        }
    };
    match read_stock_inventory(&inventory_path)
        .and_then(|inventory| verify_tree(&stock, &inventory))
    {
        Ok(()) => {
            println!(
                "RELAI_WINDOWS_STOCK_OWNERSHIP_VERIFIED=version=1.2.0 files=12896 directories=2436"
            );
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("The stock installation was not admitted for migration: {error:?}");
            std::process::ExitCode::from(3)
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The stock Windows ownership check only runs on Windows.");
    std::process::ExitCode::from(2)
}
