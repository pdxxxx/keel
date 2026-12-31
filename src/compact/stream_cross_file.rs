use std::fmt::Write;

const PATHS: &str = "[rg :N: -N- = same path]";
const BODIES: &str = "[rg @N=body defines; @N repeats body]";
const FIRST: &str =
    "    let rendering = palette.compose_layers(&foreground, \"青空 🦀\", blend_mode);  ";
const SECOND: &str =
    "    return organizer.merge_sections(&catalog, \"章節\", listing_order, annotations); ";

fn paired_hits() -> String {
    let mut hits = String::new();
    for index in 0..16 {
        let path = format!("src/components/handler{index}.rs");
        let ending = if index == 15 { "" } else { "\r\n" };
        write!(hits, "{path}:0007:09:{FIRST}\r\n{path}:14:{SECOND}{ending}").unwrap();
    }
    hits
}

fn lone_hits() -> String {
    let mut hits = String::new();
    for index in 0..16 {
        let body = if index % 2 == 0 { FIRST } else { SECOND };
        let location = if index % 3 == 0 { "0012:07" } else { "29" };
        let ending = if index % 4 == 2 { "\r\n" } else { "\n" };
        write!(hits, "src/组件/unit{index}.rs:{location}:{body}{ending}").unwrap();
    }
    hits
}

fn decimal(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|digit| digit.is_ascii_digit())
}

fn marker(value: &str) -> Option<&str> {
    value
        .strip_prefix('@')
        .filter(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

fn restore(display: &str) -> Option<String> {
    let mut rows = display.split_inclusive('\n');
    let first = rows.next()?;
    let ending = if first.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let paths = first.strip_suffix(ending)? == PATHS;
    let legend = if paths { rows.next()? } else { first };
    if legend.strip_suffix(ending)? != BODIES {
        return None;
    }
    let mut definitions = Vec::new();
    let mut referenced = Vec::new();
    let mut previous = None;
    let mut restored = String::new();
    for (index, row) in rows.enumerate() {
        let text = row
            .strip_suffix("\r\n")
            .or_else(|| row.strip_suffix('\n'))
            .unwrap_or(row);
        let terminator = &row[text.len()..];
        if index == 0 && terminator != ending {
            return None;
        }
        let (file, rest) = text.split_once(':')?;
        if file.is_empty() {
            if !paths {
                return None;
            }
        } else {
            previous = Some(file);
        }
        let (line, rest) = rest.split_once(':')?;
        if !decimal(line) {
            return None;
        }
        let body = match rest.split_once(':') {
            Some((column, body)) if decimal(column) => body,
            _ => rest,
        };
        let prefix = &text[file.len()..text.len() - body.len()];
        restored.push_str(previous?);
        restored.push_str(prefix);
        if let Some(reference) = marker(body) {
            let (number, literal) = match reference.split_once('=') {
                Some((number, literal)) => (number, Some(literal)),
                None => (reference, None),
            };
            let id = number.parse::<usize>().ok()?;
            if !(1..=128).contains(&id) || number != id.to_string() {
                return None;
            }
            if let Some(literal) = literal {
                if id != definitions.len() + 1
                    || literal.is_empty()
                    || definitions.contains(&literal)
                    || marker(literal).is_some()
                {
                    return None;
                }
                definitions.push(literal);
                referenced.push(false);
            } else {
                *referenced.get_mut(id - 1)? = true;
            }
            restored.push_str(definitions[id - 1]);
        } else {
            restored.push_str(body);
        }
        restored.push_str(terminator);
    }
    (!definitions.is_empty() && referenced.into_iter().all(|used| used)).then_some(restored)
}

fn check_display(input: &str, display: &str, paired: bool) {
    let expected = if paired {
        format!(
            "{PATHS}\r\n{BODIES}\r\nsrc/components/handler0.rs:0007:09:@1={FIRST}\r\n:14:@2={SECOND}\r\n"
        )
    } else {
        format!(
            "{BODIES}\nsrc/组件/unit0.rs:0012:07:@1={FIRST}\nsrc/组件/unit1.rs:29:@2={SECOND}\n"
        )
    };
    assert!(
        display.starts_with(&expected),
        "missing ordered legends or definitions"
    );
    assert_eq!(display.matches(FIRST).count(), 1);
    assert_eq!(display.matches(SECOND).count(), 1);
    let mut rows = display.lines().skip(if paired { 2 } else { 1 });
    for (index, original) in input.lines().enumerate() {
        let (literal, id) = if index % 2 == 0 {
            (FIRST, 1)
        } else {
            (SECOND, 2)
        };
        let location = original.strip_suffix(literal).unwrap();
        let location = if paired && index % 2 == 1 {
            &location[location.find(':').unwrap()..]
        } else {
            location
        };
        let definition = if index < 2 {
            format!("={literal}")
        } else {
            String::new()
        };
        assert_eq!(rows.next().unwrap(), format!("{location}@{id}{definition}"));
    }
    assert!(rows.next().is_none());
    assert!(
        restore(display).as_deref() == Some(input),
        "reference expansion changed original bytes"
    );
    assert!(display.len() < input.len() && display.chars().count() < input.chars().count());
}

fn compare_profiles(input: &str, paired: bool) {
    let control = render(input, "safe");
    let mut displays = Vec::new();
    for profile in ["balanced", "aggressive"] {
        let display = render(input, profile);
        println!(
            "{}",
            serde_json::json!({
                "suite": "rg_cross_file",
                "layout": if paired { "paired" } else { "lone" },
                "profile": profile,
                "inputChars": input.chars().count(),
                "inputBytes": input.len(),
                "safeChars": control.chars().count(),
                "safeBytes": control.len(),
                "outputChars": display.chars().count(),
                "outputBytes": display.len(),
                "references": display.contains(BODIES),
                "restored": restore(&display).as_deref() == Some(input),
            })
        );
        displays.push(display);
    }
    for display in &displays {
        check_display(input, display, paired);
        assert!(display.len() < control.len() && display.chars().count() < control.chars().count());
    }
    assert!(
        displays.windows(2).all(|pair| pair[0] == pair[1]),
        "non-deterministic definitions"
    );
}

#[test]
fn paired_paths_restore_columns_whitespace_and_missing_final_newline() {
    compare_profiles(&paired_hits(), true);
}

#[test]
fn one_hit_per_path_needs_only_the_reference_legend() {
    compare_profiles(&lone_hits(), false);
}

fn render(input: &str, profile: &str) -> String {
    super::display(profile, "rg", input)
}

#[test]
fn public_decoder_preserves_location_bytes_and_rejects_invalid_references() {
    let standalone = format!("{BODIES}\n脚本/a.rs:0004:03:@1=palette=青  \nb.rs:7:@1\r\n");
    let original = "脚本/a.rs:0004:03:palette=青  \nb.rs:7:palette=青  \r\n";
    assert_eq!(restore(&standalone).as_deref(), Some(original));
    let rows = "src/a.rs:0007:09:@1=δ=x  \r\n:14:@2=文字\nsrc/b.rs:11:@1\n:023:7:@2";
    let encoded = format!("{PATHS}\r\n{BODIES}\r\n{rows}");
    let expected =
        "src/a.rs:0007:09:δ=x  \r\nsrc/a.rs:14:文字\nsrc/b.rs:11:δ=x  \nsrc/b.rs:023:7:文字";
    assert_eq!(restore(&encoded).as_deref(), Some(expected));
    for damaged in [
        standalone.replace("b.rs:7:", ":7:"),
        standalone.replacen("青  \n", "青  \r\n", 1),
        encoded.replace(&format!("{PATHS}\r\n"), ""),
        encoded.replace(BODIES, PATHS),
        encoded.replace("src/a.rs", ""),
        encoded.replace("@1=δ=x  ", "@1"),
        encoded.replace("@2=文字", "@1=文字"),
        encoded.replace("@2=文字", "@2=@1"),
        encoded.replace("@1\n", "@1 \n"),
        encoded.replace("@2=文字", "@3=文字"),
        encoded.replace("@2", "@02"),
        encoded.replace("@2", "@129"),
        encoded.replace("@1", "@0"),
    ] {
        assert!(restore(&damaged).is_none());
    }
    for damaged in [
        encoded.replace("09:", "9:"),
        encoded.replace("0007:", "7:"),
        encoded.replace("δ=x  ", "δ=x "),
        encoded.replace("@1\n", "@1\r\n"),
        format!("{encoded}\n"),
    ] {
        assert_ne!(restore(&damaged).as_deref(), Some(expected));
    }
}

#[test]
fn literal_marker_collisions_disable_the_entire_candidate() {
    for literal in ["@1", "@2=literal", "@001suffix", "@0 warning: ignored"] {
        let input = format!("{}src/last.rs:41:09:{literal}\n", lone_hits());
        for profile in ["balanced", "aggressive"] {
            assert!(
                render(&input, profile) == input,
                "{profile} collision with {literal}"
            );
        }
    }
}

#[test]
fn repeated_diagnostics_remain_literal_even_beside_profitable_matches() {
    let evidence = [
        "warning: retry budget almost exhausted at queue.rs:33:4",
        "error: synthetic read failed at queue.rs:55:9",
        "HTTP 503 Service Unavailable from synthetic upstream",
        "SKIP 3 synthetic fixtures unavailable on this platform",
        "EXECUTED 12 integration scenarios for the synthetic project",
        "test result: FAILED. 7 passed; 1 failed; 2 ignored",
        "[command exited with code 43]",
        "api | 2026-12-27T12:00:17Z INFO request completed",
    ];
    for (index, detail) in evidence.iter().enumerate() {
        let diagnostic = (0..12)
            .map(|file| format!("src/report{file}.rs:71:03:{detail}\n"))
            .collect::<String>();
        let mixed = format!(
            "{}src/local.rs:4:{detail}\nsrc/other.rs:5:08:{detail}\n",
            lone_hits()
        );
        for profile in ["balanced", "aggressive"] {
            assert!(
                render(&diagnostic, profile) == diagnostic,
                "{profile} diagnostic {index}"
            );
            let display = render(&mixed, profile);
            assert_eq!(
                display.matches(detail).count(),
                2,
                "{profile} diagnostic {index}"
            );
            assert!(display == mixed || restore(&display).as_deref() == Some(mixed.as_str()));
        }
    }
}

#[test]
fn uncertain_or_unprofitable_inputs_have_no_reference_legend() {
    let too_short = "界".repeat(14);
    let unicode = format!("a.rs:1:{too_short}\nb.rs:1:{too_short}\nc.rs:1:{too_short}\n");
    let hypothetical = format!("{BODIES}\na.rs:1:@1={too_short}\nb.rs:1:@1\nc.rs:1:@1\n");
    assert!(hypothetical.len() < unicode.len());
    assert!(hypothetical.chars().count() > unicode.chars().count());
    let one_path = (1..=12)
        .map(|line| format!("src/single.rs:{line}:{FIRST}\n"))
        .collect::<String>();
    for profile in ["balanced", "aggressive"] {
        assert!(render(&unicode, profile) == unicode);
        assert!(!render(&one_path, profile).contains(BODIES));
        for invalid in [
            "--",
            "src/tail.rs-8-context",
            "14:bare hit",
            "rg: synthetic access denied",
        ] {
            let input = format!("{}{invalid}\n", lone_hits());
            let display = render(&input, profile);
            assert!(!display.contains(BODIES), "{profile} mixed syntax");
            assert!(display.ends_with(&format!("{invalid}\n")));
        }
    }
}

#[test]
fn body_equality_is_byte_exact_across_whitespace_and_unicode_variants() {
    let mut unique = String::new();
    for (index, suffix) in ["é", "e\u{301}", "é ", "é  ", "É"].iter().enumerate() {
        writeln!(unique, "src/variant{index}.rs:7:02:{FIRST}{suffix}").unwrap();
    }
    let input = lone_hits() + &unique;
    for profile in ["balanced", "aggressive"] {
        let display = render(&input, profile);
        assert!(restore(&display).as_deref() == Some(input.as_str()));
        assert!(display.ends_with(&unique));
    }
}
