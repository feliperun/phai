//! `phai serve install` / `uninstall` — run the web app at login (macOS).
//!
//! One flavor (ADR-0044): a launchd *agent* in the `gui/<uid>` domain, serving
//! on port 4317 as the logged-in user. No root, no admin prompt, so the owner
//! (or an agent acting for them) can install, restart and remove it at will.
//! Ports below 1024 are refused: a user agent cannot bind them.
//!
//! Artifacts owned by these commands:
//!
//! 1. **launchd agent** — launchd keeps `phai serve` alive (RunAtLoad +
//!    KeepAlive) and restarts it across crashes and reboots. The plist points
//!    at the absolute path of the current binary; the self-updater replaces
//!    that path atomically, so it always starts whatever version is installed.
//!    A custom `PHAI_CONFIG_DIR`/`FINANCE_OS_*` in effect at install time is
//!    captured into the plist so the service serves the same store the user
//!    installed from.
//! 2. **Launcher app** `~/Applications/Phai.app`. On the default port this is
//!    the **native desktop app** — a chromeless Pake/Tauri WKWebView shell
//!    downloaded from the release (ADR-0039), baked to
//!    `http://localhost:4317`, with its own window and Dock icon, no browser
//!    involved. On other ports — or if the download fails — it falls back to a
//!    minimal bundle whose executable opens the web app in a Chromium `--app`
//!    window / the default browser. Either way the launchd service is already
//!    running, so clicking the φ icon just opens the app.

use anyhow::{bail, Context, Result};
use clap::Args;
use std::path::{Path, PathBuf};
use std::process::Command;

const AGENT_LABEL: &str = "run.phai.serve";
const ICON_BYTES: &[u8] = include_bytes!("../assets/Phai.icns");

/// The root LaunchDaemon that releases up to 6.0 installed on port 80. Never
/// written anymore; `install` only checks for a leftover one.
const LEGACY_ROOT_DAEMON_PLIST: &str = "/Library/LaunchDaemons/run.phai.serve.plist";

/// The port `phai serve` uses by default, and the one the native desktop app
/// (ADR-0039) is baked to open. Unprivileged on purpose (ADR-0044).
pub const DEFAULT_PORT: u16 = 4317;

#[derive(Args, Debug)]
pub struct InstallArgs {
    /// Port the service serves on (1024 or above). The desktop app opens the
    /// default one; any other port gets a launcher that opens the browser.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    pub port: u16,
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

fn agent_plist_path() -> Result<PathBuf> {
    Ok(home()?.join("Library/LaunchAgents/run.phai.serve.plist"))
}

fn app_bundle_path() -> Result<PathBuf> {
    Ok(home()?.join("Applications/Phai.app"))
}

fn log_path() -> Result<PathBuf> {
    Ok(home()?.join("Library/Logs/phai/serve.log"))
}

/// The URL the launcher opens.
fn app_url(port: u16) -> String {
    format!("http://localhost:{port}/")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Config-dir env vars worth freezing into the agent, if set right now.
fn captured_env() -> Vec<(String, String)> {
    [
        "PHAI_CONFIG_DIR",
        "FINANCE_OS_CONFIG_DIR",
        "FINANCE_OS_DATA_DIR",
    ]
    .into_iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
    .collect()
}

/// `<key>EnvironmentVariables</key>` block, or empty when nothing is captured.
fn env_block(env: &[(String, String)]) -> String {
    if env.is_empty() {
        return String::new();
    }
    let entries: String = env
        .iter()
        .map(|(k, v)| {
            format!(
                "\n      <key>{}</key>\n      <string>{}</string>",
                xml_escape(k),
                xml_escape(v)
            )
        })
        .collect();
    format!("\n    <key>EnvironmentVariables</key>\n    <dict>{entries}\n    </dict>")
}

/// launchd property list for the serve agent (user domain).
fn agent_plist(exe: &Path, port: u16, log: &Path, env: &[(String, String)]) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
      <string>{exe}</string>
      <string>serve</string>
      <string>--port</string>
      <string>{port}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>{env_block}
  </dict>
</plist>
"#,
        label = AGENT_LABEL,
        exe = xml_escape(&exe.display().to_string()),
        port = port,
        log = xml_escape(&log.display().to_string()),
        env_block = env_block(env),
    )
}

/// Info.plist for the launcher bundle.
fn app_info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>CFBundleName</key>
    <string>Phai</string>
    <key>CFBundleDisplayName</key>
    <string>Phai</string>
    <key>CFBundleIdentifier</key>
    <string>run.phai.launcher</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>phai-open</string>
    <key>CFBundleIconFile</key>
    <string>Phai</string>
  </dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// The bundle "binary": a shell launcher that opens the app URL and exits.
///
/// Tries a Chromium-family browser in `--app` mode first, so clicking the Dock
/// icon opens a chromeless, desktop-app-style window (own icon, no tabs or
/// address bar) against the already-running launchd service. `open -na` exits
/// non-zero when the app bundle is missing, so we fall through to the next
/// candidate and finally to the default browser (`open <url>`).
fn app_launcher_script(url: &str) -> String {
    format!(
        "#!/bin/sh\n\
         url=\"{url}\"\n\
         for app in \"Google Chrome\" \"Microsoft Edge\" \"Brave Browser\" \"Chromium\"; do\n\
         \tif open -na \"$app\" --args --app=\"$url\" >/dev/null 2>&1; then\n\
         \t\texit 0\n\
         \tfi\n\
         done\n\
         exec /usr/bin/open \"$url\"\n"
    )
}

fn launchctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("launchctl")
        .args(args)
        .output()
        .context("failed to run launchctl")
}

fn gui_domain() -> String {
    // launchd user-session domain. `id -u` equivalent without a libc dep.
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "501".to_string());
    format!("gui/{uid}")
}

fn write_app_bundle(port: u16) -> Result<PathBuf> {
    let bundle = app_bundle_path()?;
    let contents = bundle.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    std::fs::create_dir_all(&macos)?;
    std::fs::create_dir_all(&resources)?;
    std::fs::write(contents.join("Info.plist"), app_info_plist())?;
    std::fs::write(resources.join("Phai.icns"), ICON_BYTES)?;
    let launcher = macos.join("phai-open");
    std::fs::write(&launcher, app_launcher_script(&app_url(port)))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))?;
    }
    // Nudge LaunchServices/Finder to pick up the (possibly new) icon.
    let _ = Command::new("touch").arg(&bundle).output();
    Ok(bundle)
}

/// Install the clickable launcher for `port`. On the default port
/// this fetches the native Pake/Tauri app
/// (ADR-0039) from the matching release; on any other port — or if the download
/// fails — it falls back to the browser launcher bundle, which adapts to the
/// actual port.
fn install_launcher(port: u16) -> Result<PathBuf> {
    if port == DEFAULT_PORT {
        match install_desktop_app() {
            Ok(bundle) => return Ok(bundle),
            Err(e) => eprintln!(
                "   (não consegui instalar o app desktop nativo: {e};\n\
                 \x20   usando o launcher de browser)"
            ),
        }
    }
    write_app_bundle(port)
}

/// Download the native desktop app (`Phai.app.zip`) from the GitHub release and
/// extract it into `~/Applications`, replacing any previous bundle. Tries the
/// running binary's own version tag first, then `latest`. The app is a
/// chromeless WKWebView shell baked to `http://localhost:4317` (ADR-0044),
/// independent of the CLI version, so `latest` is a safe fallback.
fn install_desktop_app() -> Result<PathBuf> {
    let bundle = app_bundle_path()?;
    let apps_dir = bundle
        .parent()
        .context("app bundle path has no parent")?
        .to_path_buf();
    std::fs::create_dir_all(&apps_dir)?;

    let version = env!("CARGO_PKG_VERSION");
    let zip = std::env::temp_dir().join("phai-desktop-app.zip");
    let urls = [
        format!(
            "{}/releases/download/v{version}/Phai.app.zip",
            crate::update::REPO_URL
        ),
        format!(
            "{}/releases/latest/download/Phai.app.zip",
            crate::update::REPO_URL
        ),
    ];
    if !urls.iter().any(|url| download_file(url, &zip).is_ok()) {
        bail!("could not download Phai.app.zip from the release");
    }

    // Replace any previous bundle, then extract the fresh one.
    let _ = std::fs::remove_dir_all(&bundle);
    let out = Command::new("ditto")
        .args([
            "-x",
            "-k",
            &zip.display().to_string(),
            &apps_dir.display().to_string(),
        ])
        .output()
        .context("failed to run ditto")?;
    let _ = std::fs::remove_file(&zip);
    if !out.status.success() {
        bail!(
            "ditto extract failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    if !bundle.exists() {
        bail!(
            "Phai.app missing after extracting into {}",
            apps_dir.display()
        );
    }
    // Nudge LaunchServices to register the (possibly updated) bundle + icon.
    let _ = Command::new("touch").arg(&bundle).output();
    Ok(bundle)
}

/// Download `url` to `dest` with curl (follows redirects, fails on HTTP error).
/// Verifies the result is non-empty. curl is always present on macOS.
fn download_file(url: &str, dest: &Path) -> Result<()> {
    let out = Command::new("curl")
        .args(["-fsSL", "-o", &dest.display().to_string(), url])
        .output()
        .context("failed to run curl")?;
    if !out.status.success() {
        bail!(
            "curl failed for {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let non_empty = std::fs::metadata(dest)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if !non_empty {
        bail!("downloaded file is empty: {}", dest.display());
    }
    Ok(())
}

fn dock_plist() -> Result<PathBuf> {
    Ok(home()?.join("Library/Preferences/com.apple.dock.plist"))
}

/// One `persistent-apps` array entry pointing at `bundle`. `_CFURLStringType`
/// `0` is an absolute path; macOS rewrites it to a `file://` URL on read, so
/// [`dock_already_pins`] matches by path substring rather than exact value.
fn dock_tile_entry(bundle: &Path) -> String {
    format!(
        "<dict><key>tile-data</key><dict><key>file-data</key><dict>\
         <key>_CFURLString</key><string>{}</string>\
         <key>_CFURLStringType</key><integer>0</integer>\
         </dict></dict></dict>",
        xml_escape(&bundle.display().to_string())
    )
}

/// True when a `defaults read … persistent-apps` dump already lists `bundle`.
/// Matched on the absolute path, which survives macOS rewriting it into a
/// `file://` URL (the URL still contains the path).
fn dock_already_pins(defaults_dump: &str, bundle: &Path) -> bool {
    defaults_dump.contains(&bundle.display().to_string())
}

/// Add `bundle` to the Dock (idempotent). Returns `true` if a tile was added,
/// `false` if it was already pinned. Best-effort: the Dock is a convenience,
/// never a reason to fail the install.
fn pin_to_dock(bundle: &Path) -> Result<bool> {
    let dump = Command::new("defaults")
        .args(["read", "com.apple.dock", "persistent-apps"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if dock_already_pins(&dump, bundle) {
        return Ok(false);
    }
    let add = Command::new("defaults")
        .args([
            "write",
            "com.apple.dock",
            "persistent-apps",
            "-array-add",
            &dock_tile_entry(bundle),
        ])
        .output()
        .context("failed to run defaults write for the Dock")?;
    if !add.status.success() {
        bail!(
            "defaults write failed: {}",
            String::from_utf8_lossy(&add.stderr).trim()
        );
    }
    let _ = Command::new("killall").arg("Dock").output();
    Ok(true)
}

/// Remove every Dock tile pointing at `bundle`. Best-effort and never fails the
/// uninstall — a leftover tile is a cosmetic annoyance the user can drag out.
/// Returns `true` if at least one tile was removed.
fn unpin_from_dock(bundle: &Path) -> Result<bool> {
    let needle = bundle.display().to_string();
    let plist = dock_plist()?;
    let plist_str = plist.display().to_string();
    // Flush the cfprefs cache to disk so PlistBuddy reads the live array.
    let _ = Command::new("defaults")
        .args(["read", "com.apple.dock", "persistent-apps"])
        .output();
    let mut matching = Vec::new();
    let mut index = 0;
    loop {
        let probe = Command::new("/usr/libexec/PlistBuddy")
            .args([
                "-c",
                &format!("Print persistent-apps:{index}:tile-data:file-data:_CFURLString"),
                &plist_str,
            ])
            .output();
        match probe {
            Ok(out) if out.status.success() => {
                if String::from_utf8_lossy(&out.stdout).contains(&needle) {
                    matching.push(index);
                }
                index += 1;
            }
            // Index out of range (or PlistBuddy missing) → end of the array.
            _ => break,
        }
    }
    if matching.is_empty() {
        return Ok(false);
    }
    // Delete from the tail so earlier indices stay valid as the array shrinks.
    for idx in matching.iter().rev() {
        let _ = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", &format!("Delete persistent-apps:{idx}"), &plist_str])
            .output();
    }
    // Reload the edited prefs and redraw the Dock.
    let _ = Command::new("killall").arg("cfprefsd").output();
    let _ = Command::new("killall").arg("Dock").output();
    Ok(true)
}

pub fn install(args: InstallArgs) -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("phai serve install is macOS-only for now (launchd)");
    }
    let port = args.port;
    ensure_unprivileged(port)?;
    let exe = std::env::current_exe().context("cannot resolve current executable")?;
    let plist_path = agent_plist_path()?;
    let log = log_path()?;
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(parent) = plist_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let env = captured_env();
    std::fs::write(&plist_path, agent_plist(&exe, port, &log, &env))
        .with_context(|| format!("failed to write {}", plist_path.display()))?;

    // Idempotent (re)load: boot out any previous instance, then bootstrap.
    let domain = gui_domain();
    let _ = launchctl(&["bootout", &format!("{domain}/{AGENT_LABEL}")]);
    let boot = launchctl(&["bootstrap", &domain, &plist_path.display().to_string()])?;
    if !boot.status.success() {
        bail!(
            "launchctl bootstrap failed: {}",
            String::from_utf8_lossy(&boot.stderr).trim()
        );
    }

    let bundle = install_launcher(port)?;
    let url = app_url(port);

    println!("✅ launchd agent installed: {}", plist_path.display());
    println!("   serving {url} at login (logs: {})", log.display());
    println!("✅ launcher app: {}", bundle.display());
    match pin_to_dock(&bundle) {
        Ok(true) => println!("   pinned to the Dock — click the φ icon to open it."),
        Ok(false) => println!("   already in the Dock — click the φ icon to open it."),
        Err(e) => println!(
            "   (couldn't pin to the Dock automatically: {e} — drag {} there yourself)",
            bundle.display()
        ),
    }
    if !env.is_empty() {
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        println!("   captured into the agent: {}", keys.join(", "));
    }
    if let Some(notice) = legacy_daemon_notice(Path::new(LEGACY_ROOT_DAEMON_PLIST)) {
        eprintln!("{notice}");
    }
    Ok(())
}

/// A launchd user agent cannot bind ports below 1024; it would crash-loop with
/// `Permission denied`, so refuse before writing the plist.
fn ensure_unprivileged(port: u16) -> Result<()> {
    if port < 1024 {
        bail!("port {port} needs root; pick 1024 or above (default {DEFAULT_PORT})");
    }
    Ok(())
}

/// What to tell a machine that still has the old root daemon: it would keep
/// serving a second, stale copy of phai on port 80.
fn legacy_daemon_notice(plist: &Path) -> Option<String> {
    plist.exists().then(|| {
        format!(
            "⚠️  an old root daemon is still installed. Remove it with:\n   \
             sudo launchctl bootout system/{AGENT_LABEL}; sudo rm {}",
            plist.display()
        )
    })
}

pub fn uninstall() -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("phai serve uninstall is macOS-only for now (launchd)");
    }
    let plist_path = agent_plist_path()?;
    let _ = launchctl(&["bootout", &format!("{}/{AGENT_LABEL}", gui_domain())]);
    let mut removed = Vec::new();
    if plist_path.exists() {
        std::fs::remove_file(&plist_path)
            .with_context(|| format!("failed to remove {}", plist_path.display()))?;
        removed.push(plist_path.display().to_string());
    }
    remove_launcher_bundle(&mut removed)?;
    report_removed(removed, "agent and launcher");
    Ok(())
}

fn remove_launcher_bundle(removed: &mut Vec<String>) -> Result<()> {
    let bundle = app_bundle_path()?;
    // Drop the Dock tile before the bundle so it never lingers as a broken icon.
    if let Ok(true) = unpin_from_dock(&bundle) {
        removed.push(format!("{} (Dock tile)", bundle.display()));
    }
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle)
            .with_context(|| format!("failed to remove {}", bundle.display()))?;
        removed.push(bundle.display().to_string());
    }
    Ok(())
}

fn report_removed(removed: Vec<String>, what: &str) {
    if removed.is_empty() {
        println!("nothing to remove — {what} were not installed.");
    } else {
        for r in removed {
            println!("removed {r}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_plist_carries_exe_port_logs_and_env() {
        let plist = agent_plist(
            Path::new("/Users/alex/.local/bin/phai"),
            4321,
            Path::new("/Users/alex/Library/Logs/phai/serve.log"),
            &[("PHAI_CONFIG_DIR".into(), "/Users/alex/cfg".into())],
        );
        assert!(plist.contains("<string>run.phai.serve</string>"));
        assert!(plist.contains("<string>/Users/alex/.local/bin/phai</string>"));
        assert!(plist.contains("<string>serve</string>"));
        assert!(plist.contains("<string>4321</string>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("serve.log"));
        assert!(plist.contains("<key>PHAI_CONFIG_DIR</key>"));
        assert!(plist.contains("<string>/Users/alex/cfg</string>"));
    }

    #[test]
    fn agent_plist_omits_env_block_when_nothing_captured() {
        let plist = agent_plist(
            Path::new("/usr/local/bin/phai"),
            4317,
            Path::new("/tmp/serve.log"),
            &[],
        );
        assert!(!plist.contains("EnvironmentVariables"));
    }

    #[test]
    fn plist_escapes_xml_sensitive_paths() {
        let plist = agent_plist(
            Path::new("/Users/a&b/phai"),
            4317,
            Path::new("/tmp/serve.log"),
            &[],
        );
        assert!(plist.contains("/Users/a&amp;b/phai"));
        assert!(!plist.contains("a&b"));
    }

    #[test]
    fn launcher_opens_the_app_on_its_port() {
        assert_eq!(app_url(4317), "http://localhost:4317/");
        let script = app_launcher_script(&app_url(4317));
        assert!(script.starts_with("#!/bin/sh\n"));
        // App-mode first: chromeless Chromium window against the running service.
        assert!(script.contains("--app=\"$url\""));
        assert!(script.contains("\"Google Chrome\""));
        // …then fall back to the default browser.
        assert!(script.contains("exec /usr/bin/open \"$url\""));
        assert!(script.contains("url=\"http://localhost:4317/\""));
    }

    #[test]
    fn info_plist_names_the_bundle_and_icon() {
        let info = app_info_plist();
        assert!(info.contains("<string>run.phai.launcher</string>"));
        assert!(info.contains("<string>phai-open</string>"));
        assert!(info.contains("<key>CFBundleIconFile</key>"));
        assert!(info.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn icon_asset_is_a_real_icns() {
        // "icns" magic + non-trivial size — guards against a corrupted asset.
        assert_eq!(&ICON_BYTES[..4], b"icns");
        assert!(ICON_BYTES.len() > 50_000);
    }

    #[test]
    fn dock_tile_entry_points_at_the_bundle() {
        let entry = dock_tile_entry(Path::new("/Users/alex/Applications/Phai.app"));
        assert!(entry.contains("<key>_CFURLString</key>"));
        assert!(entry.contains("<string>/Users/alex/Applications/Phai.app</string>"));
        assert!(entry.contains("<key>_CFURLStringType</key>"));
        assert!(entry.contains("<integer>0</integer>"));
    }

    #[test]
    fn dock_tile_entry_escapes_xml_in_path() {
        let entry = dock_tile_entry(Path::new("/Users/a&b/Applications/Phai.app"));
        assert!(entry.contains("/Users/a&amp;b/Applications/Phai.app"));
        assert!(!entry.contains("a&b"));
    }

    #[test]
    fn dock_already_pins_matches_file_url_form() {
        // macOS rewrites the stored path into a file:// URL; the path substring
        // still matches.
        let dump = r#"(
            { "tile-data" = { "file-data" = {
                "_CFURLString" = "file:///Users/alex/Applications/Phai.app/"; }; }; }
        )"#;
        let bundle = Path::new("/Users/alex/Applications/Phai.app");
        assert!(dock_already_pins(dump, bundle));
    }

    #[test]
    fn dock_already_pins_is_false_when_absent() {
        let dump = r#"( { "tile-data" = { "file-data" = {
            "_CFURLString" = "file:///Applications/Safari.app/"; }; }; } )"#;
        assert!(!dock_already_pins(
            dump,
            Path::new("/Users/alex/Applications/Phai.app")
        ));
    }

    #[test]
    fn install_refuses_ports_that_need_root() {
        assert!(ensure_unprivileged(80).is_err());
        assert!(ensure_unprivileged(1023).is_err());
        assert!(ensure_unprivileged(1024).is_ok());
        assert!(ensure_unprivileged(DEFAULT_PORT).is_ok());
    }

    #[test]
    fn leftover_root_daemon_is_reported_with_the_way_to_remove_it() {
        let dir = tempfile::tempdir().unwrap();
        let plist = dir.path().join("run.phai.serve.plist");
        assert!(legacy_daemon_notice(&plist).is_none());

        std::fs::write(&plist, "").unwrap();
        let notice = legacy_daemon_notice(&plist).unwrap();
        assert!(notice.contains("launchctl bootout system/run.phai.serve"));
        assert!(notice.contains(&plist.display().to_string()));
    }

    #[test]
    fn desktop_build_script_opens_the_default_port() {
        let script = include_str!("../../../scripts/build-desktop-app.sh");
        assert!(script.contains(&format!(":-http://localhost:{DEFAULT_PORT}}}")));
    }
}
