//! (Bevy Engine Editor patch) Field and variant names as Unity shows them.

/// "normal_color" -> "Normal Color", "UpperLeft" -> "Upper Left", "is_on" ->
/// "Is On" (Unity's ObjectNames.NicifyVariableName). The code name stays
/// on hover.
pub fn name(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 4);
    let mut prev: Option<char> = None;
    for c in code.chars() {
        if c == '_' {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            prev = Some(c);
            continue;
        }
        if c.is_uppercase() && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) && !out.ends_with(' ') {
            out.push(' ');
        }
        if out.is_empty() || out.ends_with(' ') {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        prev = Some(c);
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn unity_style_names() {
        assert_eq!(super::name("normal_color"), "Normal Color");
        assert_eq!(super::name("UpperLeft"), "Upper Left");
        assert_eq!(super::name("is_on"), "Is On");
        assert_eq!(super::name("x"), "X");
        assert_eq!(super::name("HDR"), "HDR");
        assert_eq!(super::name("anchor_min"), "Anchor Min");
        assert_eq!(super::name("max_corner_scale"), "Max Corner Scale");
    }
}
