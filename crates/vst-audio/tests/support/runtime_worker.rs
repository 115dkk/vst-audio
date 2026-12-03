use std::{ffi::OsString, path::PathBuf};
use vst_audio::{Architecture, Host, PluginRuntime, WorkerCommand};

pub fn host() -> Host {
    let native = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
    let Some(runtime) = std::env::var_os("VST_AUDIO_RUNTIME") else {
        return Host::new(native);
    };
    let runtime = runtime.to_str().expect("VST_AUDIO_RUNTIME must be UTF-8");
    let (runtime, architecture) = match runtime {
        "glibc" => (PluginRuntime::LinuxGlibc, Architecture::Aarch64),
        "windows" => (PluginRuntime::Windows, Architecture::X86_64),
        other => panic!("unsupported VST_AUDIO_RUNTIME {other}"),
    };
    let encoded = std::env::var("VST_AUDIO_RUNTIME_WORKER")
        .expect("VST_AUDIO_RUNTIME_WORKER is required with VST_AUDIO_RUNTIME");
    let mut arguments = json_string_array(&encoded).expect("invalid VST_AUDIO_RUNTIME_WORKER JSON");
    assert!(!arguments.is_empty(), "runtime worker command is empty");
    let program = arguments.remove(0);
    assert!(!program.is_empty(), "runtime worker program is empty");
    let command = arguments
        .into_iter()
        .fold(WorkerCommand::new(program), |command, argument| {
            command.prefix_arg(OsString::from(argument))
        });
    Host::new(native).with_runtime_worker(runtime, architecture, command)
}

fn json_string_array(input: &str) -> Result<Vec<String>, String> {
    let mut chars = input.chars().peekable();
    whitespace(&mut chars);
    expect(&mut chars, '[')?;
    whitespace(&mut chars);
    let mut values = Vec::new();
    if chars.peek() == Some(&']') {
        chars.next();
    } else {
        loop {
            values.push(json_string(&mut chars)?);
            whitespace(&mut chars);
            match chars.next() {
                Some(',') => whitespace(&mut chars),
                Some(']') => break,
                _ => return Err("expected ',' or ']'".into()),
            }
        }
    }
    whitespace(&mut chars);
    if chars.next().is_some() {
        return Err("trailing JSON data".into());
    }
    Ok(values)
}

fn json_string<I>(chars: &mut std::iter::Peekable<I>) -> Result<String, String>
where
    I: Iterator<Item = char>,
{
    expect(chars, '"')?;
    let mut value = String::new();
    loop {
        match chars.next() {
            Some('"') => return Ok(value),
            Some('\\') => match chars.next() {
                Some('"') => value.push('"'),
                Some('\\') => value.push('\\'),
                Some('/') => value.push('/'),
                Some('b') => value.push('\u{8}'),
                Some('f') => value.push('\u{c}'),
                Some('n') => value.push('\n'),
                Some('r') => value.push('\r'),
                Some('t') => value.push('\t'),
                Some('u') => value.push(json_codepoint(chars)?),
                _ => return Err("invalid JSON escape".into()),
            },
            Some(character) if character >= '\u{20}' => value.push(character),
            Some(_) => return Err("control character in JSON string".into()),
            None => return Err("unterminated JSON string".into()),
        }
    }
}

fn json_codepoint<I>(chars: &mut I) -> Result<char, String>
where
    I: Iterator<Item = char>,
{
    let mut value = 0u32;
    for _ in 0..4 {
        value = value
            .checked_mul(16)
            .and_then(|value| {
                chars
                    .next()?
                    .to_digit(16)
                    .and_then(|digit| value.checked_add(digit))
            })
            .ok_or_else(|| "invalid JSON Unicode escape".to_owned())?;
    }
    char::from_u32(value).ok_or_else(|| "invalid JSON Unicode scalar".into())
}

fn whitespace<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    while chars
        .peek()
        .is_some_and(|character| character.is_ascii_whitespace())
    {
        chars.next();
    }
}

fn expect<I>(chars: &mut I, expected: char) -> Result<(), String>
where
    I: Iterator<Item = char>,
{
    if chars.next() == Some(expected) {
        Ok(())
    } else {
        Err(format!("expected '{expected}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::json_string_array;

    #[test]
    fn parses_worker_command_json() {
        assert_eq!(
            json_string_array(r#"["launcher","worker path","a\\b","c"]"#).unwrap(),
            ["launcher", "worker path", "a\\b", "c"]
        );
        assert!(json_string_array("[] trailing").is_err());
        assert!(json_string_array("[1]").is_err());
    }
}
