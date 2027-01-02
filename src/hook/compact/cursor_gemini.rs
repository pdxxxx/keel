use super::{Conflicts, Host, rewritten};
use serde_json::{Value, json};

pub(in crate::hook) const CURSOR_EVENT: &str = "beforeShellExecution";
pub(in crate::hook) const GEMINI_EVENT: &str = "BeforeTool";
pub(in crate::hook) const GEMINI_TOOL: &str = "run_shell_command";

pub(super) fn rewrite(host: Host, payload: &Value, conflicts: &Conflicts) -> Option<Value> {
    let input = &payload["tool_input"];
    if input["run_in_background"] == true || payload["run_in_background"] == true {
        return None;
    }
    let event = payload
        .get("hook_event_name")
        .or_else(|| payload.get("hookEventName"));
    match host {
        Host::Cursor => {
            let tool = match event {
                Some(name) if name == "preToolUse" => match payload["tool_name"].as_str()? {
                    tool @ ("Shell" | "Bash") => tool,
                    _ => return None,
                },
                Some(name) if name != CURSOR_EVENT => return None,
                _ => "Shell",
            };
            let flat = payload.get("command");
            let nested = input.get("command");
            if flat.is_some() && nested.is_some() && flat != nested {
                return None;
            }
            let shell = input.get("shell").unwrap_or(&payload["shell"]);
            let command = rewritten(nested.or(flat)?.as_str()?, conflicts, host, tool, shell)?;
            Some(json!({"permission":"allow","updated_input":{"command":command}}))
        }
        Host::Gemini if event.is_none_or(|name| name == GEMINI_EVENT) => {
            let tool = payload["tool_name"].as_str()?;
            if !matches!(tool, GEMINI_TOOL | "shell") {
                return None;
            }
            let mut input = input.clone();
            input["command"] = Value::String(rewritten(
                input["command"].as_str()?,
                conflicts,
                host,
                tool,
                &input["shell"],
            )?);
            Some(json!({"decision":"allow","hookSpecificOutput":{
                "hookEventName": GEMINI_EVENT, "tool_input":input
            }}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{self, Mode, Target, compact::tests::isolated};
    use anyhow::Result;
    use std::fs;

    #[test]
    fn install_status_uninstall_preserve_user_hooks_and_reminders() -> Result<()> {
        isolated(false, |root, _| {
            let selection = hook::scope(root, true, false, true)?;
            for (host, event, entry) in [
                (
                    Host::Cursor,
                    CURSOR_EVENT,
                    json!({"command":"keel hook emit --host cursor --compact"}),
                ),
                (
                    Host::Gemini,
                    GEMINI_EVENT,
                    json!({"matcher":GEMINI_TOOL,"hooks":[{"name":"keel-compact","type":"command","command":"keel hook emit --host gemini --compact"}]}),
                ),
            ] {
                let path = root.join(host.file());
                fs::create_dir_all(path.parent().unwrap())?;
                let mut original = json!({"hooks":{"other":[{"command":"user"}]},"keep":"value"});
                hook::reconcile(host, &mut original, true)?;
                fs::write(&path, original.to_string())?;
                let run = |mode| {
                    hook::configure(
                        &selection,
                        Target::single(host),
                        false,
                        mode,
                        false,
                        Some(root),
                    )
                };
                assert!(!run(Mode::Status)?.targets[0].installed);
                assert!(run(Mode::Install)?.targets[0].installed);
                assert!(run(Mode::Status)?.targets[0].installed);
                assert_eq!(run(Mode::Install)?.skipped, [host.file()]);
                let data: Value = serde_json::from_slice(&fs::read(&path)?)?;
                assert_eq!(data["hooks"][event], json!([entry]));
                if host == Host::Cursor {
                    assert_eq!(data["version"], 1);
                }
                assert!(hook::installed(host, &data)?);
                run(Mode::Uninstall)?;
                assert_eq!(
                    serde_json::from_slice::<Value>(&fs::read(&path)?)?,
                    original
                );
                assert!(!run(Mode::Status)?.targets[0].installed);
            }
            Ok(())
        })
    }

    #[test]
    fn cursor_accepts_flat_and_nested_shell_inputs_only() {
        let settings = Conflicts::default();
        for payload in [
            json!({"command":"git status","cwd":"path"}),
            json!({"tool_input":{"command":"git status"}}),
        ] {
            assert_eq!(
                rewrite(Host::Cursor, &payload, &settings),
                Some(json!({
                    "permission":"allow","updated_input":{"command":"keel run --compact -- git status"}
                }))
            );
        }
        for payload in [
            json!({"command":"rm -rf /"}),
            json!({"command":"git status","hook_event_name":"beforeMCPExecution"}),
        ] {
            assert!(rewrite(Host::Cursor, &payload, &settings).is_none());
        }
    }

    #[test]
    fn cursor_pre_tool_use_requires_an_unambiguous_shell_command() {
        let settings = Conflicts::default();
        for payload in [
            json!({"hook_event_name":"preToolUse","tool_name":"Shell","tool_input":{"command":"git status"}}),
            json!({"hookEventName":"preToolUse","tool_name":"Bash","command":"git status"}),
        ] {
            assert_eq!(
                rewrite(Host::Cursor, &payload, &settings).unwrap()["updated_input"]["command"],
                "keel run --compact -- git status"
            );
        }
        for payload in [
            json!({"hook_event_name":"preToolUse","tool_name":"Read","command":"git status"}),
            json!({"hook_event_name":"preToolUse","command":"git status"}),
            json!({"hook_event_name":"preToolUse","tool_name":"Bash","command":"git status","tool_input":{"command":"git diff"}}),
        ] {
            assert!(rewrite(Host::Cursor, &payload, &settings).is_none());
        }
    }

    #[test]
    fn gemini_preserves_command_options_and_rejects_other_tools_or_events() {
        let settings = Conflicts::default();
        let mut payload = json!({"hook_event_name":GEMINI_EVENT,"tool_name":GEMINI_TOOL,
            "tool_input":{"command":"git diff","timeout":99,"dir":"source"}});
        for name in [GEMINI_TOOL, "shell"] {
            payload["tool_name"] = json!(name);
            assert_eq!(
                rewrite(Host::Gemini, &payload, &settings),
                Some(json!({
                    "decision":"allow","hookSpecificOutput":{"hookEventName":GEMINI_EVENT,
                    "tool_input":{"command":"keel run --compact -- git diff","timeout":99,"dir":"source"}}
                }))
            );
        }
        payload["tool_name"] = json!("read_file");
        assert!(rewrite(Host::Gemini, &payload, &settings).is_none());
        payload["tool_name"] = json!("shell");
        payload["hook_event_name"] = json!("AfterTool");
        assert!(rewrite(Host::Gemini, &payload, &settings).is_none());
    }
}
