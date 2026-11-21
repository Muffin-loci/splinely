//! `native-plugin`: compiled plugins (C ABI v1) behind explicit consent.
//! Nothing here runs automatically; see `splinely_native_plugin` for the model.
use crate::{failure, load, save_project, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use splinely_native_plugin::{inspect, load as load_plugin, PluginError, TrustStore};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum NativePluginCommand {
    /// Hash and identify a library WITHOUT loading it (review this first).
    Inspect {
        library: String,
        #[arg(long)]
        store: Option<String>,
    },
    /// Pin a library's SHA-256 after review. You must type the hash from `inspect`.
    Trust {
        library: String,
        #[arg(long)]
        sha256: String,
        /// Required: acknowledges that the plugin runs native code with your rights (no sandbox).
        #[arg(long = "i-understand-native-code")]
        understood: bool,
        #[arg(long)]
        store: Option<String>,
    },
    /// Remove a pin.
    Revoke {
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        store: Option<String>,
    },
    /// List pinned hashes.
    List {
        #[arg(long)]
        store: Option<String>,
    },
    /// Load a pinned library and run one command on a project; the result is validated before saving.
    Run {
        library: String,
        #[arg(long)]
        command: String,
        #[arg(long)]
        input: String,
        #[arg(long)]
        output: String,
        /// Required on every run: native code is never loaded implicitly.
        #[arg(long)]
        allow_native_code: bool,
        #[arg(long)]
        store: Option<String>,
    },
}

fn plugin_failure(e: PluginError) -> crate::Failure {
    failure(e.code, e.message)
}

fn store_path(store: Option<String>) -> Result<PathBuf> {
    store
        .map(PathBuf::from)
        .or_else(TrustStore::default_path)
        .ok_or_else(|| {
            failure(
                "no_config_dir",
                "No configuration directory; pass --store PATH",
            )
        })
}

pub fn run(command: NativePluginCommand) -> Result<Value> {
    match command {
        NativePluginCommand::Inspect { library, store } => {
            let store = TrustStore::load(&store_path(store)?).map_err(plugin_failure)?;
            let info = inspect(Path::new(&library), &store).map_err(plugin_failure)?;
            Ok(json!({"ok":true,"library":info,"loaded":false,
                "note":"Not loaded. A native plugin runs with your full rights; pin it only after reviewing its source and build."}))
        }
        NativePluginCommand::Trust {
            library,
            sha256,
            understood,
            store,
        } => {
            if !understood {
                return Err(failure("consent_required", "Pinning a native plugin needs --i-understand-native-code")
                    .hint("Native plugins are not sandboxed: they can read and change your files and use the network."));
            }
            let path = store_path(store)?;
            let mut trust = TrustStore::load(&path).map_err(plugin_failure)?;
            let info = trust
                .trust(Path::new(&library), &sha256)
                .map_err(plugin_failure)?;
            trust.save(&path).map_err(plugin_failure)?;
            Ok(json!({"ok":true,"pinned":info,"store":path}))
        }
        NativePluginCommand::Revoke { sha256, store } => {
            let path = store_path(store)?;
            let mut trust = TrustStore::load(&path).map_err(plugin_failure)?;
            let removed = trust.revoke(&sha256).map_err(plugin_failure)?;
            trust.save(&path).map_err(plugin_failure)?;
            Ok(json!({"ok":true,"removed":removed}))
        }
        NativePluginCommand::List { store } => {
            let path = store_path(store)?;
            let trust = TrustStore::load(&path).map_err(plugin_failure)?;
            Ok(json!({"ok":true,"store":path,"plugins":trust.plugins}))
        }
        NativePluginCommand::Run {
            library,
            command,
            input,
            output,
            allow_native_code,
            store,
        } => {
            if !allow_native_code {
                return Err(failure(
                    "consent_required",
                    "Running a native plugin needs --allow-native-code on every run",
                ));
            }
            let trust = TrustStore::load(&store_path(store)?).map_err(plugin_failure)?;
            let project = load(&input)?;
            let plugin = load_plugin(Path::new(&library), &trust).map_err(plugin_failure)?;
            let result = plugin.run(&project, &command).map_err(plugin_failure)?;
            let saved = save_project(&result, &output)?;
            Ok(
                json!({"ok":true,"plugin":{"id":plugin.id,"name":plugin.name,"version":plugin.version,"sha256":plugin.sha256},"saved":saved}),
            )
        }
    }
}
