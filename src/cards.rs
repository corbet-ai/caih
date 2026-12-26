//! Loader and validator for harness cards (`h/cards/*.toml`).
//!
//! A card is the ONE declaration of how a worker is started: binary, arguments, how the brief
//! is passed, how the model is chosen, timeout, and how tokens and cost are read from the
//! harness's own output when it reports them. Cards never hold a key.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

const ALLOWED_ORIGINS: &[&str] = &["read", "unverified"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardOutput {
    pub flag: String,
    pub final_text: String,
    pub input_tokens: String,
    pub output_tokens: String,
    pub cache_tokens: String,
    pub cost: String,
    pub duration: String,
    pub error_kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardOrigin {
    pub binary: String,
    pub version: String,
    pub headless: String,
    pub model_flag: String,
    pub list_models: String,
    pub permissions_flag: String,
    pub environment: String,
    pub login: String,
    pub quota_reading: String,
    pub notes: String,
    pub output: CardOutput,
    pub exit_codes: BTreeMap<String, String>,
}

/// How the brief reaches the harness (never in argv).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BriefViaCard {
    Stdin,
    FileArg,
}

/// What a confined launch lets the worker do. Both forms keep the harness's file tools in the
/// workspace and leave out the account's settings, hooks, plugins, memory and MCP servers.
/// Neither is a sandbox around the programs a worker starts (see [`Confinement::Workspace`]):
/// that is the operating system's part, named by [`CardLaunch::sandbox_profile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confinement {
    /// Read and search the workspace, nothing else.
    ReadOnly,
    /// Edit in the workspace and run git, cargo, ls and cat. git and cargo take any path as an
    /// argument and run whatever they are told to (`git -c alias.x='!command' x`, a build script), anywhere the account can
    /// reach: whoever starts the worker must not count on this launch to hold it there.
    Workspace,
}

/// The operating-system sandbox profile a launch has to run in, around the whole session. The
/// card only names it: whoever starts the launch provides it, and does not start the launch
/// where it cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxProfile {
    Builder,
    Reviewer,
}

/// How a remote harness stages the repository under review on the other machine, as data.
/// Absent on local cards. The transport declares: bundle+copy+unpack the snapshot, run, fetch
/// the verdict back, remove. Tested with a stub transport; never executed against a live host
/// in tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteTransport {
    /// Remote host alias as supplied by the operator (never journaled).
    pub host: String,
    /// Remote path the snapshot unpacks into (template, may hold `{order_id}`).
    pub remote_workdir: String,
    /// Prepare remote staging directory before copying the bundle (optional; runs before `copy_argv`).
    #[serde(default)]
    pub prepare_argv: Vec<String>,
    /// Stage: `git bundle create` in the work directory (local command as data).
    pub bundle_argv: Vec<String>,
    /// Copy the bundle to the remote staging path.
    pub copy_argv: Vec<String>,
    /// Unpack on the remote (placeholder host/workdir expanded by the runner).
    pub unpack_argv: Vec<String>,
    /// Fetch the verdict back (placeholder host expanded by the runner).
    pub fetch_argv: Vec<String>,
    /// Remove the remote staging directory.
    pub cleanup_argv: Vec<String>,
}

/// One executable launch shape bound to a harness card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardLaunch {
    pub id: String,
    pub argv: Vec<String>,
    pub brief_via: BriefViaCard,
    pub output: String,
    /// Absent: the launch is not confined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confinement: Option<Confinement>,
    /// The sandbox profile this launch requires. Every `workspace` launch names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_profile: Option<SandboxProfile>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Declared maker served by this launch (e.g. "google", "anthropic", "deepseek").
    /// Required (on launch or card) for reviewer orders (`--not-maker`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    /// Environment variable whose presence (non-empty) reveals a key; used only to reject
    /// cards that would embed a secret. Never a key value.
    #[serde(default)]
    pub secret_env: Vec<String>,
    /// Remote snapshot transport (remote harness only); absent on local launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteTransport>,
}

fn default_timeout() -> u64 {
    1800
}

/// Read cards only through [`load_cards`], [`embedded_cards`] or [`read_card`]: deserialised
/// directly, a field this version does not know is passed over without a word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCard {
    /// The card's schema, `major.minor`; absent means `1.0`. A field added to cards is a
    /// smaller step (minor), a changed meaning a larger one (major), which is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub harness: String,
    pub binary: String,
    pub version: String,
    pub headless: String,
    pub model_flag: String,
    pub list_models: String,
    pub permissions_flag: String,
    pub environment: Vec<String>,
    pub login: String,
    pub quota_reading: String,
    pub notes: String,
    pub output: CardOutput,
    pub exit_codes: BTreeMap<String, String>,
    pub origin: CardOrigin,
    /// Executable launch shapes (`cai run` starts workers only from these). Empty on legacy
    /// reference-only cards; `cai run` refuses offers whose harness declares no launch.
    #[serde(default)]
    pub launches: Vec<CardLaunch>,
    /// How tokens and cost are read from this harness's own output; empty = never invented.
    #[serde(default)]
    pub usage: BTreeMap<String, String>,
    /// Extra environment names the harness needs (on top of the minimal allowlist).
    #[serde(default)]
    pub env_extra: Vec<String>,
    /// Environment names removed before the harness starts.
    #[serde(default)]
    pub env_unset: Vec<String>,
    /// Only the lead runs this harness (Astra); review orders only.
    #[serde(default)]
    pub rare: bool,
    /// Harness is restricted to review orders (never builds).
    #[serde(default)]
    pub review_only: bool,
    /// Launcher name searched on disk (by NAME only; never a path in the card).
    /// Defaults to `binary`. Resolution searches the local launcher config, then PATH.
    #[serde(default)]
    pub launcher: String,
    /// Card-level declared maker when all launches serve one maker (overridden by `launch.maker`).
    /// Absent on routed/multi-maker cards; reviewer orders (`--not-maker`) require a declared maker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
}

impl HarnessCard {
    /// Declared maker for `launch` (`launch.maker`, else card-level `self.maker`).
    /// Returns `None` when undeclared, empty, or routed/opaque (`routed`, `pool`, `unknown`, `any`):
    /// reviewer orders (`--not-maker`) refuse any launch with `None`.
    pub fn effective_maker<'a>(&'a self, launch: &'a CardLaunch) -> Option<&'a str> {
        let raw = launch
            .maker
            .as_deref()
            .or(self.maker.as_deref())
            .map(str::trim)?;
        if raw.is_empty()
            || matches!(
                raw.to_ascii_lowercase().as_str(),
                "routed" | "pool" | "unknown" | "any"
            )
        {
            None
        } else {
            Some(raw)
        }
    }
}

fn check_origin(card: &str, field: &str, val: &str) -> Result<()> {
    if !ALLOWED_ORIGINS.contains(&val) {
        bail!("harness card {card}: invalid origin.{field} {val:?} (expected read|unverified)");
    }
    Ok(())
}

/// The major card schema this version reads.
const SCHEMA_MAJOR: u64 = 1;

/// One card's text as the card and the paths of the fields this version does not know.
fn parse_card(text: &str) -> Result<(HarnessCard, Vec<String>)> {
    // The schema first: under another major, nothing else need mean what it says.
    let table: toml::Table = toml::from_str(text)?;
    if let Some(schema) = table.get("schema") {
        // Digits only, as in the card schema file: `parse` alone would take a sign.
        let number = |part: &str| {
            let digits = part.bytes().all(|byte| byte.is_ascii_digit());
            part.parse::<u64>().ok().filter(|_| digits)
        };
        let version = schema.as_str().and_then(|s| {
            let (major, minor) = s.split_once('.')?;
            number(minor)?;
            number(major)
        });
        match version {
            Some(SCHEMA_MAJOR) => {}
            Some(_) => bail!("card schema {schema} is not one this version reads (1.x)"),
            None => bail!("card schema {schema} is not \"major.minor\""),
        }
    }
    let mut unknown = Vec::new();
    let card = serde_ignored::deserialize(toml::Deserializer::parse(text)?, |path| {
        // `?` marks an optional value on the way, which is not part of the field's name.
        unknown.push(path.to_string().replace("?.", ""));
    })?;
    Ok((card, unknown))
}

/// What a launch is started from: every field is one this version knows.
fn parse_card_strictly(text: &str) -> Result<HarnessCard> {
    let (card, unknown) = parse_card(text)?;
    if let Some(field) = unknown.first() {
        bail!("unknown field `{field}`");
    }
    Ok(card)
}

/// One card for a reader that starts nothing: only `<dir>/<harness>.toml` is read, so no other
/// card can stop it, and a field added to cards since is passed over and named in the second
/// value (`launches.0.new_field`). A card of another major schema, and a value this version
/// cannot understand, are refused. A launcher uses [`load_cards`], which refuses every unknown
/// field.
pub fn read_card(dir: &Path, harness: &str) -> Result<(HarnessCard, Vec<String>)> {
    if harness.is_empty() || harness.starts_with('.') || harness.contains('/') {
        bail!("not a harness name: {harness:?}");
    }
    let path = dir.join(format!("{harness}.toml"));
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let (card, unknown) = parse_card(&text).with_context(|| format!("parse {}", path.display()))?;
    validate_card(&card, Some(harness))?;
    Ok((card, unknown))
}

/// The cards of this repository (`cards/*.toml`), compiled in: name and text.
const EMBEDDED_CARDS: &[(&str, &str)] = &[
    ("agy", include_str!("../cards/agy.toml")),
    ("claude", include_str!("../cards/claude.toml")),
    ("claude-fla", include_str!("../cards/claude-fla.toml")),
    ("claude-free", include_str!("../cards/claude-free.toml")),
    ("claude-go", include_str!("../cards/claude-go.toml")),
    (
        "claude-notebook",
        include_str!("../cards/claude-notebook.toml"),
    ),
    ("codex", include_str!("../cards/codex.toml")),
    ("opencode", include_str!("../cards/opencode.toml")),
];

/// The compiled-in cards, validated like loaded ones and sorted by `harness` id.
pub fn embedded_cards() -> Result<Vec<HarnessCard>> {
    let mut cards = Vec::with_capacity(EMBEDDED_CARDS.len());
    for (stem, text) in EMBEDDED_CARDS {
        let card =
            parse_card_strictly(text).with_context(|| format!("parse built-in card {stem}"))?;
        validate_card(&card, Some(stem))?;
        cards.push(card);
    }
    cards.sort_by(|a, b| a.harness.cmp(&b.harness));
    Ok(cards)
}

/// Load and validate all `*.toml` harness cards in `dir`, sorted by `harness` id.
pub fn load_cards(dir: &Path) -> Result<Vec<HarnessCard>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
            paths.push(path);
        }
    }
    paths.sort();

    let mut cards = Vec::with_capacity(paths.len());
    let mut seen_ids = HashSet::new();
    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("harness card file stem")?;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let card =
            parse_card_strictly(&text).with_context(|| format!("parse {}", path.display()))?;
        validate_card(&card, Some(stem))?;
        if !seen_ids.insert(card.harness.clone()) {
            bail!("duplicate harness card id {:?}", card.harness);
        }
        cards.push(card);
    }
    cards.sort_by(|a, b| a.harness.cmp(&b.harness));
    Ok(cards)
}

/// Validate a single parsed harness card.
pub fn validate_card(card: &HarnessCard, expected_stem: Option<&str>) -> Result<()> {
    for (name, val) in [
        ("harness", &card.harness),
        ("binary", &card.binary),
        ("version", &card.version),
        ("headless", &card.headless),
        ("model_flag", &card.model_flag),
        ("list_models", &card.list_models),
        ("permissions_flag", &card.permissions_flag),
        ("login", &card.login),
        ("quota_reading", &card.quota_reading),
        ("output.flag", &card.output.flag),
    ] {
        if val.trim().is_empty() {
            bail!(
                "harness card {:?}: empty required field {name}",
                card.harness
            );
        }
    }
    if let Some(stem) = expected_stem
        && card.harness != stem
    {
        bail!(
            "harness card {:?} does not match filename stem {:?}",
            card.harness,
            stem
        );
    }
    // No card ever holds a key: reject argv entries (or usage notes) that look like secrets.
    let mut launch_ids = HashSet::new();
    for launch in &card.launches {
        if !launch_ids.insert(launch.id.as_str()) {
            bail!(
                "harness card {}: duplicate launch id {:?}",
                card.harness,
                launch.id
            );
        }
        if launch.argv.is_empty() {
            bail!(
                "harness card {}: launch {:?} has empty argv",
                card.harness,
                launch.id
            );
        }
        if launch.brief_via == BriefViaCard::FileArg
            && !launch.argv.iter().any(|a| a.contains("{brief_file}"))
        {
            bail!(
                "harness card {}: launch {:?} brief_via file-arg requires {{brief_file}} in argv",
                card.harness,
                launch.id
            );
        }
        // Its tool rules alone do not hold a worker that may run git and cargo.
        if launch.confinement == Some(Confinement::Workspace) && launch.sandbox_profile.is_none() {
            bail!(
                "harness card {}: workspace launch {:?} names no sandbox_profile",
                card.harness,
                launch.id
            );
        }
        for arg in &launch.argv {
            reject_secret_like(&card.harness, &launch.id, arg)?;
            if launch.confinement.is_some()
                && (arg.contains("dangerously") || arg.contains("bypassPermissions"))
            {
                bail!(
                    "harness card {}: confined launch {:?} switches the permission checks off",
                    card.harness,
                    launch.id
                );
            }
        }
        let _ = &launch.secret_env;
    }
    for (name, val) in [
        ("binary", &card.origin.binary),
        ("version", &card.origin.version),
        ("headless", &card.origin.headless),
        ("model_flag", &card.origin.model_flag),
        ("list_models", &card.origin.list_models),
        ("permissions_flag", &card.origin.permissions_flag),
        ("environment", &card.origin.environment),
        ("login", &card.origin.login),
        ("quota_reading", &card.origin.quota_reading),
        ("notes", &card.origin.notes),
        ("output.flag", &card.origin.output.flag),
        ("output.final_text", &card.origin.output.final_text),
        ("output.input_tokens", &card.origin.output.input_tokens),
        ("output.output_tokens", &card.origin.output.output_tokens),
        ("output.cache_tokens", &card.origin.output.cache_tokens),
        ("output.cost", &card.origin.output.cost),
        ("output.duration", &card.origin.output.duration),
        ("output.error_kind", &card.origin.output.error_kind),
    ] {
        check_origin(&card.harness, name, val)?;
    }
    for k in card.exit_codes.keys() {
        let Some(orig) = card.origin.exit_codes.get(k) else {
            bail!(
                "harness card {}: missing origin.exit_codes.{k}",
                card.harness
            );
        };
        check_origin(&card.harness, &format!("exit_codes.{k}"), orig)?;
    }
    for k in card.origin.exit_codes.keys() {
        if !card.exit_codes.contains_key(k) {
            bail!(
                "harness card {}: origin.exit_codes.{k} has no matching exit_codes.{k}",
                card.harness
            );
        }
    }
    Ok(())
}

/// Default local launcher configuration file (`$XDG_CONFIG_HOME/cai/launchers.toml`, else
/// `$HOME/.config/cai/launchers.toml`). It is LOCAL configuration outside the repository:
/// maps launcher NAME -> directory holding that launcher. Cards name launchers by name only.
pub fn default_launcher_config() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("cai").join("launchers.toml"));
    }
    let home = std::env::var("HOME").ok()?;
    if home.trim().is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("cai")
            .join("launchers.toml"),
    )
}

/// Load launcher NAME -> directory from `path` (missing file = empty map, never an error).
/// Every value must be an absolute directory path; names are bare launcher names.
pub fn load_launcher_dirs(path: &Path) -> Result<BTreeMap<String, PathBuf>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let map: BTreeMap<String, String> =
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    let mut out = BTreeMap::new();
    for (name, dir) in map {
        if name.trim().is_empty() || name.contains('/') {
            bail!(
                "launcher config {}: invalid launcher name {name:?}",
                path.display()
            );
        }
        let p = PathBuf::from(&dir);
        if !p.is_absolute() {
            bail!(
                "launcher config {}: directory for {name:?} must be absolute: {dir:?}",
                path.display()
            );
        }
        out.insert(name, p);
    }
    Ok(out)
}

/// Resolve launcher `name` to an executable file: first `<config dir>/<name>` from the local
/// launcher configuration, then a PATH search (each PATH entry, executable bit set).
/// Returns `None` when the launcher cannot be found anywhere.
pub fn resolve_launcher(
    name: &str,
    config_dirs: &BTreeMap<String, PathBuf>,
    path_var: Option<&str>,
) -> Option<PathBuf> {
    if let Some(dir) = config_dirs.get(name) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    // PATH search: explicit `path_var` when given, else $CAI_PATH in front of $PATH
    // (the same sanitized rule the child environment uses; tests put stubs there).
    match path_var {
        Some(s) => lookup_in_path(name, s),
        None => {
            let cai_path = std::env::var("CAI_PATH").unwrap_or_default();
            let path = std::env::var("PATH").unwrap_or_default();
            if cai_path.is_empty() {
                lookup_in_path(name, &path)
            } else if path.is_empty() {
                lookup_in_path(name, &cai_path)
            } else {
                lookup_in_path(name, &format!("{cai_path}:{path}"))
            }
        }
    }
}

fn lookup_in_path(name: &str, path_var: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return None;
    }
    for entry in path_var.split(':') {
        if entry.is_empty() || !entry.starts_with('/') {
            continue;
        }
        let candidate = Path::new(entry).join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

/// Launcher name for a card: `launcher` when declared, else the first token of `binary`
/// (cards name launchers by NAME only, never a path).
pub fn card_launcher(card: &HarnessCard) -> String {
    if !card.launcher.trim().is_empty() {
        return card.launcher.trim().to_owned();
    }
    card.binary
        .split_whitespace()
        .next()
        .unwrap_or(&card.binary)
        .trim()
        .to_owned()
}

/// Cards whose launcher cannot be found (config dirs, then PATH): `(harness, launcher)`.
/// Used by `cai harnesses --check`, which reports every such card.
pub fn missing_launchers(
    cards: &[HarnessCard],
    config_dirs: &BTreeMap<String, PathBuf>,
    path_var: Option<&str>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for card in cards {
        let name = card_launcher(card);
        if resolve_launcher(&name, config_dirs, path_var).is_none() {
            out.push((card.harness.clone(), name));
        }
    }
    out
}

fn reject_secret_like(harness: &str, launch: &str, arg: &str) -> Result<()> {
    let lower = arg.to_ascii_lowercase();
    for marker in [
        "sk-",
        "xai-",
        "ghp_",
        "github_pat_",
        "bearer ",
        "--api-key",
        "--token",
        "password",
    ] {
        if lower.contains(marker) && !arg.contains('{') {
            bail!(
                "harness card {harness}: launch {launch}: argv looks like it holds a key (cards never hold a key)"
            );
        }
    }
    if arg.len() > 40
        && !arg.contains('{')
        && !arg.contains(' ')
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        && arg.contains('-')
        && arg.bytes().filter(|b| b.is_ascii_hexdigit()).count() > 30
    {
        // Long hex-ish constants are not expected in launcher argv; refuse conservatively.
        bail!(
            "harness card {harness}: launch {launch}: argv looks like it holds a key (cards never hold a key)"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_exe(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn launcher_resolution_uses_config_dirs_then_path_and_rejects_relative() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = dir.path().join("launchers-x");
        let exe = cfg_dir.join("claude-fla");
        write_exe(&exe);
        let mut dirs = BTreeMap::new();
        dirs.insert("claude-fla".to_string(), cfg_dir.clone());
        assert_eq!(
            resolve_launcher("claude-fla", &dirs, Some("")),
            Some(exe.clone())
        );
        // a name no machine has: this one looks at the real PATH
        assert_eq!(
            resolve_launcher("no-such-launcher", &BTreeMap::new(), None),
            None
        );
        let path_dir = dir.path().join("bin");
        write_exe(&path_dir.join("claude-fla"));
        assert_eq!(
            resolve_launcher(
                "claude-fla",
                &BTreeMap::new(),
                Some(path_dir.to_str().unwrap())
            ),
            Some(path_dir.join("claude-fla"))
        );
        // names with a slash never resolve (names only, never paths)
        assert_eq!(
            resolve_launcher("sub/claude-fla", &dirs, Some(path_dir.to_str().unwrap())),
            None
        );
        // config file: absolute dirs only
        let cfg = dir.path().join("launchers.toml");
        std::fs::write(&cfg, "claude-fla = \"relative/dir\"\n").unwrap();
        assert!(load_launcher_dirs(&cfg).is_err());
        std::fs::write(&cfg, format!("claude-fla = \"{}\"\n", cfg_dir.display())).unwrap();
        assert_eq!(load_launcher_dirs(&cfg).unwrap()["claude-fla"], cfg_dir);
        // missing file = empty map
        assert!(
            load_launcher_dirs(&dir.path().join("nope.toml"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn reject_secret_like_refuses_key_like_argv() {
        assert!(reject_secret_like("h", "l", "--api-key=sk-secretvalue").is_err());
        assert!(reject_secret_like("h", "l", "bearer abcdef").is_err());
        assert!(reject_secret_like("h", "l", "--model").is_ok());
        assert!(reject_secret_like("h", "l", "{model}").is_ok());
    }
}
