//! Only installed after a user toggles Start at login.
#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, ensure};
#[cfg(unix)]
use skyhand_core::APP_ID;
#[cfg(unix)]
use std::fs;
#[cfg(any(target_os = "macos", windows))]
use std::process::Command;

#[cfg(any(target_os = "linux", all(test, unix)))]
fn desktop_entry(exe: &std::path::Path) -> Result<String> {
    let path = exe.to_str().filter(|path| {
        // Prevent desktop-entry field expansion, escaping or additional keys.
        !path.contains(['%', '"', '\\', '$', '`']) && !path.chars().any(char::is_control)
    });
    ensure!(
        exe.is_absolute() && path.is_some(),
        "Cannot register this executable path for autostart"
    );
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Skyhand Agent\nExec=\"{}\" __daemon\nTerminal=false\n",
        path.unwrap()
    ))
}

#[cfg(target_os = "linux")]
pub fn install(on: bool) -> Result<()> {
    let dir = dirs::config_dir()
        .context("Configuration directory unavailable")?
        .join("autostart");
    let path = dir.join(format!("{APP_ID}.agent.desktop"));
    if on {
        let entry = desktop_entry(&std::env::current_exe()?)?;
        fs::create_dir_all(&dir)?;
        fs::write(path, entry)?;
    } else if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn quoted_desktop_entry() {
    use std::path::Path;
    let entry = desktop_entry(Path::new("/opt/Skyhand app/skyhand-app")).unwrap();
    assert!(entry.contains("Exec=\"/opt/Skyhand app/skyhand-app\" __daemon\n"));
    for path in ["relative", "/bad\nExec=bad", "/bad\"args", "/bad%u"] {
        assert!(desktop_entry(Path::new(path)).is_err());
    }
}

#[cfg(target_os = "macos")]
pub fn install(on: bool) -> Result<()> {
    let dir = dirs::home_dir()
        .context("Home unavailable")?
        .join("Library/LaunchAgents");
    let label = format!("{APP_ID}.agent");
    let path = dir.join(format!("{label}.plist"));
    let uid = String::from_utf8(Command::new("/usr/bin/id").arg("-u").output()?.stdout)?;
    let domain = format!("gui/{}", uid.trim());
    if !on {
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", &format!("{domain}/{label}")])
            .status();
        if path.exists() {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    fs::create_dir_all(&dir)?;
    let exe = std::env::current_exe()?
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array><string>{exe}</string><string>__daemon</string></array>
<key>KeepAlive</key><true/><key>RunAtLoad</key><true/><key>ThrottleInterval</key><integer>10</integer></dict></plist>"#
    );
    fs::write(&path, plist)?;
    ensure!(
        Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&path)
            .status()?
            .success(),
        "Invalid LaunchAgent"
    );
    Ok(())
}
#[cfg(windows)]
pub fn install(on: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new("schtasks.exe");
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x08000000);
    if on {
        let raw = Command::new("whoami.exe")
            .creation_flags(0x08000000)
            .args(["/user", "/fo", "csv", "/nh"])
            .output()?;
        let csv = String::from_utf8_lossy(&raw.stdout);
        let sid = csv
            .trim()
            .rsplit(',')
            .next()
            .unwrap_or("")
            .trim_matches('"');
        ensure!(
            sid.starts_with("S-1-") && sid[1..].bytes().all(|b| b == b'-' || b.is_ascii_digit()),
            "Unable to identify Windows user"
        );
        let path = exe
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="user"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>5</Count></RestartOnFailure></Settings>
<Actions Context="user"><Exec><Command>{path}</Command><Arguments>__daemon</Arguments></Exec></Actions></Task>"#
        );
        let file = skyhand_core::store::home()?.join("login.xml");
        std::fs::write(&file, xml)?;
        cmd.args(["/create", "/tn", "SkyhandAgent", "/xml"])
            .arg(file)
            .arg("/f");
    } else {
        cmd.args(["/delete", "/tn", "SkyhandAgent", "/f"]);
    }
    ensure!(cmd.status()?.success(), "Startup task could not be updated");
    Ok(())
}
