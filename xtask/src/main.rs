//! Build automation.
//!
//! - `cargo xtask dist [--debug]`: build both architectures and stage
//!   everything needed into `dist\whippersnapper\`.
//! - `cargo xtask install`: `dist`, then copy into
//!   `%LOCALAPPDATA%\Programs\Whippersnapper` (stop the app first).
//! - `cargo xtask set-version <x.y.z>`: set the version of every crate, the
//!   application manifest and the lock file.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const X64: &str = "x86_64-pc-windows-msvc";
const X86: &str = "i686-pc-windows-msvc";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn cargo(args: &[&str]) -> Result<(), String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    println!("> cargo {}", args.join(" "));
    let status = Command::new(cargo).args(args).current_dir(root()).status().map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("cargo {} failed", args.join(" "))) }
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()))
}

fn dist(debug: bool) -> Result<PathBuf, String> {
    let profile = if debug { "debug" } else { "release" };
    let mut common: Vec<&str> = vec![];
    if !debug {
        common.push("--release");
    }
    let build = |target: &str, packages: &[&str]| -> Result<(), String> {
        let mut args = vec!["build", "--target", target];
        args.extend(common.iter().copied());
        for p in packages {
            args.push("-p");
            args.push(p);
        }
        cargo(&args)
    };
    build(X64, &["app", "hook", "dpi-probe"])?;
    build(X86, &["hook", "helper32", "dpi-probe"])?;

    let target = root().join("target");
    let x64 = target.join(X64).join(profile);
    let x86 = target.join(X86).join(profile);
    let out = root().join("dist").join("whippersnapper");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    copy(&x64.join("whippersnapper.exe"), &out.join("whippersnapper.exe"))?;
    copy(&x64.join("wsnap_hook.dll"), &out.join("wsnap_hook64.dll"))?;
    copy(&x86.join("wsnap_hook.dll"), &out.join("wsnap_hook32.dll"))?;
    copy(&x86.join("whippersnapper-x86.exe"), &out.join("whippersnapper-x86.exe"))?;
    copy(&root().join("README.md"), &out.join("README.md")).ok();

    let tools = root().join("dist").join("tools");
    std::fs::create_dir_all(&tools).map_err(|e| e.to_string())?;
    copy(&x64.join("dpi-probe.exe"), &tools.join("dpi-probe.exe"))?;
    copy(&x86.join("dpi-probe.exe"), &tools.join("dpi-probe-x86.exe"))?;
    println!("staged {}", out.display());
    Ok(out)
}

fn install() -> Result<(), String> {
    let src = dist(false)?;
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA not set")?;
    let dest = PathBuf::from(base).join("Programs").join("Whippersnapper");
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(&src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let to = dest.join(entry.file_name());
        if std::fs::copy(entry.path(), &to).is_err() {
            // A hook DLL can stay loaded in a process that was dragged
            // recently; a loaded DLL can be renamed but not overwritten.
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            let old = to.with_extension(format!("old-{stamp}"));
            std::fs::rename(&to, &old).map_err(|e| format!("{} is in use ({e}); exit Whippersnapper first", to.display()))?;
            copy(&entry.path(), &to)?;
            println!("note: {} was in use and was renamed to {}", to.display(), old.display());
        }
    }
    println!("installed to {}", dest.display());
    println!("run {}", dest.join("whippersnapper.exe").display());
    Ok(())
}


/// Replaces the text between `marker` and the next `"` in `text`, returning
/// the old value.
fn replace_quoted(text: &mut String, after: usize, marker: &str, value: &str) -> Result<String, String> {
    let start = text[after..].find(marker).ok_or_else(|| format!("`{marker}` not found"))? + after + marker.len();
    let end = text[start..].find('"').ok_or("unterminated string")? + start;
    let old = text[start..end].to_string();
    text.replace_range(start..end, value);
    Ok(old)
}

/// Sets the version of every crate (the workspace version), the application
/// manifest and the lock file.
fn set_version(version: &str) -> Result<(), String> {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.parse::<u16>().is_err()) {
        return Err(format!("version must look like 1.2.3, got `{version}`"));
    }
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()));
    let write = |p: &Path, s: &str| std::fs::write(p, s).map_err(|e| format!("write {}: {e}", p.display()));

    let manifest = root().join("Cargo.toml");
    let mut text = read(&manifest)?;
    let section = text.find("[workspace.package]").ok_or("[workspace.package] not found in Cargo.toml")?;
    let old = replace_quoted(&mut text, section, "version = \"", version)?;
    write(&manifest, &text)?;

    let app_manifest = root().join("assets").join("app.manifest");
    let mut text = read(&app_manifest)?;
    replace_quoted(&mut text, 0, "name=\"Whippersnapper\" version=\"", &format!("{version}.0"))?;
    write(&app_manifest, &text)?;

    cargo(&["update", "--workspace", "--offline"]).or_else(|_| cargo(&["update", "--workspace"]))?;
    println!("version {old} -> {version}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("dist") => dist(args.iter().any(|a| a == "--debug")).map(|_| ()),
        Some("install") => install(),
        Some("set-version") => match args.get(1) {
            Some(v) => set_version(v),
            None => Err("usage: cargo xtask set-version <x.y.z>".into()),
        },
        _ => Err("usage: cargo xtask <dist [--debug] | install | set-version <x.y.z>>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
