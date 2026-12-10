#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use registration::PublishedMigration;
    use relai_windows_migration::{
        activate, read_native_inventory, read_stock_inventory, registration, verify_tree,
    };
    use std::{ffi::OsString, path::Path};

    let mut activated = false;

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let admitted = |stock: &OsString| {
        if !Path::new(stock).is_absolute() {
            return Err("stock inventory path must be absolute".to_owned());
        }
        read_stock_inventory(Path::new(stock)).map_err(|e| format!("{e:?}"))
    };
    let result = (|| -> Result<&'static str, String> {
        match args.as_slice() {
            [stock] => {
                let receipt = admitted(stock)?;
                let programs =
                    registration::check_current_user(&receipt).map_err(|e| format!("{e:?}"))?;
                verify_tree(
                    &programs.join(activate::DEFAULT_FOLDER),
                    receipt.ownership(),
                )
                .map_err(|e| format!("{e:?}"))?;
                Ok(match receipt.version() {
                    relai_windows_migration::StockVersion::V1_2_0 => {
                        "RELAI_WINDOWS_STOCK_OWNERSHIP_VERIFIED=version=1.2.0 files=12896 directories=2436"
                    }
                    relai_windows_migration::StockVersion::V1_3_0 => {
                        "RELAI_WINDOWS_STOCK_OWNERSHIP_VERIFIED=version=1.3.0 files=12289 directories=2310"
                    }
                })
            }
            [action, stock, version] if action == "reserve-stage" => {
                let receipt = admitted(stock)?;
                if !version
                    .to_str()
                    .is_some_and(|version| receipt.version().allows_target(version))
                {
                    return Err(
                        "target version is not newer than its verified stock predecessor"
                            .to_owned(),
                    );
                }
                activate::require_desktop_closed().map_err(|e| format!("{e:?}"))?;
                let programs =
                    registration::check_current_user(&receipt).map_err(|e| format!("{e:?}"))?;
                activate::reserve_stage(&programs, receipt.ownership())
                    .map_err(|e| format!("{e:?}"))?;
                Ok("RELAI_WINDOWS_NATIVE_STAGE_RESERVED")
            }
            [action, stock, native, digest, version] if action == "publish-installed" => {
                activate::require_desktop_closed().map_err(|e| format!("{e:?}"))?;
                let receipt = admitted(stock)?;
                let digest = digest
                    .to_str()
                    .ok_or_else(|| "invalid native inventory digest".to_owned())?;
                let version = version
                    .to_str()
                    .ok_or_else(|| "invalid native version".to_owned())?;
                if !Path::new(native).is_absolute() {
                    return Err("native inventory path must be absolute".to_owned());
                }
                let native = read_native_inventory(Path::new(native), digest)
                    .map_err(|e| format!("{e:?}"))?;
                let outcome = registration::publish_staged_and_retire(&receipt, &native, version)
                    .map_err(|e| format!("{e:?}"))?;
                activated = true;
                match outcome {
                    PublishedMigration::StockRemoved => {
                        Ok("RELAI_WINDOWS_NATIVE_ACTIVATED=stock-electron-removed")
                    }
                    PublishedMigration::StockCleanupIncomplete(error) => {
                        Err(format!("Stock file cleanup did not complete: {error:?}"))
                    }
                    PublishedMigration::RegistrationChangedBeforeCleanup => {
                        Err("Native registration could not be confirmed before cleanup.".to_owned())
                    }
                }
            }
            _ => Err("Invalid Windows package migration command.".to_owned()),
        }
    })();
    match result {
        Ok(line) => {
            println!("{line}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) if activated => {
            eprintln!("Native activation committed, but retirement did not complete: {error}");
            std::process::ExitCode::from(4)
        }
        Err(error) => {
            eprintln!("Windows package migration refused: {error}");
            std::process::ExitCode::from(3)
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Windows package migration helper only runs on Windows.");
    std::process::ExitCode::from(2)
}
