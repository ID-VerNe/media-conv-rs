//! Optional plugin management command (`plugins list|path|install|remove`).

use crate::args::{flag_value, require_arg};
use anyhow::{bail, Result};
use mc_plugins::{PluginManager, PluginSource};
use std::collections::BTreeMap;
use std::path::Path;

pub async fn cmd_plugins(args: &[String]) -> Result<()> {
    let mgr = PluginManager::default_manager();
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let statuses = mgr.list_statuses(&BTreeMap::new());
            println!("plugins dir: {}", mgr.plugins_dir().display());
            for st in statuses {
                let src = match st.source {
                    PluginSource::CustomPath => "custom",
                    PluginSource::PluginDataDir => "installed",
                    PluginSource::ExePluginsDir => "bundled",
                    PluginSource::SystemPath => "PATH",
                    PluginSource::Missing => "missing",
                };
                let loc = st
                    .resolved_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "-".to_string());
                println!(
                    "{:<16} [{:?}] {:<9} {} ({})",
                    st.spec.id, st.spec.tier, src, loc, st.spec.fallback_note
                );
            }
        }
        "path" => {
            println!("{}", mgr.plugins_dir().display());
        }
        "install" => {
            let id = require_arg(args, 1, "<plugin_id>")?;
            let expected_sha = flag_value(args, "--sha256");
            let rec = if let Some(from) = flag_value(args, "--from") {
                mgr.install_from_local_file(id, Path::new(from), expected_sha)
                    .await?
            } else if let Some(url) = flag_value(args, "--url") {
                mgr.install_from_url(id, url, expected_sha).await?
            } else {
                bail!("provide either --from <file_or_zip> or --url <download_url>");
            };
            println!(
                "installed {} -> {} (sha256={})",
                rec.id,
                rec.binary_path.display(),
                rec.sha256
            );
        }
        "remove" | "uninstall" => {
            let id = require_arg(args, 1, "<plugin_id>")?;
            if mgr.remove(id)? {
                println!("removed plugin `{id}`");
            } else {
                println!("plugin `{id}` is not installed in plugins dir");
            }
        }
        other => bail!("unknown plugins subcommand `{other}` (use list|path|install|remove)"),
    }
    Ok(())
}
