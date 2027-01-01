use super::{file, limit, number};

/// This is one fixed, scoped pipeline stage. The only substitution is a built-in
/// Keel filter chosen by the recognizer. Use a steppable pipeline instead of
/// collecting $input in an end block. Finish the native filter *after* observing
/// the upstream exit code, even when no objects arrived. PS 5.1 defaults to ASCII.
/// On Windows PowerShell 5.1, End starts the native process. Its stdin writer
/// takes the preamble from Console.InputEncoding independently of $OutputEncoding.
pub(super) fn filter(command: &str) -> String {
    format!(
        "& {{ begin {{ $OutputEncoding = [Text.UTF8Encoding]::new($false); \
         $p = {{ {command} }}.GetSteppablePipeline(); $p.Begin($true, $ExecutionContext) }} \
         process {{ $p.Process($_) }} \
         end {{ $c = $ExecutionContext.SessionState.PSVariable.GetValue('global:LASTEXITCODE'); \
         $bom = $PSVersionTable.PSVersion.Major -eq 5 -and \
         [Console]::InputEncoding.CodePage -eq 65001 -and [Console]::InputEncoding.GetPreamble().Length; \
         try {{ if ($bom) {{ $enc = [Console]::InputEncoding; [Console]::InputEncoding = $OutputEncoding }}; \
         $p.End() }} finally {{ if ($bom) {{ [Console]::InputEncoding = $enc }}; $global:LASTEXITCODE = $c }} }} }}"
    )
}

fn lower(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_ascii_lowercase()).collect()
}

pub(super) fn content(args: &[&str]) -> bool {
    let args = lower(args);
    let mut words = args.iter().map(String::as_str);
    let mut path = None;
    while let Some(word) = words.next() {
        match word {
            "-encoding" if matches!(words.next(), Some("utf8" | "utf8bom" | "utf8nobom")) => {}
            "-totalcount" | "-head" | "-tail" if words.next().is_some_and(limit) => {}
            "-erroraction" if words.next() == Some("silentlycontinue") => {}
            "-literalpath" | "-path" if path.is_none() => {
                let Some(value) = words.next() else {
                    return false;
                };
                path = Some(value);
            }
            _ if !word.starts_with('-') && path.is_none() => path = Some(word),
            _ => return false,
        }
    }
    path.is_some_and(file)
}

pub(super) fn process(args: &[&str]) -> bool {
    let args = lower(args);
    let mut words = args.iter().map(String::as_str);
    let mut selected = false;
    while let Some(word) = words.next() {
        if word == "-erroraction" && words.next() == Some("silentlycontinue") {
            continue;
        }
        if selected {
            return false;
        }
        selected = true;
        let value = match word {
            "-id" | "-name" => words.next().unwrap_or_default(),
            _ if !word.starts_with('-') => word,
            _ => return false,
        };
        if !value.split(',').all(|s| {
            if word == "-id" {
                s.parse::<u32>().is_ok()
            } else {
                !s.is_empty()
                    && !s.starts_with('-')
                    && s.chars().all(|c| c.is_alphanumeric() || "._-*".contains(c))
            }
        }) {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Text,
    Processes,
    Groups,
    Table,
    Rendered,
}

impl Shape {
    pub(super) fn needs_render(self) -> bool {
        matches!(self, Self::Processes | Self::Groups | Self::Table)
    }

    fn field(self, s: &str) -> bool {
        match self {
            Self::Groups => matches!(s, "name" | "count"),
            Self::Processes => matches!(
                s,
                "name"
                    | "processname"
                    | "id"
                    | "cpu"
                    | "handles"
                    | "handlecount"
                    | "si"
                    | "sessionid"
                    | "ws"
                    | "workingset"
                    | "workingset64"
                    | "pm"
                    | "npm"
                    | "starttime"
                    | "responding"
                    | "path"
                    | "mainwindowtitle"
                    | "company"
                    | "privatememorysize64"
                    | "physicalmemory"
                    | "totalprocessortime"
            ),
            _ => false,
        }
    }

    fn projection(self, args: &[&str], table: bool) -> bool {
        let mut words = args.iter().copied();
        let mut projected = false;
        let mut bounded = false;
        while let Some(word) = words.next() {
            match word {
                "-first" | "-last" if !table && words.next().is_some_and(limit) => bounded = true,
                "-skip" if !table && words.next().is_some_and(number) => bounded = true,
                "-autosize" | "-wrap" | "-hidetableheaders" if table => {}
                _ if !projected => {
                    let mut list = if word == "-property" {
                        words.next().unwrap_or_default()
                    } else {
                        word
                    };
                    while let Some(fields) = list.strip_suffix(',') {
                        if !fields.split(',').all(|field| self.field(field)) {
                            return false;
                        }
                        list = words.next().unwrap_or_default();
                    }
                    if !list.split(',').all(|field| self.field(field)) {
                        return false;
                    }
                    projected = true;
                }
                _ => return false,
            }
        }
        table || projected || bounded
    }

    pub(super) fn next(self, stage: &[&str]) -> Option<Self> {
        let lower = lower(stage);
        let words: Vec<_> = lower.iter().map(String::as_str).collect();
        let (name, args) = words.split_first()?;
        let objects = matches!(self, Self::Processes | Self::Groups);
        match *name {
            "out-string" if self != Self::Rendered => match args {
                [] => Some(Self::Rendered),
                ["-width", width] if limit(width) => Some(Self::Rendered),
                ["-stream"] => Some(Self::Text),
                ["-stream", "-width", width] | ["-width", width, "-stream"] if limit(width) => {
                    Some(Self::Text)
                }
                _ => None,
            },
            "group-object" if self == Self::Processes => {
                let args = args.strip_prefix(&["-property"]).unwrap_or(args);
                matches!(
                    args,
                    ["name" | "processname"] | ["name" | "processname", "-noelement"]
                )
                .then_some(Self::Groups)
            }
            "sort-object" if objects => {
                let args = args.strip_prefix(&["-property"]).unwrap_or(args);
                let args = args.strip_suffix(&["-descending"]).unwrap_or(args);
                matches!(args, [field] if self.field(field)).then_some(self)
            }
            "select-object" if objects || self == Self::Text => {
                self.projection(args, false).then_some(self)
            }
            "format-table" if objects => self.projection(args, true).then_some(Self::Table),
            _ => None,
        }
    }
}
