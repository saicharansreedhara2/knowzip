//! The "Create KnowZIP" item in Finder's right-click menu (macOS Quick Actions).
//!
//! A Quick Action is a `.workflow` folder in `~/Library/Services` holding an
//! `Info.plist` that declares the service and a workflow that runs one shell
//! command: `open -b <this app's id> "$@"`. Finder passes the selected files
//! and folders as arguments, and the system hands them to the app exactly like
//! a Dock-icon drop, so no extra code runs inside KnowZIP for this. It is
//! installed only when the user asks, and removed the same way.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const BUNDLE_ID: &str = "app.knowzip.desktop";
pub const MENU_TITLE: &str = "Create KnowZIP";
const FOLDER: &str = "Create KnowZIP.workflow";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The command the workflow runs.
pub fn script() -> String {
    format!("/usr/bin/open -b {BUNDLE_ID} \"$@\"")
}

/// `Contents/Info.plist`: declares the Finder service.
pub fn info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSBackgroundColorName</key>
			<string>background</string>
			<key>NSIconName</key>
			<string>NSActionTemplate</string>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>{MENU_TITLE}</string>
			</dict>
			<key>NSMessage</key>
			<string>runWorkflowAsService</string>
			<key>NSRequiredContext</key>
			<dict>
				<key>NSApplicationIdentifier</key>
				<string>com.apple.finder</string>
			</dict>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.item</string>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#
    )
}

/// `Contents/document.wflow`: one "Run Shell Script" action, input passed as arguments.
pub fn workflow() -> String {
    let script = xml_escape(&script());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AMApplicationBuild</key>
	<string>523</string>
	<key>AMApplicationVersion</key>
	<string>2.10</string>
	<key>AMDocumentVersion</key>
	<string>2</string>
	<key>actions</key>
	<array>
		<dict>
			<key>action</key>
			<dict>
				<key>AMAccepts</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Optional</key>
					<true/>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>AMActionVersion</key>
				<string>2.0.3</string>
				<key>AMApplication</key>
				<array>
					<string>Automator</string>
				</array>
				<key>AMParameterProperties</key>
				<dict>
					<key>COMMAND_STRING</key>
					<dict/>
					<key>CheckedForUserDefaultShell</key>
					<dict/>
					<key>inputMethod</key>
					<dict/>
					<key>shell</key>
					<dict/>
					<key>source</key>
					<dict/>
				</dict>
				<key>AMProvides</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>ActionBundlePath</key>
				<string>/System/Library/Automator/Run Shell Script.action</string>
				<key>ActionName</key>
				<string>Run Shell Script</string>
				<key>ActionParameters</key>
				<dict>
					<key>COMMAND_STRING</key>
					<string>{script}</string>
					<key>CheckedForUserDefaultShell</key>
					<true/>
					<key>inputMethod</key>
					<integer>1</integer>
					<key>shell</key>
					<string>/bin/zsh</string>
					<key>source</key>
					<string></string>
				</dict>
				<key>BundleIdentifier</key>
				<string>com.apple.RunShellScript</string>
				<key>CFBundleVersion</key>
				<string>2.0.3</string>
				<key>CanShowSelectedItemsWhenRun</key>
				<false/>
				<key>CanShowWhenRun</key>
				<true/>
				<key>Category</key>
				<array>
					<string>AMCategoryUtilities</string>
				</array>
				<key>Class Name</key>
				<string>RunShellScriptAction</string>
				<key>InputUUID</key>
				<string>6F1D0C2E-5B5A-4C0B-9E55-3C1F6D7A1001</string>
				<key>Keywords</key>
				<array>
					<string>Shell</string>
					<string>Script</string>
					<string>Command</string>
					<string>Run</string>
					<string>Unix</string>
				</array>
				<key>OutputUUID</key>
				<string>6F1D0C2E-5B5A-4C0B-9E55-3C1F6D7A1002</string>
				<key>UUID</key>
				<string>6F1D0C2E-5B5A-4C0B-9E55-3C1F6D7A1003</string>
				<key>UnlocalizedApplications</key>
				<array>
					<string>Automator</string>
				</array>
			</dict>
			<key>isViewVisible</key>
			<integer>1</integer>
		</dict>
	</array>
	<key>connectors</key>
	<dict/>
	<key>workflowMetaData</key>
	<dict>
		<key>serviceApplicationBundleID</key>
		<string>com.apple.finder</string>
		<key>serviceApplicationPath</key>
		<string>/System/Library/CoreServices/Finder.app</string>
		<key>serviceInputTypeIdentifier</key>
		<string>com.apple.Automator.fileSystemObject</string>
		<key>serviceOutputTypeIdentifier</key>
		<string>com.apple.Automator.nothing</string>
		<key>serviceProcessesInput</key>
		<integer>0</integer>
		<key>workflowTypeIdentifier</key>
		<string>com.apple.Automator.servicesMenu</string>
	</dict>
</dict>
</plist>
"#
    )
}

/// `~/Library/Services`
pub fn services_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Services"))
}

pub fn workflow_path(services: &Path) -> PathBuf {
    services.join(FOLDER)
}

pub fn is_installed(services: &Path) -> bool {
    workflow_path(services).join("Contents/document.wflow").is_file()
}

/// Write the Quick Action into `services`. Replaces an older copy of itself.
pub fn install(services: &Path) -> io::Result<PathBuf> {
    let dir = workflow_path(services);
    let contents = dir.join("Contents");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&contents)?;
    fs::write(contents.join("Info.plist"), info_plist())?;
    fs::write(contents.join("document.wflow"), workflow())?;
    Ok(dir)
}

/// The key macOS uses for this item in its per-service on/off list (the `pbs` preferences).
/// A service without a bundle identifier is recorded with `(null)`.
pub const STATUS_KEY: &str = "(null) - Create KnowZIP - runWorkflowAsService";

/// Switch the item on for Finder's right-click menu. New Quick Actions are otherwise listed but
/// switched off until the person finds System Settings, Privacy and Security, Extensions, Finder.
/// This writes exactly the entry macOS writes when that box is ticked, for this one item only.
/// Best effort: if it fails, the item is still installed and can be ticked by hand.
pub fn enable_in_finder_menu() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/defaults")
            .args(["write", "pbs", "NSServicesStatus", "-dict-add", &format!("\"{STATUS_KEY}\""), "{ presentation_modes = { ContextMenu = 1; FinderPreview = 1; ServicesMenu = 1; TouchBar = 0; }; }"])
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Ask macOS to re-read the Services folders. Without this, a newly added (or removed) Quick
/// Action can stay out of Finder's menu until the next login. Best effort; failure is harmless.
pub fn refresh_system_services() {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/System/Library/CoreServices/pbs").arg("-update").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
}

/// Remove it. Only ever deletes the folder this module created.
pub fn remove(services: &Path) -> io::Result<()> {
    let dir = workflow_path(services);
    if dir.join("Contents/document.wflow").is_file() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_targets_this_app_and_quotes_every_file() {
        assert_eq!(script(), "/usr/bin/open -b app.knowzip.desktop \"$@\"");
        assert!(workflow().contains("-b app.knowzip.desktop &quot;$@&quot;") || workflow().contains("-b app.knowzip.desktop \"$@\""));
    }

    #[test]
    fn install_is_idempotent_and_remove_only_touches_its_own_folder() {
        let d = tempfile::tempdir().unwrap();
        let svc = d.path().join("Services");
        fs::create_dir_all(svc.join("Other.workflow")).unwrap();
        assert!(!is_installed(&svc));
        install(&svc).unwrap();
        install(&svc).unwrap();
        assert!(is_installed(&svc));
        remove(&svc).unwrap();
        assert!(!is_installed(&svc));
        assert!(svc.join("Other.workflow").exists(), "other services are never touched");
        remove(&svc).unwrap(); // removing twice is fine
    }

    /// Manual check (changes your real macOS preference for this one item):
    /// `cargo test -p knowzip-desktop --lib enable_in_finder -- --ignored`
    #[test]
    #[ignore]
    fn enable_in_finder_menu_writes_the_status_entry() {
        assert!(enable_in_finder_menu());
    }

    #[test]
    fn the_status_key_names_the_item_the_way_macos_does() {
        assert_eq!(STATUS_KEY, format!("(null) - {MENU_TITLE} - runWorkflowAsService"));
    }

    /// Manual check: `KZ_INSTALL_TO=/some/dir cargo test -p knowzip-desktop --lib install_to_env -- --ignored`
    #[test]
    #[ignore]
    fn install_to_env_dir() {
        let dir = std::env::var("KZ_INSTALL_TO").expect("set KZ_INSTALL_TO");
        println!("{}", install(Path::new(&dir)).unwrap().display());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_generated_files_are_valid_property_lists() {
        let d = tempfile::tempdir().unwrap();
        let svc = d.path().join("Services");
        let dir = install(&svc).unwrap();
        for f in ["Contents/Info.plist", "Contents/document.wflow"] {
            let out = std::process::Command::new("/usr/bin/plutil").arg("-lint").arg(dir.join(f)).output().unwrap();
            assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stdout));
        }
    }
}
