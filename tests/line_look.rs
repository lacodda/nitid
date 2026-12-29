//! The gate that keeps nitid dressed as a product of the line.
//!
//! The interface's colours come from dowel: `assets/dowel/nitid.rs` is every
//! colour of the line's theme resolved for nitid's accent, written as Rust by
//! dowel itself, and `src/theme.rs` includes it and hands the colours out.
//! That only holds while nobody types a colour into the interface by hand — one `from_rgb`
//! with a grey that looked right on the day is where a product starts to drift
//! from the line again, and it would pass every other test.
//!
//! So the interface is read as text, and a colour written as numbers there
//! fails. The exceptions (marks drawn on the photograph, the histogram's
//! channels, the file's own pixels) are not exceptions to this rule: they live
//! in `theme.rs` under names that say why, and the interface uses the names.

/// A source file, read from the tree so a failure names the file to fix.
fn source(relative: &str) -> String {
    let path = format!("{}/{relative}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// What a colour written by hand looks like in egui: an associated function
/// or constant of one of its colour types.
const TYPED_COLOUR: [&str; 4] = ["Color32::", "Rgba::", "Hsva", "ecolor::"];

/// The lines of `text` that write a colour, with their line numbers.
///
/// Comments are skipped, so a sentence explaining why a colour is not typed
/// here does not trip the gate that says it must not be.
fn typed_colours(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .filter(|(_, line)| TYPED_COLOUR.iter().any(|pattern| line.contains(pattern)))
        .map(|(index, line)| (index + 1, line.trim().to_owned()))
        .collect()
}

/// The interface without its tests: a test is allowed to name the exact
/// colour it expects to find painted.
fn interface_code() -> String {
    before_tests(&source("src/interface.rs")).expect("src/interface.rs no longer has its test module where this gate looks for it")
}

/// What draws the interface: what is on the screen, and how a control looks.
fn drawing_code() -> [(&'static str, String); 2] {
    [("src/interface.rs", interface_code()), ("src/controls.rs", source("src/controls.rs"))]
}

/// A source file up to its test module, or `None` when it has none.
///
/// The module is found line by line rather than by a string with `\n` in it:
/// a checkout with `core.autocrlf` (the Windows runners have it) ends every
/// line with `\r\n`, and a marker spelled with bare newlines finds nothing
/// there.
fn before_tests(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .windows(2)
        .position(|pair| pair[0].trim_end() == "#[cfg(test)]" && pair[1].trim_end().ends_with("mod tests {"))?;
    Some(lines[..start].join("\n"))
}

#[test]
fn the_interface_writes_no_colour_by_hand() {
    for (file, code) in drawing_code() {
        let found = typed_colours(&code);
        assert!(
            found.is_empty(),
            "{file} writes these colours itself; take them from `crate::theme` \
             (a dowel token, or a named exception there with its reason):\n{}",
            found.iter().map(|(line, text)| format!("  {line}: {text}")).collect::<Vec<_>>().join("\n")
        );
    }
}

#[test]
fn the_gate_sees_a_colour_when_there_is_one() {
    // A gate that reads source can go blind without going red: a pattern that
    // stops matching finds nothing, and nothing is exactly what it wants to
    // find. So it is shown colours it must see — a sample, and the module
    // that is allowed to hold them — and must find them.
    let sample = "    let fill = egui::Color32::from_rgb(14, 16, 20);\n    // egui::Color32::WHITE in a comment\n";
    assert_eq!(typed_colours(sample), [(1, "let fill = egui::Color32::from_rgb(14, 16, 20);".to_owned())]);
    assert!(
        typed_colours(&source("src/theme.rs")).len() >= 5,
        "the gate finds almost no colours in theme.rs, which holds all of them — it has stopped seeing"
    );
    // The test module is found whichever line ending the checkout has.
    for ending in ["\n", "\r\n"] {
        for module in ["mod tests {", "pub(crate) mod tests {"] {
            let text = ["let a = 1;", "#[cfg(test)]", module, "}"].join(ending);
            assert_eq!(before_tests(&text).as_deref(), Some("let a = 1;"), "{module:?}, line ending {ending:?}");
        }
    }
    // And the part of the interface it reads is the whole of it rather than a
    // stub: the toolbar and the status line are both in there.
    let [(_, interface), (_, controls)] = drawing_code();
    assert!(interface.contains("fn toolbar(") && interface.contains("fn status_line("));
    assert!(controls.contains("pub fn icon_button(") && controls.contains("pub fn dialog<"));
}

#[test]
fn the_tokens_come_from_one_release() {
    // The file is copied from a `dowel-ui` release; CI compares it with that
    // release byte for byte. Here only that it is nitid's and says which
    // release it is, so a hand-edited or foreign file cannot pass for one.
    let tokens = source("assets/dowel/nitid.rs");
    assert!(
        tokens.contains("pub const PRODUCT: &str = \"nitid\";"),
        "assets/dowel/nitid.rs is not nitid's theme"
    );
    assert!(
        tokens.lines().any(|line| line.starts_with("pub const VERSION: &str = \"")),
        "assets/dowel/nitid.rs does not say which dowel-ui release it came from, and CI finds the release by that line"
    );
    assert!(
        tokens.starts_with("// Generated by dowel"),
        "assets/dowel/nitid.rs was not written by dowel's generator"
    );
    // And it is the file the theme includes, not a copy beside another.
    assert!(source("src/theme.rs").contains("include!(\"../assets/dowel/nitid.rs\");"));
}
