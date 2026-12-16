use crate::support::release::installer_installs_a_verified_release_and_refuses_a_bad_checksum;
use anyhow::Result;

#[cfg(unix)]
#[test]
fn install_sh_installs_a_verified_release_and_refuses_a_bad_checksum() -> Result<()> {
    installer_installs_a_verified_release_and_refuses_a_bad_checksum(
        "sh",
        &[],
        "scripts/install.sh",
        "codemap",
    )
}

#[cfg(windows)]
#[test]
fn install_ps1_installs_a_verified_release_and_refuses_a_bad_checksum() -> Result<()> {
    installer_installs_a_verified_release_and_refuses_a_bad_checksum(
        "pwsh",
        &["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"],
        "scripts/install.ps1",
        "codemap.exe",
    )
}
