fn main() -> anyhow::Result<()> {
    // Without git or a repository, e.g. from a source archive, it still builds.
    let git_hash = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok());
    let git_hash = git_hash.as_deref().and_then(|hash| hash.get(..7));
    println!("cargo:rustc-env=GIT_HASH={}", git_hash.unwrap_or("unknown"));

    let target = std::env::var("CARGO_CFG_TARGET_OS")?;
    if target == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("./static/icon.ico");
        res.compile()?;
    }

    Ok(())
}
