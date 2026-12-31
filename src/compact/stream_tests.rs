//! Exercise the internal bounded formatter directly. The CLI exposes one policy.
use super::{Family, Profile, Stream, transfer};

fn render_bytes(variant: &str, format: &str, bytes: &[u8]) -> Vec<u8> {
    let strategy = match variant {
        "full" => return bytes.to_vec(),
        "balanced" => Profile::Balanced,
        "aggressive" => Profile::Aggressive,
        "safe" => Profile::Safe,
        _ => panic!("invalid test variant {variant}"),
    };
    let mut output = Vec::new();
    transfer(
        bytes,
        &mut output,
        Family::named(format),
        false,
        Stream::default(),
        strategy,
    )
    .unwrap();
    output
}

fn display(variant: &str, format: &str, text: &str) -> String {
    let bytes = render_bytes(variant, format, text.as_bytes());
    assert!(bytes.len() <= text.len());
    let output = String::from_utf8(bytes).unwrap();
    assert!(output.chars().count() <= text.chars().count());
    output
}

#[path = "stream_corpus.rs"]
mod corpus;
#[path = "stream_cross_file.rs"]
mod cross_file;
#[path = "stream_followup.rs"]
mod patches;
#[path = "stream_quality.rs"]
mod quality;
#[path = "stream_profiles.rs"]
mod variants;
