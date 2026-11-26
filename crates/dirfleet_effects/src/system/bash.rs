//! Explicit script execution through Git for Windows and WSL.
use crate::{child_process, paths::canonical_form};
use dirfleet_core::app::{BashRuntime, BashScript, is_bash_script};
use std::{
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    time::{Duration, Instant},
};

const BASH_ARGS: [&str; 3] = ["--noprofile", "--norc", "--"];
const OUTPUT_LIMIT: usize = 16 * 1024;

pub(super) fn run(script: &BashScript, runtime: BashRuntime) -> Result<(), String> {
    let name = script.path.file_name().unwrap_or(script.path.as_os_str());
    let result = execute(script, runtime);
    result.map_err(|error| {
        format!(
            "{} could not run {}: {error}",
            runtime.label(),
            name.to_string_lossy()
        )
    })
}

fn validate(path: &Path, folder: &Path) -> Result<(), String> {
    if !path.is_absolute() || !is_bash_script(path) || !path.is_file() {
        return Err(format!("The script is unavailable: {}", path.display()));
    }
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(format!(
            "The working directory is unavailable: {}",
            folder.display()
        ));
    }
    Ok(())
}

fn execute(script: &BashScript, runtime: BashRuntime) -> Result<(), String> {
    validate(&script.path, &script.folder)?;
    let path = canonical_form(&script.path);
    let folder = canonical_form(&script.folder);
    let mut command = match runtime {
        BashRuntime::GitBash => {
            let root = git_installation()?;
            let mut command = Command::new(root.join("bin/bash.exe"));
            let git_path = ["usr/bin", "cmd"].map(|bin| root.join(bin));
            let inherited = std::env::var_os("PATH");
            let path_entries = git_path
                .into_iter()
                .chain(inherited.iter().flat_map(std::env::split_paths));
            let search_path = std::env::join_paths(path_entries).map_err(|err| err.to_string())?;
            // MSYS accepts drive-letter paths. Slash separators also let the
            // script use $0 with Bash tools such as dirname.
            command
                .env("PATH", search_path)
                .current_dir(folder)
                .args(BASH_ARGS)
                .arg(path.to_string_lossy().replace('\\', "/"));
            command
        }
        BashRuntime::Wsl => wsl_bash(&path, &folder)?,
    };
    let output = capture(&mut command, None)?;
    if output.code == Some(0) {
        return Ok(());
    }
    let status = output.code.map_or_else(
        || "The process ended without an exit code".to_owned(),
        |code| format!("Exit code {code}"),
    );
    Err(with_output(&status, &output))
}

fn git_installation() -> Result<PathBuf, String> {
    let standard_roots = [
        "ProgramFiles",
        "ProgramW6432",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
    ]
    .into_iter()
    .filter_map(|variable| {
        let root = PathBuf::from(std::env::var_os(variable)?);
        Some(if variable == "LOCALAPPDATA" {
            root.join("Programs/Git")
        } else {
            root.join("Git")
        })
    });
    find_git_installation(dirfleet_winshell::git_installations().chain(standard_roots))
}

fn find_git_installation(roots: impl IntoIterator<Item = PathBuf>) -> Result<PathBuf, String> {
    roots
        .into_iter()
        .find(|root| root.is_absolute() && root.join("bin/bash.exe").is_file())
        .ok_or_else(|| "Git Bash was not found. Install Git for Windows and try again.".to_owned())
}

enum WslPath<'a> {
    Drive(&'a Path),
    Distro { name: String, linux: String },
}

fn wsl_path(path: &Path) -> Result<WslPath<'_>, String> {
    let mut parts = path.components();
    if let Some(Component::Prefix(prefix)) = parts.next() {
        match prefix.kind() {
            Prefix::Disk(_) => return Ok(WslPath::Drive(path)),
            Prefix::UNC(server, share)
                if server.eq_ignore_ascii_case("wsl.localhost")
                    || server.eq_ignore_ascii_case("wsl$") =>
            {
                let mut linux = String::new();
                for part in parts {
                    if let Component::Normal(name) = part {
                        linux.push('/');
                        linux.push_str(&name.to_string_lossy());
                    }
                }
                if linux.is_empty() {
                    linux.push('/');
                }
                return Ok(WslPath::Distro {
                    name: share.to_string_lossy().into_owned(),
                    linux,
                });
            }
            _ => {}
        }
    }
    Err(format!(
        "WSL cannot use this Windows path: {}",
        path.display()
    ))
}

fn wsl_command(distro: Option<&str>) -> Result<Command, String> {
    let wsl = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32/wsl.exe"))
        .filter(|wsl| wsl.is_absolute() && wsl.is_file())
        .ok_or_else(|| "WSL was not found. Install WSL and a Linux distribution.".to_owned())?;
    let mut command = Command::new(wsl);
    // Render WSL launcher diagnostics in UTF-8 when output is piped.
    command.env("WSL_UTF8", "1");
    if let Some(distro) = distro {
        command.args(["--distribution", distro]);
    }
    Ok(command)
}

fn wsl_bash(path: &Path, folder: &Path) -> Result<Command, String> {
    let path = wsl_path(path)?;
    let folder = wsl_path(folder)?;
    let distro = match (&path, &folder) {
        (WslPath::Distro { name, .. }, WslPath::Distro { name: other, .. })
            if !name.eq_ignore_ascii_case(other) =>
        {
            return Err(
                "The script and working directory belong to different WSL distributions.".into(),
            );
        }
        (WslPath::Distro { name, .. }, _) | (_, WslPath::Distro { name, .. }) => {
            Some(name.as_str())
        }
        _ => None,
    };
    let linux_path = match &path {
        WslPath::Drive(path) => {
            let mut convert = wsl_command(distro)?;
            convert
                .args(["--cd", "/", "--exec", "wslpath", "-a", "-u"])
                .arg(path);
            let output = child_process::run_captured(
                &mut convert,
                Some(Instant::now() + Duration::from_secs(30)),
                128 * 1024,
            )
            .map_err(|error| error.to_string())?;
            let translated = output.stdout.trim_end_matches(['\r', '\n']);
            if output.code != Some(0) || !translated.starts_with('/') {
                return Err(with_output(
                    "Could not translate the script path. Check that a WSL distribution is installed and can access the drive",
                    &output,
                ));
            }
            translated.to_owned()
        }
        WslPath::Distro { linux, .. } => linux.clone(),
    };
    let mut command = wsl_command(distro)?;
    command.arg("--cd");
    match folder {
        WslPath::Drive(folder) => command.arg(folder),
        WslPath::Distro { linux, .. } => command.arg(linux),
    };
    command
        .args(["--exec", "/bin/bash"])
        .args(BASH_ARGS)
        .arg(linux_path);
    Ok(command)
}

fn capture(
    command: &mut Command,
    deadline: Option<Instant>,
) -> Result<child_process::Output, String> {
    child_process::run_captured(command, deadline, OUTPUT_LIMIT).map_err(|error| error.to_string())
}

fn with_output(message: &str, output: &child_process::Output) -> String {
    let stderr = output.stderr.trim();
    let details = if stderr.is_empty() {
        output.stdout.trim()
    } else {
        stderr
    };
    let excerpt: String = details
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(280)
        .collect();
    if excerpt.is_empty() {
        message.to_owned()
    } else if details.chars().nth(280).is_some() {
        format!("{message}. {excerpt}…")
    } else {
        format!("{message}. {excerpt}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, BashScript) {
        let temp = tempfile::tempdir().expect("scratch directory");
        let folder = temp.path().join("working folder ż & (test)");
        let nested = folder.join("nested");
        fs::create_dir_all(&nested).expect("script folder");
        let script = BashScript {
            path: nested.join("build ż & ($name).sh"),
            folder,
        };
        fs::write(script.folder.join("relative.txt"), "expected data\n").expect("relative input");
        (temp, script)
    }

    #[test]
    fn a_deleted_working_directory_is_reported_before_starting_bash() {
        let (temp, mut script) = fixture();
        fs::write(&script.path, "").expect("test script");
        script.folder = temp.path().join("disappeared");
        let error = run(&script, BashRuntime::GitBash).expect_err("missing working directory");
        assert!(
            error.contains("working directory is unavailable"),
            "{error}"
        );
        assert!(error.contains("build ż & ($name).sh"), "{error}");
    }

    #[test]
    fn wsl_paths_keep_the_distribution_and_linux_path() {
        assert!(matches!(
            wsl_path(Path::new(r"\\wsl.localhost\Debian\home\test user\run.sh")),
            Ok(WslPath::Distro { name, linux }) if name == "Debian" && linux == "/home/test user/run.sh"
        ));
        assert!(matches!(
            wsl_path(Path::new(r"\\wsl$\Ubuntu\")),
            Ok(WslPath::Distro { name, linux }) if name == "Ubuntu" && linux == "/"
        ));
        assert!(wsl_path(Path::new(r"\\server\share\run.sh")).is_err());
    }

    #[test]
    fn missing_git_bash_reports_how_to_get_it() {
        let temp = tempfile::tempdir().expect("empty candidate directory");
        let error = find_git_installation([temp.path().to_owned()]).expect_err("no Git install");
        assert!(error.contains("Install Git for Windows"), "{error}");
    }

    fn verify_run(runtime: BashRuntime) {
        let (_temp, script) = fixture();
        fs::write(
            &script.path,
            "read -r data < relative.txt || exit 90\n\
            [[ $data == 'expected data' ]] || exit 91\n\
            [[ $PWD == *'working folder ż & (test)' ]] || exit 92\n\
            [[ $(basename \"$0\") == 'build ż & ($name).sh' ]] || exit 93\n\
            printf '%*s' 1000000 ''\n\
            printf 'finished from the pane folder\\n' >&2\nexit 23\n",
        )
        .expect("test script");
        let result = run(&script, runtime).expect_err("script exits with 23");
        assert!(result.contains("Exit code 23"), "{result}");
        assert!(result.contains("finished from the pane folder"), "{result}");
    }

    #[test]
    #[ignore = "requires Git for Windows"]
    fn git_bash_runs_in_the_pane_folder_and_preserves_the_exit_code() {
        verify_run(BashRuntime::GitBash);
    }

    #[test]
    #[ignore = "requires a default WSL distribution that can mount the fixture directory"]
    fn wsl_runs_in_the_pane_folder_and_preserves_the_exit_code() {
        verify_run(BashRuntime::Wsl);
    }

    #[test]
    #[ignore = "requires the Windows .sh association to run the script"]
    fn the_windows_association_receives_the_pane_folder() {
        let (_temp, script) = fixture();
        fs::write(
            &script.path,
            "read -r data < relative.txt || exit 90\n\
            [[ $data == 'expected data' ]] || exit 91\n\
            pwd > association-result.txt\n",
        )
        .expect("test script");
        super::super::open_script(&script).expect("the association launched");
        let result = script.folder.join("association-result.txt");
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Ok(cwd) = fs::read_to_string(&result)
                && cwd.contains("working folder")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "association did not run in {}",
                script.folder.display()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
