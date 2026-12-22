//! The `rendrix-app/1` application bundle and the loaders for it.
//!
//! A bundle is JSON: the HTML document, compiled ES modules and static assets. It can be a file
//! (`.rdxapp`), appended to a copy of the runtime executable (packaged app), or reconstructed from a
//! plain project directory (`index.html` + `.js` files) for development without a build step.

use rendrix_core::AssetProvider;
use rendrix_js::Permissions;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "rendrix-app/1";
/// Trailer magic for bundles appended to an executable: `[json][u64 LE length][RENDRAPP]`.
pub const MAGIC: &[u8; 8] = b"RENDRAPP";
/// File name of the bundle inside a mobile package (APK asset / .app resource).
pub const BUNDLE_FILE: &str = "app.rdxapp";
const MAX_BUNDLE: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Asset {
    Text { text: String },
    Binary { base64: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PermissionConfig {
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub network_allowlist: Vec<String>,
    #[serde(default)]
    pub network_server: bool,
    #[serde(default)]
    pub fs_read: Vec<String>,
    #[serde(default)]
    pub fs_write: Vec<String>,
    #[serde(default)]
    pub notifications: bool,
    #[serde(default)]
    pub shortcuts: bool,
    #[serde(default)]
    pub tray: bool,
    #[serde(default)]
    pub env_read: Vec<String>,
    #[serde(default)]
    pub env_write: Vec<String>,
    #[serde(default)]
    pub process: bool,
    #[serde(default)]
    pub process_allowlist: Vec<String>,
    #[serde(default)]
    pub keychain: bool,
    #[serde(default)]
    pub screen_capture: bool,
    #[serde(default)]
    pub media_capture: bool,
    #[serde(default)]
    pub background_service: bool,
    #[serde(default)]
    pub db: bool,
    #[serde(default)]
    pub max_execution_ms: Option<u64>,
    #[serde(default)]
    pub max_memory_mb: Option<usize>,
    #[serde(default)]
    pub csp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppBundle {
    pub format: String,
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    /// The document served to the engine (`index.html`).
    pub html: String,
    /// ES modules (and classic scripts) by normalised path, e.g. `main.js`, `lib/util.js`.
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    /// Bundler-emitted source maps by module path (D1). Old bundles simply omit this;
    /// old runtimes ignore it (serde default). Never required for execution.
    #[serde(default, rename = "sourceMaps", alias = "source_maps")]
    pub source_maps: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub assets: BTreeMap<String, Asset>,
    #[serde(default)]
    pub permissions: PermissionConfig,
    #[serde(default)]
    pub rendering: crate::rendering::RenderingConfig,
}

fn default_width() -> u32 {
    960
}
fn default_height() -> u32 {
    640
}

impl AppBundle {
    pub fn from_json(text: &str) -> Result<AppBundle, String> {
        let b: AppBundle = serde_json::from_str(text).map_err(|e| format!("invalid app bundle: {e}"))?;
        if b.format != FORMAT {
            return Err(format!("unsupported bundle format '{}' (this runtime reads '{FORMAT}')", b.format));
        }
        Ok(b)
    }

    pub fn permissions(&self) -> Permissions {
        Permissions {
            network: self.permissions.network,
            network_allowlist: self.permissions.network_allowlist.clone(),
            network_server: self.permissions.network_server,
            fs_read: self.permissions.fs_read.iter().map(PathBuf::from).collect(),
            fs_write: self.permissions.fs_write.iter().map(PathBuf::from).collect(),
            notifications: self.permissions.notifications,
            shortcuts: self.permissions.shortcuts,
            tray: self.permissions.tray,
            env_read: self.permissions.env_read.clone(),
            env_write: self.permissions.env_write.clone(),
            process: self.permissions.process,
            process_allowlist: self.permissions.process_allowlist.clone(),
            keychain: self.permissions.keychain,
            screen_capture: self.permissions.screen_capture,
            media_capture: self.permissions.media_capture,
            background_service: self.permissions.background_service,
            db: self.permissions.db,
            max_execution_ms: self.permissions.max_execution_ms,
            max_memory_mb: self.permissions.max_memory_mb,
            csp: self.permissions.csp.clone(),
        }
    }

    pub fn window_title(&self) -> String {
        if self.title.is_empty() {
            self.name.clone()
        } else {
            self.title.clone()
        }
    }

    pub fn asset_provider(&self) -> Box<dyn AssetProvider> {
        let mut map = std::collections::HashMap::new();
        for (k, v) in &self.assets {
            let bytes = match v {
                Asset::Text { text } => text.clone().into_bytes(),
                Asset::Binary { base64 } => rendrix_js::host::base64_decode(base64).unwrap_or_default(),
            };
            map.insert(k.clone(), bytes);
        }
        Box::new(rendrix_core::MapAssets(map))
    }

    /// Build a bundle from a project directory.
    ///
    /// Plain JS-only directories (relative `.js`/`.mjs` imports and built-in modules only) load
    /// directly in Rust with zero subprocess overhead. Directories that require compilation or
    /// resolution — TypeScript/JSX sources (`.d.ts` ignored), bare specifiers, unsupported
    /// schemes (`node:`/`http(s):`), CSS/JSON/extensionless/missing relative imports, CommonJS
    /// markers, or non-JS HTML `<script src>` entries — are funneled through the single canonical
    /// `rendrix build` pipeline when `rendrix.json` and the CLI are available, or rejected with
    /// an actionable error listing every reason.
    pub fn from_directory(dir: &Path) -> Result<AppBundle, String> {
        Self::from_directory_impl(dir, CliLookup::Auto)
    }

    fn from_directory_impl(dir: &Path, cli: CliLookup<'_>) -> Result<AppBundle, String> {
        let manifest = dir.join("rendrix.json");
        let has_manifest = manifest.is_file();
        let mut rendering = crate::rendering::RenderingConfig::default();
        let (mut name, mut title, mut width, mut height, mut entry, mut perms) = (
            dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "app".into()),
            String::new(),
            default_width(),
            default_height(),
            "index.html".to_string(),
            PermissionConfig::default(),
        );
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("rendrix.json: {e}"))?;
            if let Some(n) = v["name"].as_str() {
                name = n.to_string();
            }
            if let Some(t) = v["window"]["title"].as_str().or(v["title"].as_str()) {
                title = t.to_string();
            }
            if let Some(w) = v["window"]["width"].as_u64() {
                width = w as u32;
            }
            if let Some(h) = v["window"]["height"].as_u64() {
                height = h as u32;
            }
            if let Some(e) = v["entry"].as_str() {
                let norm = normalize_rel_path(e).ok_or_else(|| format!("rendrix.json: entry '{e}' escapes the project directory"))?;
                entry = norm;
            }
            if let Ok(p) = serde_json::from_value::<PermissionConfig>(v["permissions"].clone()) {
                perms = p;
            }
            rendering = v["rendering"].clone().into();
        }
        let html_path = dir.join(&entry);
        let html = std::fs::read_to_string(&html_path).map_err(|e| format!("{}: {e}", html_path.display()))?;
        let mut modules = BTreeMap::new();
        let mut assets = BTreeMap::new();
        let mut report = ParityReport::default();
        walk(dir, dir, &mut |rel, path| {
            if rel == entry || rel == "rendrix.json" {
                return;
            }
            if rel.ends_with(".d.ts") {
                return;
            }
            let ext = rel.rsplit('.').next().unwrap_or("");
            if matches!(ext, "ts" | "tsx" | "mts" | "cts" | "jsx") {
                report.ts_sources.push(rel.to_string());
                return;
            }
            if matches!(ext, "js" | "mjs") {
                if let Ok(t) = std::fs::read_to_string(path) {
                    modules.insert(rel.to_string(), t);
                }
            } else if let Ok(bytes) = std::fs::read(path) {
                let asset = match String::from_utf8(bytes.clone()) {
                    Ok(text) if matches!(ext, "css" | "json" | "txt" | "svg" | "html" | "md" | "csv" | "xml" | "glsl") => Asset::Text { text },
                    _ => Asset::Binary { base64: rendrix_js::host::base64_encode(&bytes) },
                };
                assets.insert(rel.to_string(), asset);
            }
        })?;
        check_html_and_modules(dir, &entry, &html, &modules, &mut report);
        if report.needs_bundler() {
            report.sort();
            if has_manifest {
                if let Some(bundle) = try_build_via_cli(dir, cli)? {
                    return Ok(bundle);
                }
            }
            let hint = if has_manifest {
                "Run `rendrix dev`/`rendrix build` (or set `RENDRIX_CLI` to `rendrix`/`rendrix.mjs`) so the TypeScript compiler API bundles it, or keep this path JS-only with relative .js/.mjs imports."
            } else {
                "Add a `rendrix.json` and run `rendrix dev`/`rendrix build` so the TypeScript compiler API bundles it, or keep this path JS-only with relative .js/.mjs imports."
            };
            return Err(format!(
                "directory {} requires `rendrix build` ({}). {hint}",
                dir.display(),
                report.summary()
            ));
        }
        Ok(AppBundle { format: FORMAT.into(), name, title, width, height, html, modules, source_maps: BTreeMap::new(), assets, permissions: perms, rendering })
    }

    /// Load from a `.rdxapp` file, a directory, or the trailer of the running executable.
    pub fn load(path: Option<&Path>) -> Result<AppBundle, String> {
        match path {
            Some(p) if p.is_dir() => AppBundle::from_directory(p),
            Some(p) => {
                let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
                // A packaged executable passed explicitly, or a bare JSON bundle.
                if let Some(json) = trailer(&bytes) {
                    AppBundle::from_json(std::str::from_utf8(json).map_err(|e| e.to_string())?)
                } else {
                    AppBundle::from_json(std::str::from_utf8(&bytes).map_err(|e| e.to_string())?)
                }
            }
            None => {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                // iOS: appending to a Mach-O breaks code signing, so the bundle ships as a file
                // inside the .app, next to the executable.
                if cfg!(target_os = "ios") {
                    let sidecar = exe.with_file_name(BUNDLE_FILE);
                    return AppBundle::load(Some(&sidecar));
                }
                let bytes = std::fs::read(&exe).map_err(|e| e.to_string())?;
                let json = trailer(&bytes).ok_or("no application bundle is attached to this executable")?;
                AppBundle::from_json(std::str::from_utf8(json).map_err(|e| e.to_string())?)
            }
        }
    }

    /// Append this bundle to a copy of `runtime_exe`, producing a standalone executable.
    pub fn pack(&self, runtime_exe: &Path, out: &Path) -> Result<(), String> {
        let mut bytes = std::fs::read(runtime_exe).map_err(|e| format!("{}: {e}", runtime_exe.display()))?;
        // Replace any bundle that is already attached.
        if let Some(json) = trailer(&bytes) {
            let cut = bytes.len() - json.len() - 16;
            bytes.truncate(cut);
        }
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        bytes.extend_from_slice(&json);
        bytes.extend_from_slice(&(json.len() as u64).to_le_bytes());
        bytes.extend_from_slice(MAGIC);
        std::fs::write(out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
        // `fs::write` creates 0644: without the execute bits a packed program cannot be launched on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(runtime_exe).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755) | 0o111;
            std::fs::set_permissions(out, std::fs::Permissions::from_mode(mode)).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        Ok(())
    }
}

/// The JSON payload of a trailer-bundle, if `bytes` ends with one.
pub fn trailer(bytes: &[u8]) -> Option<&[u8]> {
    let n = bytes.len();
    if n < 16 || &bytes[n - 8..] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(bytes[n - 16..n - 8].try_into().ok()?);
    if len > MAX_BUNDLE || len as usize > n - 16 {
        return None;
    }
    Some(&bytes[n - 16 - len as usize..n - 16])
}

fn walk(root: &Path, dir: &Path, f: &mut dyn FnMut(&str, &Path)) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" || name == "target" || name == "dist" {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, f)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            f(&rel.to_string_lossy().replace('\\', "/"), &path);
        }
    }
    Ok(())
}

// ----- dev-loader parity scanner & CLI delegation -------------------------------------------

const BUILTIN_MODULES: &[&str] = &["rendrix", "rendrix/jsx-runtime", "rendrix/jsx-dev-runtime"];

#[derive(Default)]
struct ParityReport {
    ts_sources: Vec<String>,
    bare_specifiers: Vec<String>,
    unsupported_specifiers: Vec<String>,
    non_js_imports: Vec<String>,
    cjs_files: Vec<String>,
    entry_scripts: Vec<String>,
}

impl ParityReport {
    fn needs_bundler(&self) -> bool {
        !self.ts_sources.is_empty()
            || !self.bare_specifiers.is_empty()
            || !self.unsupported_specifiers.is_empty()
            || !self.non_js_imports.is_empty()
            || !self.cjs_files.is_empty()
            || !self.entry_scripts.is_empty()
    }

    fn sort(&mut self) {
        self.ts_sources.sort();
        self.bare_specifiers.sort();
        self.unsupported_specifiers.sort();
        self.non_js_imports.sort();
        self.cjs_files.sort();
        self.entry_scripts.sort();
    }

    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.ts_sources.is_empty() {
            parts.push(format!("TypeScript/JSX sources: {}", self.ts_sources.join(", ")));
        }
        if !self.bare_specifiers.is_empty() {
            parts.push(format!("bare specifiers: {}", self.bare_specifiers.join(", ")));
        }
        if !self.unsupported_specifiers.is_empty() {
            parts.push(format!("unsupported imports: {}", self.unsupported_specifiers.join(", ")));
        }
        if !self.non_js_imports.is_empty() {
            parts.push(format!("non-JS/unresolved imports: {}", self.non_js_imports.join(", ")));
        }
        if !self.cjs_files.is_empty() {
            parts.push(format!("CommonJS modules: {}", self.cjs_files.join(", ")));
        }
        if !self.entry_scripts.is_empty() {
            parts.push(format!("HTML script entries: {}", self.entry_scripts.join(", ")));
        }
        parts.join("; ")
    }
}

#[derive(Clone, Copy)]
enum CliLookup<'a> {
    Auto,
    #[cfg(test)]
    None,
    #[cfg(test)]
    Path(&'a Path),
    #[allow(dead_code)]
    _Phantom(std::marker::PhantomData<&'a ()>),
}

/// Normalize a relative slash path; returns `None` if it escapes root or is empty.
fn normalize_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.split(['?', '#']).next().unwrap_or("").trim().replace('\\', "/");
    let stripped = trimmed.trim_start_matches('/');
    if stripped.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in stripped.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn is_remote_url(spec: &str) -> bool {
    let lower = spec.to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("//") || lower.starts_with("data:")
}

fn is_unsupported_scheme(spec: &str) -> bool {
    let lower = spec.to_ascii_lowercase();
    lower.starts_with("node:") || lower.starts_with("http:") || lower.starts_with("https:")
}

fn is_js_module_file(path: &Path) -> bool {
    path.is_file()
        && matches!(
            path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
            "js" | "mjs"
        )
}

fn check_relative_js(dir: &Path, from_rel: &str, spec: &str, out: &mut Vec<String>) {
    let clean = spec.split(['?', '#']).next().unwrap_or("");
    let joined = if clean.starts_with('/') {
        clean.to_string()
    } else if let Some((parent, _)) = from_rel.rsplit_once('/') {
        format!("{parent}/{clean}")
    } else {
        clean.to_string()
    };
    let ok = normalize_rel_path(&joined)
        .is_some_and(|rel| is_js_module_file(&dir.join(rel)));
    if !ok {
        out.push(format!("{from_rel}: '{spec}'"));
    }
}

fn check_specifier(dir: &Path, from_rel: &str, spec: &str, report: &mut ParityReport) {
    if BUILTIN_MODULES.contains(&spec) {
        return;
    }
    if is_unsupported_scheme(spec) {
        report.unsupported_specifiers.push(format!("{from_rel}: '{spec}'"));
    } else if spec.starts_with('.') || spec.starts_with('/') {
        check_relative_js(dir, from_rel, spec, &mut report.non_js_imports);
    } else {
        report.bare_specifiers.push(format!("{from_rel}: '{spec}'"));
    }
}

fn check_html_and_modules(dir: &Path, entry: &str, html: &str, modules: &BTreeMap<String, String>, report: &mut ParityReport) {
    let (script_srcs, inline_modules) = scan_html_scripts(html);
    for src in script_srcs {
        if is_remote_url(&src) {
            continue;
        }
        check_relative_js(dir, entry, &src, &mut report.entry_scripts);
    }
    for (i, body) in inline_modules.into_iter().enumerate() {
        let label = format!("{entry}#module-{}", i + 1);
        let scan = scan_js_module(&body);
        for spec in scan.specifiers {
            check_specifier(dir, &label, &spec, report);
        }
    }
    for (rel, src) in modules {
        let scan = scan_js_module(src);
        for spec in scan.specifiers {
            check_specifier(dir, rel, &spec, report);
        }
        if scan.looks_like_cjs {
            report.cjs_files.push(rel.clone());
        }
    }
}

/// Extract `<script src="...">` values and inline `<script type="module">` bodies, skipping HTML comments.
fn scan_html_scripts(html: &str) -> (Vec<String>, Vec<String>) {
    let mut srcs = Vec::new();
    let mut inline_modules = Vec::new();
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = lower[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        if bytes[i..].starts_with(b"<script") && matches!(bytes.get(i + 7), Some(b) if b.is_ascii_whitespace() || *b == b'>' || *b == b'/') {
            let tag_start = i + 7;
            let mut j = tag_start;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            let attrs = &html[tag_start..j];
            let src = html_attr_value(attrs, "src");
            let is_module = html_attr_value(attrs, "type").is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
            let body_start = j + 1;
            let body_end = lower[body_start..].find("</script").map(|off| body_start + off).unwrap_or(html.len());
            if let Some(s) = src {
                srcs.push(s);
            } else if is_module {
                inline_modules.push(html[body_start..body_end].to_string());
            }
            i = body_end;
            continue;
        }
        i += 1;
    }
    (srcs, inline_modules)
}

fn html_attr_value(attrs: &str, name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        let key = &attrs[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let vs = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let s = attrs[vs..i].to_string();
            if i < bytes.len() {
                i += 1;
            }
            s
        } else {
            let vs = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            attrs[vs..i].to_string()
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(val);
        }
    }
    None
}

#[derive(Default)]
struct JsScan {
    specifiers: Vec<String>,
    looks_like_cjs: bool,
}

#[derive(Clone, PartialEq)]
enum JsTok {
    Ident(String),
    Str(String),
    Punct(char),
}

fn lex_js_tokens(src: &str) -> Vec<JsTok> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut template_brace_depths: Vec<usize> = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '/' && is_regex_start(&out) {
            i += 1;
            let mut in_class = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' {
                    i += 2;
                    continue;
                }
                if ch == '[' {
                    in_class = true;
                } else if ch == ']' {
                    in_class = false;
                } else if ch == '/' && !in_class {
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                } else if ch == '\n' {
                    break;
                }
                i += 1;
            }
            out.push(JsTok::Ident(String::new()));
            continue;
        }
        if c == '\'' || c == '"' {
            let q = c;
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != q {
                if chars[i] == '\\' {
                    i += 1;
                    if let Some(esc) = chars.get(i) {
                        s.push(*esc);
                    }
                } else {
                    s.push(chars[i]);
                }
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            out.push(JsTok::Str(s));
            continue;
        }
        if c == '`' || (c == '}' && template_brace_depths.last() == Some(&0)) {
            if c == '}' {
                template_brace_depths.pop();
            }
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == '`' {
                    i += 1;
                    break;
                }
                if chars[i] == '$' && chars.get(i + 1) == Some(&'{') {
                    template_brace_depths.push(0);
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if c == '{' {
            if let Some(d) = template_brace_depths.last_mut() {
                *d += 1;
            }
            out.push(JsTok::Punct('{'));
            i += 1;
            continue;
        }
        if c == '}' {
            if let Some(d) = template_brace_depths.last_mut() {
                *d -= 1;
            }
            out.push(JsTok::Punct('}'));
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            out.push(JsTok::Ident(word));
            continue;
        }
        out.push(JsTok::Punct(c));
        i += 1;
    }
    out
}

fn is_regex_start(prev: &[JsTok]) -> bool {
    match prev.last() {
        None => true,
        Some(JsTok::Punct(p)) => matches!(p, '(' | '[' | '{' | '}' | ',' | ';' | ':' | '=' | '!' | '&' | '|' | '?' | '~' | '^' | '+' | '-' | '*' | '%' | '<' | '>'),
        Some(JsTok::Ident(w)) => matches!(w.as_str(), "return" | "case" | "throw" | "typeof" | "void" | "delete" | "in" | "instanceof" | "of" | "new" | "yield" | "await" | "else"),
        Some(JsTok::Str(_)) => false,
    }
}

/// Scan ES module specifiers (static `import`/`export ... from` and dynamic `import('...')`) and
/// CommonJS markers (`require(...)` / `module.exports` without ESM syntax), skipping comments and strings.
fn scan_js_module(src: &str) -> JsScan {
    let toks = lex_js_tokens(src);
    let mut scan = JsScan::default();
    let mut has_esm = false;
    let mut has_cjs = false;
    let mut i = 0;
    while i < toks.len() {
        let prev_is_dot = i > 0 && toks[i - 1] == JsTok::Punct('.');
        match &toks[i] {
            JsTok::Ident(w) if w == "import" && !prev_is_dot => {
                match toks.get(i + 1) {
                    Some(JsTok::Punct('(')) => {
                        has_esm = true;
                        if let Some(JsTok::Str(spec)) = toks.get(i + 2) {
                            if toks.get(i + 3) == Some(&JsTok::Punct(')')) || toks.get(i + 3) == Some(&JsTok::Punct(',')) {
                                scan.specifiers.push(spec.clone());
                            }
                        }
                    }
                    Some(JsTok::Str(spec)) => {
                        has_esm = true;
                        scan.specifiers.push(spec.clone());
                        i += 1;
                    }
                    Some(JsTok::Punct('.')) => {}
                    Some(JsTok::Ident(_)) | Some(JsTok::Punct('{')) | Some(JsTok::Punct('*')) => {
                        let mut j = i + 1;
                        let mut depth = 0usize;
                        while j < toks.len() {
                            match &toks[j] {
                                JsTok::Punct('{') => depth += 1,
                                JsTok::Punct('}') => depth = depth.saturating_sub(1),
                                JsTok::Punct(';') | JsTok::Punct(':') if depth == 0 => break,
                                JsTok::Ident(kw) if kw == "from" && depth == 0 => {
                                    if let Some(JsTok::Str(spec)) = toks.get(j + 1) {
                                        has_esm = true;
                                        scan.specifiers.push(spec.clone());
                                        i = j + 1;
                                    }
                                    break;
                                }
                                _ => {}
                            }
                            j += 1;
                        }
                    }
                    Some(_) | None => {}
                }
            }
            JsTok::Ident(w) if w == "export" && !prev_is_dot => {
                has_esm = true;
                if matches!(toks.get(i + 1), Some(JsTok::Punct('{') | JsTok::Punct('*'))) {
                    let mut j = i + 1;
                    let mut depth = 0usize;
                    while j < toks.len() {
                        match &toks[j] {
                            JsTok::Punct('{') => depth += 1,
                            JsTok::Punct('}') => depth = depth.saturating_sub(1),
                            JsTok::Punct(';') if depth == 0 => break,
                            JsTok::Ident(kw) if kw == "from" && depth == 0 => {
                                if let Some(JsTok::Str(spec)) = toks.get(j + 1) {
                                    scan.specifiers.push(spec.clone());
                                    i = j + 1;
                                }
                                break;
                            }
                            JsTok::Ident(kw) if depth == 0 && matches!(kw.as_str(), "const" | "let" | "var" | "function" | "class" | "default" | "async") => break,
                            _ => {}
                        }
                        j += 1;
                    }
                }
            }
            JsTok::Ident(w) if w == "require" && !prev_is_dot && toks.get(i + 1) == Some(&JsTok::Punct('(')) => {
                has_cjs = true;
            }
            JsTok::Ident(w)
                if w == "module"
                    && !prev_is_dot
                    && toks.get(i + 1) == Some(&JsTok::Punct('.'))
                    && matches!(toks.get(i + 2), Some(JsTok::Ident(e)) if e == "exports") =>
            {
                has_cjs = true;
            }
            _ => {}
        }
        i += 1;
    }
    scan.looks_like_cjs = has_cjs && !has_esm;
    scan
}

#[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
fn try_build_via_cli(_dir: &Path, _cli: CliLookup<'_>) -> Result<Option<AppBundle>, String> {
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
fn try_build_via_cli(dir: &Path, cli: CliLookup<'_>) -> Result<Option<AppBundle>, String> {
    let Some(mut cmd) = resolve_cli_command(cli) else {
        return Ok(None);
    };
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("rendrix-dir-{}-{seq}.rdxapp", std::process::id()));
    let output = cmd
        .arg("build")
        .arg(dir)
        .arg("--out")
        .arg(&tmp)
        .output()
        .map_err(|e| format!("failed to invoke `rendrix build` for {}: {e}", dir.display()))?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = format!("{stderr}{stdout}").trim().to_string();
        return Err(format!("`rendrix build` failed for {}:\n{detail}", dir.display()));
    }
    let bytes = std::fs::read(&tmp);
    let _ = std::fs::remove_file(&tmp);
    let text = String::from_utf8(bytes.map_err(|e| format!("failed to read bundled output for {}: {e}", dir.display()))?)
        .map_err(|e| format!("bundled output for {} is not UTF-8: {e}", dir.display()))?;
    AppBundle::from_json(&text).map(Some)
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
fn command_for_cli_path(path: &Path) -> std::process::Command {
    let is_script = matches!(
        path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "mjs" | "js" | "cjs"
    );
    if is_script {
        let mut cmd = std::process::Command::new("node");
        cmd.arg(path);
        cmd
    } else {
        std::process::Command::new(path)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
fn resolve_cli_command(cli: CliLookup<'_>) -> Option<std::process::Command> {
    match cli {
        #[cfg(test)]
        CliLookup::None => return None,
        #[cfg(test)]
        CliLookup::Path(p) => return Some(command_for_cli_path(p)),
        CliLookup::Auto | CliLookup::_Phantom(_) => {}
    }
    if let Some(explicit) = std::env::var_os("RENDRIX_CLI").filter(|s| !s.is_empty()) {
        return Some(command_for_cli_path(Path::new(&explicit)));
    }
    // In a source checkout (`engine/target/<profile>/rendrix-runtime`), use the workspace CLI directly.
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..4 {
            if let Some(dir) = cur {
                let candidate = dir.join("packages").join("cli").join("bin").join("rendrix.mjs");
                if candidate.is_file() {
                    return Some(command_for_cli_path(&candidate));
                }
                cur = dir.parent();
            } else {
                break;
            }
        }
    }
    // Search PATH without spawning a shell (resolving npm's Windows shim directly to rendrix.mjs).
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            #[cfg(windows)]
            {
                let exe = dir.join("rendrix.exe");
                if exe.is_file() {
                    return Some(command_for_cli_path(&exe));
                }
                let shim = dir.join("node_modules").join("@renasine-studios").join("rendrix").join("bin").join("rendrix.mjs");
                if shim.is_file() {
                    return Some(command_for_cli_path(&shim));
                }
            }
            #[cfg(not(windows))]
            {
                let bin = dir.join("rendrix");
                if bin.is_file() {
                    return Some(command_for_cli_path(&bin));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AppBundle {
        AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"t","html":"<p>x</p>","modules":{"a.js":"1"},"assets":{"s.css":{"text":"p{}"},"i.bin":{"base64":"AQID"}}}"#).unwrap()
    }

    #[test]
    fn parses_and_validates_format() {
        let b = sample();
        assert_eq!((b.width, b.height, b.window_title().as_str()), (960, 640, "t"));
        assert!(AppBundle::from_json(r#"{"format":"other/9","name":"t","html":""}"#).is_err());
        assert!(AppBundle::from_json("not json").is_err());
        let assets = b.asset_provider();
        assert_eq!(assets.read("s.css").unwrap(), b"p{}");
        assert_eq!(assets.read("./i.bin").unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn packs_and_reads_trailer_and_replaces_existing() {
        let dir = std::env::temp_dir().join(format!("rendrix-bundle-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("host.exe");
        std::fs::write(&exe, b"MZ-fake-executable-bytes").unwrap();
        let out = dir.join("app.exe");
        sample().pack(&exe, &out).unwrap();
        let loaded = AppBundle::load(Some(&out)).unwrap();
        assert_eq!(loaded.name, "t");
        let mut second = sample();
        second.name = "second".into();
        second.pack(&out, &dir.join("app2.exe")).unwrap();
        let bytes = std::fs::read(dir.join("app2.exe")).unwrap();
        assert!(bytes.starts_with(b"MZ-fake-executable-bytes"));
        assert_eq!(AppBundle::load(Some(&dir.join("app2.exe"))).unwrap().name, "second");
        assert_eq!(bytes.windows(8).filter(|w| *w == MAGIC).count(), 1, "old bundle was replaced, not stacked");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(std::fs::metadata(dir.join("app.exe")).unwrap().permissions().mode() & 0o111, 0, "a packed program must be executable");
        }
        assert!(trailer(b"short").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn directory_projects_become_bundles() {
        let dir = std::env::temp_dir().join(format!("rendrix-dir-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("index.html"), "<script type=module src=main.js></script>").unwrap();
        std::fs::write(dir.join("main.js"), "import './lib/a.js'").unwrap();
        std::fs::write(dir.join("lib/a.js"), "").unwrap();
        std::fs::write(dir.join("style.css"), "p{}").unwrap();
        std::fs::write(dir.join("node_modules/x/i.js"), "skip me").unwrap();
        std::fs::write(dir.join("rendrix.json"), r#"{"name":"proj","window":{"title":"Proj","width":300,"height":200},"permissions":{"network":true}}"#).unwrap();
        let b = AppBundle::from_directory(&dir).unwrap();
        assert_eq!((b.name.as_str(), b.window_title().as_str(), b.width, b.height, b.permissions.network), ("proj", "Proj", 300, 200, true));
        assert_eq!(b.modules.keys().cloned().collect::<Vec<_>>(), vec!["lib/a.js", "main.js"]);
        assert!(b.assets.contains_key("style.css") && !b.assets.contains_key("node_modules/x/i.js"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("rendrix-parity-{tag}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn source_maps_deserialize_from_camel_case_and_legacy_alias() {
        let camel = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"t","html":"","sourceMaps":{"src/main.js":{"version":3,"sources":["src/main.ts"],"mappings":"AAAA"}}}"#).unwrap();
        assert!(camel.source_maps.contains_key("src/main.js"));
        let snake = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"t","html":"","source_maps":{"src/main.js":{"version":3,"sources":["src/main.ts"],"mappings":"AAAA"}}}"#).unwrap();
        assert!(snake.source_maps.contains_key("src/main.js"));
    }

    #[test]
    fn pure_js_directory_ignores_dts_comments_strings_regex_and_builtins() {
        let dir = temp_dir("pure-js");
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("rendrix.json"), r#"{"name":"pure","entry":"app.html"}"#).unwrap();
        std::fs::write(dir.join("app.html"), "<!-- <script src=\"bad.ts\"></script> --><script type=\"module\" src=\"./main.js\"></script><script type=\"module\">import 'rendrix';</script>").unwrap();
        std::fs::write(
            dir.join("main.js"),
            "import './lib/a.js';\nimport r from 'rendrix';\n// import 'fake-comment';\n/* import 'block-comment'; */\nconst s = \"import 'string-lit'\";\nconst re = /import 'regex-lit'/;\nconst obj = { import: 'prop' };\nconsole.log(r, s, re, obj);\n",
        )
        .unwrap();
        std::fs::write(dir.join("lib/a.js"), "export const ok = 1;\n").unwrap();
        std::fs::write(dir.join("types.d.ts"), "export type Foo = number;\n").unwrap();
        let b = AppBundle::from_directory_impl(&dir, CliLookup::None).unwrap();
        assert_eq!(b.name, "pure");
        assert!(b.modules.contains_key("main.js") && b.modules.contains_key("lib/a.js"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn directory_loader_flags_ts_bare_non_js_cjs_and_entry_traversal() {
        // Bare specifier + node: + CSS import + extensionless relative + TS file
        let dir = temp_dir("flags");
        std::fs::write(dir.join("rendrix.json"), r#"{"name":"proj"}"#).unwrap();
        std::fs::write(dir.join("index.html"), r#"<script type="module" src="main.ts"></script>"#).unwrap();
        std::fs::write(dir.join("main.ts"), "export const x: number = 1;\n").unwrap();
        std::fs::write(
            dir.join("extra.js"),
            "import 'lodash';\nimport fs from 'node:fs';\nimport './style.css';\nimport './missing';\n",
        )
        .unwrap();
        let err = AppBundle::from_directory_impl(&dir, CliLookup::None).unwrap_err();
        for needle in ["TypeScript/JSX", "main.ts", "bare specifiers", "lodash", "unsupported imports", "node:fs", "./style.css", "./missing", "HTML script entries"] {
            assert!(err.contains(needle), "expected '{needle}' in error: {err}");
        }
        let _ = std::fs::remove_dir_all(dir);

        // CommonJS module
        let cjs = temp_dir("cjs");
        std::fs::write(cjs.join("index.html"), r#"<script type="module" src="main.js"></script>"#).unwrap();
        std::fs::write(cjs.join("main.js"), "const x = require('./a.js'); module.exports = x;\n").unwrap();
        let err = AppBundle::from_directory_impl(&cjs, CliLookup::None).unwrap_err();
        assert!(err.contains("CommonJS modules"), "expected CommonJS error, got: {err}");
        let _ = std::fs::remove_dir_all(cjs);

        // Entry path traversal
        let trav = temp_dir("trav");
        std::fs::write(trav.join("rendrix.json"), r#"{"name":"t","entry":"../escape.html"}"#).unwrap();
        let err = AppBundle::from_directory_impl(&trav, CliLookup::None).unwrap_err();
        assert!(err.contains("escapes"), "expected traversal error, got: {err}");
        let _ = std::fs::remove_dir_all(trav);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    #[test]
    fn ts_tsx_and_bare_specifiers_funnel_through_rendrix_build() {
        let cli = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("packages")
            .join("cli")
            .join("bin")
            .join("rendrix.mjs");
        if !cli.is_file() || std::process::Command::new("node").arg("--version").output().is_err() {
            return;
        }
        // Pure-Rust CI legs do not run `npm install`, so skip when `typescript` is absent.
        let has_ts = std::process::Command::new("node")
            .args(["-e", "import('typescript').catch(()=>process.exit(1))"])
            .current_dir(cli.parent().and_then(Path::parent).unwrap_or(Path::new(".")))
            .status()
            .is_ok_and(|s| s.success());
        if !has_ts {
            return;
        }
        let dir = temp_dir("delegate");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/greeter")).unwrap();
        std::fs::write(dir.join("rendrix.json"), r#"{"name":"parity","window":{"width":320,"height":240}}"#).unwrap();
        std::fs::write(dir.join("index.html"), r#"<html><body><div id="root"></div><script type="module" src="src/main.tsx"></script></body></html>"#).unwrap();
        std::fs::write(dir.join("src/style.css"), "#root { color: rgb(1, 2, 3); }\n").unwrap();
        std::fs::write(
            dir.join("src/main.tsx"),
            "import { greet } from 'greeter';\nimport './style.css';\nexport const node = <div>{greet('rendrix')}</div>;\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("node_modules/greeter/package.json"),
            r#"{"name":"greeter","type":"module","exports":{".":"./index.js"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("node_modules/greeter/index.js"), "export const greet = (n) => 'hi ' + n;\n").unwrap();

        let bundle = AppBundle::from_directory_impl(&dir, CliLookup::Path(&cli)).expect("delegates to rendrix build");
        assert_eq!(bundle.name, "parity");
        assert!(bundle.html.contains(r#"src="src/main.js""#), "html rewritten: {}", bundle.html);
        let main_js = bundle.modules.get("src/main.js").expect("src/main.js emitted");
        assert!(main_js.contains("_jsx(\"div\""), "TSX compiled: {main_js}");
        assert!(main_js.contains("node_modules/greeter/index.js"), "bare import rewritten: {main_js}");
        assert!(bundle.modules.contains_key("node_modules/greeter/index.js"), "dependency bundled");
        assert!(bundle.modules.contains_key("src/style.css.js"), "CSS import bundled");
        assert!(bundle.source_maps.contains_key("src/main.js"), "sourceMaps deserialized: {:?}", bundle.source_maps.keys().collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }
}
