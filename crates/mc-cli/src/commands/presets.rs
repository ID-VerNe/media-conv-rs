//! Preset listing, inspection, and TOML validation commands.

use crate::args::{flag_value, parse_category, require_arg};
use anyhow::{bail, Context, Result};
use mc_presets::{validate_preset, IssueSeverity, PresetCatalog};
use std::path::Path;

pub fn cmd_presets(args: &[String]) -> Result<()> {
    let catalog = PresetCatalog::builtin();
    let presets: Vec<_> = if let Some(raw_cat) = flag_value(args, "--category") {
        let cat = parse_category(raw_cat)?;
        catalog.list_by_category(cat)
    } else {
        catalog.presets.iter().collect()
    };

    for p in presets {
        println!("{:<20} [{:?}]  {}", p.id, p.category, p.description);
    }
    Ok(())
}

pub fn cmd_preset_show(args: &[String]) -> Result<()> {
    let id = require_arg(args, 0, "<id>")?;
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(id)?;
    println!("{}", serde_json::to_string_pretty(preset)?);
    Ok(())
}

pub fn cmd_preset_validate(args: &[String]) -> Result<()> {
    let file = require_arg(args, 0, "<file.toml>")?;
    let path = Path::new(file);
    let catalog = PresetCatalog::load_toml(path)
        .with_context(|| format!("failed to parse preset catalog TOML: {}", path.display()))?;

    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    for preset in &catalog.presets {
        for issue in validate_preset(preset) {
            let tag = match issue.severity {
                IssueSeverity::Error => {
                    error_count += 1;
                    "ERROR"
                }
                IssueSeverity::Warning => {
                    warning_count += 1;
                    "WARN"
                }
            };
            println!("[{tag}] {} ({}): {}", preset.id, issue.code, issue.message);
        }
    }

    println!(
        "validated {} preset(s): {} error(s), {} warning(s)",
        catalog.presets.len(),
        error_count,
        warning_count
    );
    if error_count > 0 {
        bail!("preset validation failed with {error_count} error(s)");
    }
    Ok(())
}
