//! Records the git commit the app is built from (`NZBSWEEPER_COMMIT`, shown in the about dialog).
//! Windows only: embeds the app icon and version info in nzbsweeper.exe, so Explorer, the taskbar
//! and the installer's .nzb association show it. Needs rc.exe (MSVC) or windres (MinGW).

fn main() {
    const ICON: &str = "../../packaging/icons/nzbsweeper.ico";
    println!("cargo:rerun-if-changed={ICON}");
    record_commit();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon(ICON).set("ProductName", "NZBsweeper").set("FileDescription", "NZBsweeper");
    if let Err(e) = resource.compile() {
        // A missing resource compiler only costs the icon; don't fail the build over it.
        println!("cargo:warning=building without the Windows icon and version resource: {e}");
    }
}

/// The short hash of HEAD, or "unknown" when not built from a git checkout (a source tarball).
/// A container build copies the sources without .git, so it passes the host's hash in NZBSWEEPER_COMMIT.
fn record_commit() {
    println!("cargo:rerun-if-env-changed=NZBSWEEPER_COMMIT");
    if let Ok(commit) = std::env::var("NZBSWEEPER_COMMIT")
        && !commit.trim().is_empty()
    {
        println!("cargo:rustc-env=NZBSWEEPER_COMMIT={}", commit.trim());
        return;
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=NZBSWEEPER_COMMIT={commit}");
    // Rebuild when HEAD moves: a checkout changes HEAD, a commit changes the branch's ref.
    if let Some(head) = git(&["rev-parse", "--path-format=absolute", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(reference) = git(&["rev-parse", "--path-format=absolute", "--git-path", &branch])
    {
        println!("cargo:rerun-if-changed={reference}");
    }
    // Only when it exists: Cargo reruns a script on every build while a watched file is missing.
    if let Some(packed) = git(&["rev-parse", "--path-format=absolute", "--git-path", "packed-refs"])
        && std::path::Path::new(&packed).exists()
    {
        println!("cargo:rerun-if-changed={packed}");
    }
}
