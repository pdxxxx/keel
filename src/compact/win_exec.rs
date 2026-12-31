//! Resolve Windows command shims without passing native programs through a shell.
use std::ffi::{OsStr, OsString};
use std::io;
use std::process::Command;

#[cfg(windows)]
pub use windows::prepare_command;

#[cfg(not(windows))]
pub fn prepare_command(program: &OsStr, args: &[OsString]) -> io::Result<Command> {
    let mut command = Command::new(program);
    command.args(args);
    Ok(command)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::env;
    use std::fs::File;
    use std::io::Read;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};

    fn extensions(value: &str) -> Vec<&str> {
        let mut list: Vec<_> = value
            .split(';')
            .map(str::trim)
            .filter(|ext| {
                [".exe", ".com", ".cmd", ".bat"]
                    .iter()
                    .any(|suffix| ext.eq_ignore_ascii_case(suffix))
            })
            .collect();
        if list.is_empty() {
            list.extend([".exe", ".com", ".cmd", ".bat"]);
        }
        list
    }

    fn resolve(program: &OsStr, path: &OsStr, exts: &[&str]) -> io::Result<PathBuf> {
        let file = Path::new(program);
        let explicit = file.parent().is_some_and(|dir| !dir.as_os_str().is_empty());
        let suffixed = file.extension().is_some_and(|suffix| {
            ["exe", "com", "cmd", "bat"]
                .iter()
                .any(|ext| suffix.eq_ignore_ascii_case(ext))
        });
        // Do not implicitly search an untrusted working directory before PATH.
        let dirs = explicit
            .then(PathBuf::new)
            .into_iter()
            .chain(env::split_paths(path).filter(|dir| !explicit && !dir.as_os_str().is_empty()));
        for dir in dirs {
            let base = dir.join(file);
            if suffixed {
                if base.is_file() {
                    return std::path::absolute(base);
                }
            } else if !program.is_empty() {
                for ext in exts {
                    let mut candidate = base.clone().into_os_string();
                    candidate.push(ext);
                    let candidate = PathBuf::from(candidate);
                    if candidate.is_file() {
                        return std::path::absolute(candidate);
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("executable not found: {}", file.display()),
        ))
    }

    // npm's own launcher sets two JS paths. Only *_CLI_JS is the command.
    // npm cmd-shim and Corepack instead pass a relative path directly to node.
    fn node_entry(file: &Path) -> Option<PathBuf> {
        let name = file.file_stem()?.to_str()?.to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "npm" | "npx" | "pnpm" | "yarn" | "tsc" | "eslint" | "vitest"
        ) {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(file)
            .ok()?
            .take(2048)
            .read_to_end(&mut bytes)
            .ok()?;
        let text = std::str::from_utf8(&bytes).ok()?;
        let dir = file.parent()?;
        for line in text.lines() {
            let line = line.trim().to_ascii_lowercase();
            let assignment = (name == "npm" && line.starts_with("set \"npm_cli_js="))
                || (name == "npx" && line.starts_with("set \"npx_cli_js="));
            let Some((before, tail)) = line
                .rsplit_once("%~dp0")
                .or_else(|| line.rsplit_once("%dp0%"))
            else {
                continue;
            };
            let Some((relative, rest)) = tail.split_once('"') else {
                continue;
            };
            let invocation = before.trim_end_matches('"').trim_end();
            if !assignment
                && (rest.trim() != "%*"
                    || !(matches!(
                        invocation,
                        "node"
                            | "@node"
                            | "node.exe"
                            | "\"node\""
                            | r#""%~dp0\node.exe""#
                            | r#""%dp0%\node.exe""#
                            | "\"%_prog%\""
                            | "\"%node_exe%\""
                    ) || invocation.ends_with("& \"%_prog%\"")))
            {
                continue;
            }
            let relative = relative.trim_start_matches(['\\', '/']);
            if relative.contains(['%', ':']) || relative.is_empty() {
                continue;
            }
            let target = dir.join(relative);
            if target.is_file()
                && (relative.ends_with(".js")
                    || relative.ends_with(".cjs")
                    || relative.ends_with(".mjs")
                    || (target.extension().is_none() && relative.contains("bin\\")))
            {
                return Some(target);
            }
        }
        None
    }

    // /s strips one *outer* quote pair. Keep every metacharacter inside
    // its argument's own quotes. Double internal quotes and the backslashes
    // preceding quotes for batch shims which forward %* to a CRT program.
    fn batch_arg(line: &mut Vec<u16>, value: &OsStr) -> io::Result<()> {
        // Preserve conventional %1 comparisons for ordinary flags and words.
        let bytes = value.as_encoded_bytes();
        if !bytes.is_empty()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(b))
        {
            line.extend(value.encode_wide());
            return Ok(());
        }
        let slash = u16::from(b'\\');
        let quote = u16::from(b'"');
        line.push(quote);
        let mut slashes = 0;
        for unit in value.encode_wide() {
            if matches!(unit, 0 | 10 | 13) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "batch arguments cannot contain NUL or line breaks",
                ));
            }
            if unit == quote {
                line.extend(std::iter::repeat_n(slash, slashes));
                line.push(quote);
            }
            slashes = if unit == slash { slashes + 1 } else { 0 };
            if unit == u16::from(b'%') {
                // Like std's batch escaping, separate percent signs with a
                // zero-length expansion to inhibit %VAR% interpolation.
                line.extend("%%cd:~,%".encode_utf16());
            } else {
                line.push(unit);
            }
        }
        line.extend(std::iter::repeat_n(slash, slashes));
        line.push(quote);
        Ok(())
    }

    fn batch(file: &Path, args: &[OsString]) -> io::Result<Command> {
        let shell = env::var_os("COMSPEC")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "cmd.exe".into());
        let mut command = Command::new(shell);
        let mut line = vec![u16::from(b'"')];
        batch_arg(&mut line, file.as_os_str())?;
        for arg in args {
            line.push(u16::from(b' '));
            batch_arg(&mut line, arg)?;
        }
        line.push(u16::from(b'"'));
        command
            .args(["/e:on", "/v:off", "/d", "/s", "/c"])
            .raw_arg(OsString::from_wide(&line));
        Ok(command)
    }

    pub fn prepare_command(program: &OsStr, args: &[OsString]) -> io::Result<Command> {
        let path = env::var_os("PATH").unwrap_or_default();
        let pathext = env::var("PATHEXT").unwrap_or_default();
        let file = resolve(program, &path, &extensions(&pathext))?;
        if file
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        {
            if let Some(script) = node_entry(&file) {
                let local = file.with_file_name("node.exe");
                let node = if local.is_file() {
                    Some(local)
                } else {
                    resolve(OsStr::new("node"), &path, &[".exe", ".com"]).ok()
                };
                if let Some(node) = node {
                    let mut command = Command::new(node);
                    command.arg(script).args(args);
                    return Ok(command);
                }
            }
            return batch(&file, args);
        }
        let mut command = Command::new(file);
        command.args(args);
        Ok(command)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;

        #[test]
        fn search_uses_directory_then_pathext_and_respects_explicit_extensions() {
            let temp = tempfile::tempdir().unwrap();
            let a = temp.path().join("a");
            let b = temp.path().join("b");
            fs::create_dir(&a).unwrap();
            fs::create_dir(&b).unwrap();
            for file in [
                a.join("tool.cmd"),
                a.join("tool.com"),
                b.join("tool.exe"),
                b.join("tool.bat"),
            ] {
                fs::write(file, []).unwrap();
            }
            let path = env::join_paths([&a, &b]).unwrap();
            let find = |name: &str, order: &str| {
                resolve(OsStr::new(name), &path, &extensions(order)).unwrap()
            };
            assert_eq!(find("tool", ".exe;.cmd;.com"), a.join("tool.cmd"));
            assert_eq!(find("tool", ".com;.cmd"), a.join("tool.com"));
            assert_eq!(find("tool.bat", ".exe"), b.join("tool.bat"));
            assert_eq!(find("tool", ".ps1;.exe"), b.join("tool.exe"));
            assert_eq!(
                resolve(b.join("tool").as_os_str(), &path, &[".bat"]).unwrap(),
                b.join("tool.bat")
            );
            assert_eq!(
                resolve(OsStr::new("missing"), &path, &[".exe"])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::NotFound
            );
        }

        #[test]
        fn recognized_shims_bypass_cmd_and_preserve_literal_argv() {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let node = dir.join("node.exe");
            fs::write(&node, []).unwrap();
            let args: Vec<OsString> = ["", "a b", "x&y", "%PATH%", "a\"b", "🦀"]
                .map(Into::into)
                .to_vec();
            for (name, entry) in [
                ("npm", r"node_modules\npm\bin\npm-cli.js"),
                ("npx", r"node_modules\npm\bin\npx-cli.js"),
                ("pnpm", r"node_modules\pnpm\bin\pnpm.cjs"),
                ("yarn", r"node_modules\corepack\dist\yarn.js"),
                ("tsc", r"node_modules\typescript\bin\tsc"),
                ("eslint", r"node_modules\eslint\bin\eslint.js"),
                ("vitest", r"node_modules\vitest\vitest.mjs"),
            ] {
                let script = dir.join(entry);
                fs::create_dir_all(script.parent().unwrap()).unwrap();
                fs::write(&script, []).unwrap();
                let shim = dir.join(format!("{name}.cmd"));
                let text = if matches!(name, "npm" | "npx") {
                    fs::write(dir.join("prefix.js"), []).unwrap();
                    format!(
                        "@echo off\r\nSET \"NPM_PREFIX_JS=%~dp0\\prefix.js\"\r\nSET \"{name}_CLI_JS=%~dp0\\{entry}\"\r\n\"%NODE_EXE%\" \"%{name}_CLI_JS%\" %*"
                    )
                } else {
                    format!("@echo off\r\n\"%_prog%\" \"%dp0%\\{entry}\" %*")
                };
                fs::write(&shim, text).unwrap();
                let command = prepare_command(shim.as_os_str(), &args).unwrap();
                assert_eq!(command.get_program(), node);
                assert_eq!(command.get_args().next().unwrap(), script);
                assert!(command.get_args().skip(1).eq(&args));
            }
        }

        #[test]
        fn missing_or_late_entry_does_not_select_node() {
            let temp = tempfile::tempdir().unwrap();
            let file = temp.path().join("npm.cmd");
            let body = r#"node "%~dp0\cli.js" %*"#;
            fs::write(&file, body).unwrap();
            assert!(node_entry(&file).is_none());
            fs::write(temp.path().join("cli.js"), []).unwrap();
            fs::write(&file, r#""%~dp0\node.exe"  "%~dp0\cli.js" %*"#).unwrap();
            assert_eq!(node_entry(&file).unwrap(), temp.path().join("cli.js"));
            fs::write(&file, format!("rem {body}")).unwrap();
            assert!(node_entry(&file).is_none());
            let custom = temp.path().join("custom.cmd");
            fs::write(&custom, format!("@echo init\r\n{body}")).unwrap();
            assert!(node_entry(&custom).is_none());
            fs::write(&file, format!("{}{}", " ".repeat(2048), body)).unwrap();
            assert!(node_entry(&file).is_none());
        }

        #[test]
        fn cmd_and_bat_execute_once_with_spaces_and_propagate_exit_status() {
            let temp = tempfile::tempdir().unwrap();
            for ext in ["cmd", "bat"] {
                let file = temp.path().join(format!("my & tool.{ext}"));
                fs::write(
                    &file,
                    "@echo off\r\necho [%~1]\r\necho [%~2] 1>&2\r\nexit /b 37\r\n",
                )
                .unwrap();
                let result =
                    prepare_command(file.as_os_str(), &["two words".into(), "arg2".into()])
                        .unwrap()
                        .output()
                        .unwrap();
                assert_eq!(result.status.code(), Some(37), "{result:?}");
                assert_eq!(result.stdout, b"[two words]\r\n");
                assert_eq!(result.stderr, b"[arg2] \r\n");
                for arg in ["one\ntwo", "x\ry", "\0"] {
                    assert_eq!(
                        prepare_command(file.as_os_str(), &[arg.into()])
                            .unwrap_err()
                            .kind(),
                        io::ErrorKind::InvalidInput
                    );
                }
            }
        }

        #[test]
        fn batch_forwarder_keeps_metacharacters_and_percent_expansion_literal() {
            let temp = tempfile::tempdir().unwrap();
            let file = temp.path().join("round trip.cmd");
            let script = temp.path().join("argv.cjs");
            fs::write(
                &script,
                "console.log(JSON.stringify(process.argv.slice(2)))",
            )
            .unwrap();
            fs::write(&file, "@echo off\r\nnode \"%~dp0argv.cjs\" %*\r\n").unwrap();
            let args = [
                "",
                "a b",
                r#"a"b"#,
                r#"end\"#,
                r#"escaped\"quote"#,
                "|",
                "a&b",
                "(x)",
                "!PATH!",
                "^",
                "%PATH%",
                ">out",
                "🦀",
                "x\" & echo injected & \"",
            ];
            // Exercise the fallback itself, even if the file looks like a Node shim.
            let result = batch(&file, &args.map(OsString::from))
                .unwrap()
                .current_dir(temp.path())
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            assert_eq!(
                serde_json::from_slice::<Vec<String>>(&result.stdout).unwrap(),
                args
            );
            assert!(!temp.path().join("out").exists());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_program_uses_direct_argv() {
        let program = std::env::current_exe().unwrap();
        let args = ["two words", "", "a&b", "%PATH%", "\"", "trailing\\"].map(OsString::from);
        let command = prepare_command(program.as_os_str(), &args).unwrap();
        assert_eq!(command.get_program(), program);
        assert!(command.get_args().eq(&args));
    }
}
