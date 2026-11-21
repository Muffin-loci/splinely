//! Opt-in loading of compiled Splinely plugins through a stable C ABI
//! (`include/splinely_plugin.h`, version 1).
//!
//! Security model, in order:
//! 1. **Never automatic.** Nothing in Splinely loads a native plugin on its own:
//!    not a project file, not a plugin folder, not the editor. Only an explicit
//!    `splinely-cli native-plugin run` (or a host calling [`load`]) does.
//! 2. **Consent and pinning before any code runs.** Loading a shared library
//!    already executes its constructors, so the SHA-256 of the exact bytes is
//!    checked against a pin the user recorded (`native-plugin trust`, which
//!    requires typing the hash) *before* `dlopen`.
//! 3. **No swap after the check.** The verified bytes are copied into a fresh
//!    private directory and that copy is loaded, so replacing the original file
//!    between check and load has no effect.
//! 4. **Version handshake.** Only the `splinely_plugin_v1` symbol is looked up;
//!    `abi_version` and `struct_size` must match before `run` is called.
//! 5. **Validated output.** The plugin writes into a host-owned buffer capped at
//!    8 MiB; the result must load as a strict, quota-checked project.
//!
//! This is *not* a sandbox: an approved plugin runs with the full rights of the
//! process (files, network, memory). Pinning only guarantees that the code you
//! approved is the code that runs.
use serde::{Deserialize, Serialize};
use splinely_document::Project;
use std::ffi::{c_char, c_void};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const ABI_VERSION: u32 = 1;
pub const ENTRY_SYMBOL: &str = "splinely_plugin_v1";
pub const MAX_LIBRARY_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 128;
const MAX_VERSION: usize = 32;
const MAX_COMMANDS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub code: &'static str,
    pub message: String,
}
impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for PluginError {}
fn err(code: &'static str, message: impl Into<String>) -> PluginError {
    PluginError {
        code,
        message: message.into(),
    }
}
type Result<T> = std::result::Result<T, PluginError>;

type WriteFn = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32;
type RunFn = unsafe extern "C" fn(*const u8, usize, *const c_char, WriteFn, *mut c_void) -> i32;

/// Mirror of `SplinelyPluginInfo` (C layout).
#[repr(C)]
struct RawInfo {
    abi_version: u32,
    struct_size: u32,
    id: *const c_char,
    name: *const c_char,
    version: *const c_char,
    commands: *const c_char,
    run: Option<RunFn>,
}

/// What can be said about a library file without loading it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    /// `elf`, `mach-o`, `pe` or `unknown` (magic bytes only).
    pub format: &'static str,
    pub trusted: bool,
}

fn read_library(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)
        .map_err(|e| err("read_error", format!("{}: {e}", path.display())))?;
    let mut bytes = vec![];
    file.take(MAX_LIBRARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| err("read_error", format!("{}: {e}", path.display())))?;
    if bytes.len() as u64 > MAX_LIBRARY_BYTES {
        return Err(err("too_large", "native plugin exceeds 64 MiB"));
    }
    Ok(bytes)
}

fn format_of(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x7f, b'E', b'L', b'F', ..] => "elf",
        [0xcf, 0xfa, 0xed, 0xfe, ..]
        | [0xfe, 0xed, 0xfa, 0xcf, ..]
        | [0xca, 0xfe, 0xba, 0xbe, ..] => "mach-o",
        [b'M', b'Z', ..] => "pe",
        _ => "unknown",
    }
}

/// Hash and identify a library file. Does not load or execute it.
pub fn inspect(path: &Path, store: &TrustStore) -> Result<Inspection> {
    let bytes = read_library(path)?;
    let sha256 = splinely_document::plugin::sha256_hex(&bytes);
    Ok(Inspection {
        path: path.display().to_string(),
        bytes: bytes.len() as u64,
        trusted: store.contains(&sha256),
        format: format_of(&bytes),
        sha256,
    })
}

/// A pinned, user-approved plugin hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustEntry {
    /// `sha256:<64 hex>` of the exact library bytes.
    pub sha256: String,
    /// Where the file was when it was approved (informational only).
    pub path: String,
    /// Unix seconds of the approval.
    pub approved_at: u64,
}

/// The user's pins, `<config>/splinely/native-plugins.json`. Only `trust`
/// writes it; a missing file means nothing is trusted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustStore {
    pub version: u32,
    pub plugins: Vec<TrustEntry>,
}
impl TrustStore {
    pub fn default_path() -> Option<PathBuf> {
        splinely_document::platform_dirs::base_dir(splinely_document::platform_dirs::Kind::Config)
            .map(|d| d.join("splinely").join("native-plugins.json"))
    }
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                version: 1,
                plugins: vec![],
            }),
            Err(e) => Err(err("read_error", format!("{}: {e}", path.display()))),
            Ok(bytes) if bytes.len() > 1024 * 1024 => {
                Err(err("too_large", "trust store exceeds 1 MiB"))
            }
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| err("invalid_trust_store", format!("{}: {e}", path.display()))),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| err("write_error", "trust store has no parent"))?;
        std::fs::create_dir_all(dir).map_err(|e| err("write_error", e.to_string()))?;
        let text =
            serde_json::to_string_pretty(self).map_err(|e| err("write_error", e.to_string()))?;
        let mut temp =
            tempfile::NamedTempFile::new_in(dir).map_err(|e| err("write_error", e.to_string()))?;
        temp.write_all(text.as_bytes())
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|e| err("write_error", e.to_string()))?;
        temp.persist(path)
            .map_err(|e| err("write_error", e.to_string()))?;
        Ok(())
    }
    pub fn contains(&self, sha256: &str) -> bool {
        self.plugins.iter().any(|p| p.sha256 == sha256)
    }
    /// Pin a library. `typed_sha256` must be the hash the user read from
    /// `inspect` and typed back: approving "whatever this file is" is refused.
    pub fn trust(&mut self, path: &Path, typed_sha256: &str) -> Result<Inspection> {
        let mut info = inspect(path, self)?;
        let typed = normalize_hash(typed_sha256)?;
        if typed != info.sha256 {
            return Err(err(
                "hash_mismatch",
                format!("the file's hash is {}, not {typed}", info.sha256),
            ));
        }
        if !self.contains(&info.sha256) {
            self.plugins.push(TrustEntry {
                sha256: info.sha256.clone(),
                path: info.path.clone(),
                approved_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            });
        }
        self.version = 1;
        info.trusted = true;
        Ok(info)
    }
    pub fn revoke(&mut self, sha256: &str) -> Result<bool> {
        let hash = normalize_hash(sha256)?;
        let before = self.plugins.len();
        self.plugins.retain(|p| p.sha256 != hash);
        Ok(self.plugins.len() != before)
    }
}

/// Accept `sha256:<hex>` or bare hex, lowercase it, check the length.
pub fn normalize_hash(text: &str) -> Result<String> {
    let hex = text
        .strip_prefix("sha256:")
        .unwrap_or(text)
        .to_ascii_lowercase();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(format!("sha256:{hex}"))
    } else {
        Err(err("invalid_hash", "expected sha256:<64 hex digits>"))
    }
}

/// A loaded, handshaken plugin. Dropping it unloads the library and removes
/// the private copy.
pub struct LoadedPlugin {
    // Field order matters: the library is unloaded before its copy is deleted.
    library: libloading::Library,
    info: *const RawInfo,
    pub id: String,
    pub name: String,
    pub version: String,
    pub commands: Vec<String>,
    pub sha256: String,
    _dir: tempfile::TempDir,
}

/// Read a NUL-terminated string of at most `max` bytes.
///
/// # Safety
/// `ptr` must point to readable memory up to its NUL or `max + 1` bytes.
unsafe fn bounded_str(ptr: *const c_char, max: usize, what: &str) -> Result<String> {
    if ptr.is_null() {
        return Err(err("bad_handshake", format!("plugin {what} is null")));
    }
    let mut bytes = vec![];
    for i in 0..=max {
        let b = *ptr.add(i) as u8;
        if b == 0 {
            return String::from_utf8(bytes)
                .map_err(|_| err("bad_handshake", format!("plugin {what} is not UTF-8")));
        }
        bytes.push(b);
    }
    Err(err(
        "bad_handshake",
        format!("plugin {what} longer than {max} bytes"),
    ))
}

/// Load a pinned plugin. `store` must contain the hash of the file's current
/// bytes; otherwise nothing is loaded.
pub fn load(path: &Path, store: &TrustStore) -> Result<LoadedPlugin> {
    let bytes = read_library(path)?;
    let sha256 = splinely_document::plugin::sha256_hex(&bytes);
    if !store.contains(&sha256) {
        return Err(err(
            "not_trusted",
            format!("{} ({sha256}) is not pinned; review it, then run `splinely-cli native-plugin trust FILE --sha256 HASH`", path.display()),
        ));
    }
    let dir = tempfile::Builder::new()
        .prefix("splinely-native-")
        .tempdir()
        .map_err(|e| err("write_error", e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|e| err("write_error", e.to_string()))?;
    }
    let name = if cfg!(windows) {
        "plugin.dll"
    } else if cfg!(target_os = "macos") {
        "plugin.dylib"
    } else {
        "plugin.so"
    };
    let copy = dir.path().join(name);
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o700);
        }
        let mut file = options
            .open(&copy)
            .map_err(|e| err("write_error", e.to_string()))?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| err("write_error", e.to_string()))?;
    }
    // SAFETY: loading runs the library's constructors. The user pinned exactly
    // these bytes (checked above) and the copy is private; this is the
    // documented trust boundary, not a sandbox.
    let library =
        unsafe { libloading::Library::new(&copy) }.map_err(|e| err("load_error", e.to_string()))?;
    // SAFETY: the symbol type is fixed by the v1 ABI header.
    let entry: libloading::Symbol<unsafe extern "C" fn() -> *const RawInfo> =
        unsafe { library.get(format!("{ENTRY_SYMBOL}\0").as_bytes()) }.map_err(|_| {
            err(
                "bad_handshake",
                format!("library does not export {ENTRY_SYMBOL}"),
            )
        })?;
    // SAFETY: calling the approved entry point.
    let info = unsafe { entry() };
    if info.is_null() {
        return Err(err("bad_handshake", "plugin returned no info"));
    }
    // SAFETY: the pointer comes from the plugin and is read only after a
    // non-null check; abi/size are validated before any further field is used.
    let raw = unsafe { &*info };
    if raw.abi_version != ABI_VERSION {
        return Err(err(
            "abi_mismatch",
            format!(
                "plugin speaks ABI {}, host speaks {ABI_VERSION}",
                raw.abi_version
            ),
        ));
    }
    if (raw.struct_size as usize) < std::mem::size_of::<RawInfo>() {
        return Err(err("abi_mismatch", "plugin info struct is too small"));
    }
    if raw.run.is_none() {
        return Err(err("bad_handshake", "plugin has no run function"));
    }
    // SAFETY: strings are read with explicit bounds.
    let (id, name, version, commands) = unsafe {
        (
            bounded_str(raw.id, MAX_ID, "id")?,
            bounded_str(raw.name, MAX_NAME, "name")?,
            bounded_str(raw.version, MAX_VERSION, "version")?,
            bounded_str(raw.commands, MAX_COMMANDS, "commands")?,
        )
    };
    let id_ok = id
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !id_ok {
        return Err(err("bad_handshake", "plugin id must be a Splinely ID"));
    }
    let commands = commands
        .split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .collect();
    Ok(LoadedPlugin {
        library,
        info,
        id,
        name,
        version,
        commands,
        sha256,
        _dir: dir,
    })
}

struct Sink {
    bytes: Vec<u8>,
    overflow: bool,
}
unsafe extern "C" fn write_sink(context: *mut c_void, bytes: *const u8, length: usize) -> i32 {
    // SAFETY: `context` is the `Sink` passed to `run` below, alive for the call.
    let sink = unsafe { &mut *(context as *mut Sink) };
    if sink.overflow || length > MAX_OUTPUT_BYTES - sink.bytes.len() {
        sink.overflow = true;
        return 1;
    }
    if length > 0 {
        if bytes.is_null() {
            sink.overflow = true;
            return 1;
        }
        // SAFETY: the plugin promises `length` readable bytes at `bytes`.
        sink.bytes
            .extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, length) });
    }
    0
}

impl LoadedPlugin {
    /// Run one of the plugin's commands on a project; the result is strictly
    /// loaded and validated (quotas included) before it is returned.
    pub fn run(&self, project: &Project, command: &str) -> Result<Project> {
        if !self.commands.iter().any(|c| c == command) {
            return Err(err(
                "unknown_command",
                format!(
                    "plugin {} has no command {command} (has: {})",
                    self.id,
                    self.commands.join(", ")
                ),
            ));
        }
        let input = project
            .to_json()
            .map_err(|e| err("serialization_error", e.to_string()))?;
        let command_c = std::ffi::CString::new(command)
            .map_err(|_| err("unknown_command", "command contains NUL"))?;
        let mut sink = Sink {
            bytes: vec![],
            overflow: false,
        };
        // SAFETY: handshake validated `info` and `run`; the library is alive
        // (owned by self); the sink outlives the call.
        let code = unsafe {
            let _keep = &self.library;
            let run = (*self.info).run.expect("checked at load");
            run(
                input.as_ptr(),
                input.len(),
                command_c.as_ptr(),
                write_sink,
                &mut sink as *mut Sink as *mut c_void,
            )
        };
        if sink.overflow {
            return Err(err("output_too_large", "plugin output exceeds 8 MiB"));
        }
        if code != 0 {
            return Err(err(
                "plugin_failed",
                format!("plugin {} returned error code {code}", self.id),
            ));
        }
        let text = String::from_utf8(sink.bytes)
            .map_err(|_| err("invalid_output", "plugin output is not UTF-8"))?;
        Project::from_json(&text)
            .map_err(|e| err("invalid_output", format!("plugin output rejected: {e}")))
    }
}
