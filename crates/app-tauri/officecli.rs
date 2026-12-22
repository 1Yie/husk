//! Stage the upstream single-file release before tauri-build copies sidecars.
//! Update the bundled notices in third-party/officecli with the version.
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

const VERSION: &str = "v1.0.165";

// GitHub release asset digests, pinned here rather than trusted at download time.
fn asset(target: &str) -> (&'static str, &'static str) {
    match target {
        "aarch64-apple-darwin" => (
            "officecli-mac-arm64",
            "060994f5833462a78753145f2b882b30edb5a96c7536ef68a5a3b5deada7d393",
        ),
        "x86_64-apple-darwin" => (
            "officecli-mac-x64",
            "1cd125de6270b437439a96ecf1ebab9fa3717171ef46f5288c6080b98ec60de4",
        ),
        "aarch64-unknown-linux-gnu" => (
            "officecli-linux-arm64",
            "c70f153ade9e0a141b5054f6aa9b98b26d2066de121c35da9541cf25f5d30c48",
        ),
        "x86_64-unknown-linux-gnu" => (
            "officecli-linux-x64",
            "cd86f8811322388cbc3790f720aa712271182b467b94b21cc4e32b7d124e9396",
        ),
        "aarch64-pc-windows-msvc" => (
            "officecli-win-arm64.exe",
            "2970f204d7b42a2358a061b532fa53aea740c866f2f62d79a75b235a6e8fc9a2",
        ),
        "x86_64-pc-windows-msvc" => (
            "officecli-win-x64.exe",
            "cd983991c456c820fc85121dabcf4694d58a86a627821cbdde3b4c5452688ed5",
        ),
        _ => panic!("no OfficeCLI asset configured for {target}"),
    }
}

fn verified(path: &Path, expected: &str) -> io::Result<bool> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Ok(false);
    }
    let hash = Sha256::digest(fs::read(path)?);
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect::<String>() == expected)
}

pub fn prepare() -> io::Result<()> {
    let target = std::env::var("TARGET").unwrap();
    let (name, digest) = asset(&target);
    let suffix = if name.ends_with(".exe") { ".exe" } else { "" };
    let dir = Path::new("binaries");
    fs::create_dir_all(dir)?;
    // Tauri re-signs externalBin with hardened runtime and loses the
    // upstream CoreCLR allow-jit entitlement. macOS.files preserves the
    // vendor signature while still installing into Contents/MacOS.
    let macos = target.ends_with("-apple-darwin");
    let path = if macos {
        dir.join("husk-officecli")
    } else {
        dir.join(format!("husk-officecli-{target}{suffix}"))
    };
    println!("cargo:rerun-if-changed={}", path.display());
    if !verified(&path, digest)? {
        let url =
            format!("https://github.com/iOfficeAI/OfficeCLI/releases/download/{VERSION}/{name}");
        let download = tempfile::NamedTempFile::new_in(dir)?;
        let status = Command::new("curl")
            .args([
                "-q",
                "-fsSL",
                "--proto",
                "=https",
                "--retry",
                "2",
                "--max-time",
                "180",
                &url,
            ])
            .stdout(download.as_file().try_clone()?)
            .status()?;
        if !status.success() || !verified(download.path(), digest)? {
            return Err(io::Error::other(format!(
                "could not fetch and verify {url} (expected SHA-256 {digest}). For offline builds place the verified file at {}",
                path.display()
            )));
        }
        download.persist(&path)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata()?.permissions().mode() & 0o777 != 0o755 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        }
    }
    if macos {
        // macOS.files only runs when bundling. Mirror that layout for
        // cargo tauri dev (OUT_DIR = <profile>/build/<package>/out).
        let out = std::env::var_os("OUT_DIR").unwrap();
        let profile = Path::new(&out).ancestors().nth(3).unwrap();
        let dest = profile.join("husk-officecli");
        let staged = tempfile::NamedTempFile::new_in(profile)?;
        fs::copy(&path, staged.path())?;
        staged.persist(dest)?;
    }
    Ok(())
}
