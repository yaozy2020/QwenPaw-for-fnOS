#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetProfile {
    pub platform: &'static str,
    pub arch: &'static str,
    pub elf_machine: u16,
    pub os_min_version: &'static str,
    pub node_platform: &'static str,
    pub python_abi: &'static str,
    pub rust_target: &'static str,
    pub gnu_triplet: &'static str,
}

#[cfg(target_arch = "x86_64")]
pub const CURRENT: TargetProfile = TargetProfile {
    platform: "x86",
    arch: "x86_64",
    elf_machine: 62,
    os_min_version: "1.2.1200",
    node_platform: "linux-x64",
    python_abi: "cp312",
    rust_target: "x86_64-unknown-linux-musl",
    gnu_triplet: "x86_64-linux-gnu",
};

#[cfg(target_arch = "aarch64")]
pub const CURRENT: TargetProfile = TargetProfile {
    platform: "arm",
    arch: "aarch64",
    elf_machine: 183,
    os_min_version: "1.2.1102",
    node_platform: "linux-arm64",
    python_abi: "cp312",
    rust_target: "aarch64-unknown-linux-musl",
    gnu_triplet: "aarch64-linux-gnu",
};

#[cfg(test)]
#[test]
fn compiled_profile_matches_target() {
    assert_eq!(CURRENT.arch, std::env::consts::ARCH);
    assert_eq!(
        CURRENT.rust_target,
        format!("{}-unknown-linux-musl", CURRENT.arch)
    );
    assert_eq!(CURRENT.python_abi, "cp312");
}
