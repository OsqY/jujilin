use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

#[derive(Debug, Clone)]
pub struct InstallResult {
    pub target_path: PathBuf,
    pub copied: bool,
    pub path_updated: bool,
    pub path_note: String,
}

/// Detect whether the process was double-clicked from Windows Explorer
/// (i.e. Windows spawned a brand-new console attached only to this process).
#[cfg(target_os = "windows")]
pub fn launched_from_explorer() -> bool {
    unsafe extern "system" {
        fn GetConsoleProcessList(lpdw_process_list: *mut u32, dw_process_count: u32) -> u32;
    }
    let mut pids = [0u32; 4];
    let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    count == 1
}

#[cfg(not(target_os = "windows"))]
pub fn launched_from_explorer() -> bool {
    false
}

pub fn default_install_dir() -> Result<PathBuf> {
    if cfg!(target_os = "windows") {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local).join("jujilin").join("bin"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return Ok(PathBuf::from(profile).join(".local").join("bin"));
        }
        anyhow::bail!("Could not determine LOCALAPPDATA or USERPROFILE directory.");
    }

    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".local").join("bin"));
    }
    anyhow::bail!("Could not determine HOME directory.");
}

fn binary_filename() -> &'static str {
    if cfg!(target_os = "windows") {
        "jujilin.exe"
    } else {
        "jujilin"
    }
}

/// Copy the currently running binary to `target_dir` and (on Windows) register it on User PATH.
pub fn install_self(target_dir: Option<&Path>) -> Result<InstallResult> {
    let dir = match target_dir {
        Some(p) => p.to_path_buf(),
        None => default_install_dir()?,
    };
    fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create install directory {}", dir.display()))?;

    let src = std::env::current_exe().context("Failed to locate current executable")?;
    let dst = dir.join(binary_filename());

    let same_file = match (fs::canonicalize(&src), fs::canonicalize(&dst)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };

    let copied = if same_file {
        false
    } else {
        fs::copy(&src, &dst)
            .with_context(|| format!("Failed to copy {} to {}", src.display(), dst.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(mut perms) = fs::metadata(&dst).map(|m| m.permissions()) {
                perms.set_mode(0o755);
                let _ = fs::set_permissions(&dst, perms);
            }
        }
        true
    };

    let (path_updated, path_note) = ensure_user_path(&dir);

    Ok(InstallResult {
        target_path: dst,
        copied,
        path_updated,
        path_note,
    })
}

#[cfg(target_os = "windows")]
fn ensure_user_path(dir: &Path) -> (bool, String) {
    use std::process::Command;

    let dir_str = dir.to_string_lossy().to_string();
    let script = r#"
$dir = $env:JUJILIN_INSTALL_DIR.TrimEnd('\')
$current = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($null -eq $current) { $current = '' }
$parts = $current -split ';' | Where-Object { $_ -ne '' }
$exists = $parts | Where-Object { $_.TrimEnd('\').ToLowerInvariant() -eq $dir.ToLowerInvariant() }
if ($exists) {
  Write-Output 'ALREADY'
} else {
  $updated = if ($current -eq '') { $dir } else { ($parts + $dir) -join ';' }
  [Environment]::SetEnvironmentVariable('Path', $updated, 'User')
  Write-Output 'ADDED'
}
"#;
    match Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .env("JUJILIN_INSTALL_DIR", &dir_str)
        .output()
    {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if stdout.contains("ADDED") {
                (true, format!("Added {dir_str} to your User PATH."))
            } else {
                (false, format!("{dir_str} is already in your User PATH."))
            }
        }
        Ok(out) => (
            false,
            format!(
                "Could not update User PATH automatically ({}). Add {dir_str} manually.",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ),
        Err(e) => (
            false,
            format!("Could not run PowerShell to update PATH ({e}). Add {dir_str} manually."),
        ),
    }
}

#[cfg(not(target_os = "windows"))]
fn ensure_user_path(dir: &Path) -> (bool, String) {
    let dir_str = dir.to_string_lossy();
    let in_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|entry| entry == dir))
        .unwrap_or(false);
    if in_path {
        (false, format!("{dir_str} is already on your PATH."))
    } else {
        (
            false,
            format!("Add `export PATH=\"{dir_str}:$PATH\"` to your shell profile."),
        )
    }
}

/// Interactive console installer shown when a user double-clicks `jujilin.exe` in Windows Explorer.
pub fn run_interactive_explorer_installer() -> i32 {
    println!("================================================================");
    println!(
        "  jujilin v{} — Verification & Change-Control Harness",
        env!("CARGO_PKG_VERSION")
    );
    println!("================================================================");
    println!();
    println!("jujilin is a command-line tool designed for coding agents.");

    let default_dir = match default_install_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            pause_before_exit();
            return 1;
        }
    };

    print!(
        "\nInstall jujilin to {}\nand add it to your user PATH? [Y/n]: ",
        default_dir.display()
    );
    let _ = io::stdout().flush();

    let mut answer = String::new();
    let _ = io::stdin().read_line(&mut answer);
    let trimmed = answer.trim().to_ascii_lowercase();

    let code = if trimmed.is_empty() || trimmed == "y" || trimmed == "yes" {
        match install_self(Some(&default_dir)) {
            Ok(res) => {
                println!();
                if res.copied {
                    println!("[OK] Installed: {}", res.target_path.display());
                } else {
                    println!("[OK] Already running from: {}", res.target_path.display());
                }
                println!("[OK] {}", res.path_note);
                println!();
                println!("Quick Start (open a NEW terminal window):");
                println!("  jujilin --version");
                println!("  cd path\\to\\your-project");
                println!("  jujilin setup --adapter all --local-only");
                println!("  jujilin doctor");
                0
            }
            Err(e) => {
                eprintln!("\n[FAIL] Installation failed: {e:#}");
                1
            }
        }
    } else {
        println!("\nSkipped install. Run `jujilin --help` from CMD or PowerShell to use it.");
        0
    };

    pause_before_exit();
    code
}

fn pause_before_exit() {
    print!("\nPress Enter to close this window...");
    let _ = io::stdout().flush();
    let mut buf = String::new();
    let _ = io::stdin().read_line(&mut buf);
}
